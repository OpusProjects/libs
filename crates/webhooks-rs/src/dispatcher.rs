use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http_rs::engine::unix_now;
use http_rs::{Call, Credentials, Engine, HttpSenderPort, Retry, Scope};
use secrets_rs::SecretsPort;
use serde_json::{Value, json};
use tokio::sync::{Semaphore, mpsc};
// tokio's clock, not std's: the same time in production, and the one that a
// test with virtual time moves.
use tokio::time::Instant;

use crate::delivery::{Delivery, DeliveryLog};
use crate::message::{Message, event_of, payload, test_message};
use crate::topic::Topic;
use crate::webhook::Webhook;

// Sending what happened to whoever asked for it.
//
// The service queues a message for each webhook that wants it and goes on with
// its work; a worker sends them through http-rs, so a slow receiver never
// holds the service up.

// How this service presents itself, where a name of its own is on the wire or
// in its metrics.
#[derive(Debug, Clone)]
pub struct Service {
    // The User-Agent of every request, `example/1.2.3`.
    pub user_agent: String,
    // The header that carries the event's name, `X-Example-Event`.
    pub event_header: String,
    // What its metrics start with: `example` gives example_webhooks_total and
    // example_webhook_duration_seconds.
    pub metrics_prefix: String,
}

// One message for one webhook, its definition as of the change that made it:
// a reload while it waits does not change where it goes.
pub struct Job<T: Topic> {
    pub webhook_id: String,
    pub webhook: Webhook<T>,
    pub message: Message,
}

impl<T: Topic> Job<T> {
    // What "Send test" sends (see test_message for `own`).
    pub fn test(
        webhook_id: &str,
        webhook: &Webhook<T>,
        base_url: Option<&str>,
        own: Message,
    ) -> Self {
        Self {
            webhook_id: webhook_id.to_string(),
            webhook: webhook.clone(),
            message: test_message(webhook_id, base_url, own),
        }
    }
}

// Bounded: a receiver that is down for hours must not grow memory without
// limit. Messages waiting or being sent count against it; past it the new
// message is dropped, counted and logged.
const QUEUE: usize = 1000;
// Messages being sent at once. A receiver that is down holds its slot
// through its retries: eight of those at once and the others wait, which is
// what bounds the load this instance puts on a receiver that is failing.
const CONCURRENT: usize = 8;

pub struct Dispatcher<T: Topic> {
    tx: mpsc::Sender<Job<T>>,
    // Taken by start(); None once the worker runs.
    rx: Mutex<Option<mpsc::Receiver<Job<T>>>>,
    // Messages queued or being sent: what QUEUE bounds and drain waits for.
    pending: Arc<AtomicUsize>,
    courier: Courier<T::About>,
}

impl<T: Topic> Dispatcher<T> {
    pub fn new(service: Service) -> Self {
        let (tx, rx) = mpsc::channel(QUEUE);
        Self {
            tx,
            rx: Mutex::new(Some(rx)),
            pending: Arc::default(),
            courier: Courier {
                engine: Arc::new(Engine::new(service.user_agent.clone())),
                service: Arc::new(service),
                log: Arc::default(),
            },
        }
    }

    // Tokens and rate limits, shared by every send. A service that sends
    // other requests through it gives them names no webhook has.
    pub fn engine(&self) -> &Engine {
        &self.courier.engine
    }

    // How each webhook's last sends went.
    pub fn log(&self) -> &DeliveryLog<T::About> {
        &self.courier.log
    }

    // Queues a message for every webhook that `wants` it, in the order of
    // their names. `message` is only written when there is one.
    pub fn tell(
        &self,
        webhooks: &HashMap<String, Webhook<T>>,
        wants: impl Fn(&Webhook<T>) -> bool,
        message: impl FnOnce() -> Message,
    ) {
        let mut wanted: Vec<(&String, &Webhook<T>)> =
            webhooks.iter().filter(|(_, w)| wants(w)).collect();
        if wanted.is_empty() {
            return;
        }
        wanted.sort_by_key(|(id, _)| *id);
        let base = message();
        for (id, webhook) in wanted {
            let mut message = base.clone();
            message.insert("webhook".into(), json!(id));
            self.enqueue(Job {
                webhook_id: id.clone(),
                webhook: webhook.clone(),
                message,
            });
        }
    }

    fn enqueue(&self, job: Job<T>) {
        let (webhook, event) = (job.webhook_id.clone(), event_of(&job.message));
        if self.pending.load(Ordering::SeqCst) < QUEUE {
            self.pending.fetch_add(1, Ordering::SeqCst);
            if self.tx.try_send(job).is_ok() {
                return;
            }
            // Nobody reads the queue any more: the worker went with its
            // runtime, while the process ends.
            self.pending.fetch_sub(1, Ordering::SeqCst);
        }
        tracing::warn!(%webhook, %event, "webhook queue full; message dropped");
        self.courier.count(&webhook, &event, "dropped");
    }

    // Starts the worker that sends what is queued. Once: later calls do
    // nothing. Separate from construction so building the app needs no
    // runtime; main starts it, and tests that send do.
    pub fn start(&self, secrets: Arc<dyn SecretsPort>, http: Arc<dyn HttpSenderPort>) {
        let taken = self
            .rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut rx) = taken else {
            return;
        };
        let courier = self.courier.clone();
        let pending = Arc::clone(&self.pending);
        tokio::spawn(async move {
            let slots = Arc::new(Semaphore::new(CONCURRENT));
            while let Some(job) = rx.recv().await {
                // Each send is a task of its own and owns what it uses: an Arc
                // clone is one more reference to the same value, not a copy.
                let (secrets, http) = (Arc::clone(&secrets), Arc::clone(&http));
                let (slots, pending) = (Arc::clone(&slots), Arc::clone(&pending));
                let courier = courier.clone();
                tokio::spawn(async move {
                    let _slot = slots.acquire().await;
                    courier.deliver(&*secrets, &*http, job, Mode::Queued).await;
                    pending.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
    }

    // Sends one message now, once, and answers how it went: "Send test". It
    // neither retries nor waits for what the request started, because a
    // person is waiting for the answer.
    pub async fn send_once(
        &self,
        secrets: &dyn SecretsPort,
        http: &dyn HttpSenderPort,
        job: Job<T>,
    ) -> Delivery<T::About> {
        self.courier.deliver(secrets, http, job, Mode::Once).await
    }

    // Waits for what is queued or being sent, at most `grace`, and answers
    // how many messages were still left. A shutdown calls it after the work
    // that makes events has ended, so the last ones still go out.
    pub async fn drain(&self, grace: Duration) -> usize {
        let deadline = Instant::now() + grace;
        while self.pending.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.pending.load(Ordering::SeqCst)
    }
}

// How a send is made: from the queue, with the webhook's retries and its
// wait; or once, without waiting for what it started.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Queued,
    Once,
}

// What a send needs beside its job, shared by the worker and send_once.
#[derive(Clone)]
struct Courier<A> {
    service: Arc<Service>,
    engine: Arc<Engine>,
    log: Arc<DeliveryLog<A>>,
}

impl<A: Clone> Courier<A> {
    // Sends one message, records the outcome and returns it.
    async fn deliver<T: Topic<About = A>>(
        &self,
        secrets: &dyn SecretsPort,
        http: &dyn HttpSenderPort,
        job: Job<T>,
        mode: Mode,
    ) -> Delivery<A> {
        let started = Instant::now();
        let mut delivery = Delivery {
            event: event_of(&job.message),
            about: T::about(&job.message),
            at: unix_now(),
            ok: false,
            attempts: 0,
            status: None,
            error: None,
        };
        let webhook = &job.webhook;
        let spec = &webhook.webhook.http;
        match Credentials::resolve(secrets, webhook.credential.as_ref(), spec).await {
            Err(e) => delivery.error = Some(e),
            Ok(credentials) => {
                let payload = payload(webhook, &job.message, &self.service.event_header);
                let attempts = match mode {
                    Mode::Queued => webhook.retry.attempts,
                    Mode::Once => 1,
                };
                let call = Call {
                    item: &job.webhook_id,
                    spec,
                    credentials: &credentials,
                    timeout: Duration::from_secs(webhook.timeout_seconds),
                    retry: Retry {
                        attempts,
                        ..webhook.retry
                    },
                };
                // The credential is for the address alone, which load checks:
                // the body was rendered above without it.
                let scope = Scope::new()
                    .with("event", Value::Object(job.message))
                    .with("credential", credentials.as_value());
                let outcome = self.engine.send(http, &call, &scope, &payload).await;
                delivery.attempts = outcome.attempts;
                delivery.status = outcome.status;
                delivery.ok = outcome.ok;
                delivery.error = outcome.error;
                if let (true, Mode::Queued, Some(wait), Some(response)) =
                    (delivery.ok, mode, &webhook.webhook.wait, &outcome.response)
                    && let Err(e) = self.engine.wait(http, &call, &scope, wait, response).await
                {
                    delivery.ok = false;
                    delivery.error = Some(e);
                }
            }
        }

        let webhook = &job.webhook_id;
        let outcome = if delivery.ok { "success" } else { "error" };
        self.count(webhook, &delivery.event, outcome);
        metrics::histogram!(
            format!("{}_webhook_duration_seconds", self.service.metrics_prefix),
            "webhook" => webhook.clone()
        )
        .record(started.elapsed().as_secs_f64());
        let (event, attempts) = (&delivery.event, delivery.attempts);
        match &delivery.error {
            None => tracing::info!(%webhook, %event, attempts, "webhook sent"),
            Some(error) => tracing::warn!(%webhook, %event, attempts, error, "webhook failed"),
        }
        self.log.record(webhook, delivery.clone());
        delivery
    }

    fn count(&self, webhook: &str, event: &str, outcome: &'static str) {
        metrics::counter!(
            format!("{}_webhooks_total", self.service.metrics_prefix),
            "webhook" => webhook.to_string(),
            "event" => event.to_string(),
            "outcome" => outcome
        )
        .increment(1);
    }
}
