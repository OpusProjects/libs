mod support;

use std::cell::Cell;
use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use support::{About, Event, Orders, PLAIN, Receiver, dispatcher, failed, secrets, webhook};
use webhooks_rs::{Dispatcher, Job, Message, Webhook};

// The queue, the worker and the delivery, from outside: what a service sees
// when it tells something, and what a receiver gets. Time is virtual, so the
// retries and the grace of a shutdown take no time.

const MINUTE: Duration = Duration::from_secs(60);

// A log subscriber, so the fields of every line are evaluated.
fn logs() {
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
}

fn webhooks(items: &[(&str, &str)]) -> HashMap<String, Webhook<Orders>> {
    items
        .iter()
        .map(|(id, yaml)| (id.to_string(), webhook(yaml)))
        .collect()
}

// What a service does when an order changes: tells the webhooks that want this
// event. Answers whether the message was written at all.
fn tell(
    dispatcher: &Dispatcher<Orders>,
    hooks: &HashMap<String, Webhook<Orders>>,
    event: Event,
    order: u64,
) -> bool {
    let written = Cell::new(false);
    let message = || {
        written.set(true);
        failed(order)
    };
    dispatcher.tell(hooks, |webhook| webhook.tells(event), message);
    written.get()
}

#[tokio::test(start_paused = true)]
async fn an_event_reaches_every_webhook_that_wants_it() {
    logs();
    let hooks = webhooks(&[
        ("b", "webhook:\n  url: https://b\n"),
        (
            "a",
            "credential: cred-chat\nwebhook:\n  url: $credential.url\n  auth: none\n",
        ),
        ("off", "enabled: false\nwebhook:\n  url: https://off\n"),
    ]);
    let dispatcher = dispatcher();
    let receiver = Receiver::new(&[(200, "")], Duration::ZERO);
    dispatcher.start(secrets(), receiver.clone());
    // Once: a second start does not take the queue from the first.
    dispatcher.start(secrets(), receiver.clone());
    assert!(tell(&dispatcher, &hooks, Event::OrderFailed, 7));
    assert_eq!(dispatcher.drain(MINUTE).await, 0);

    let mut urls = receiver.urls();
    urls.sort();
    assert_eq!(urls, ["https://b/", "https://chat/s3cret"]);
    let got = receiver.got.lock().unwrap();
    let header = |name: &str| {
        let found = got[0].headers.iter().find(|(n, _)| n == name);
        found.map(|(_, v)| v.as_str())
    };
    assert_eq!(header("User-Agent"), Some("example/1.2"));
    assert_eq!(header("X-Example-Event"), Some("order_failed"));
    let names: Vec<Value> = got
        .iter()
        .map(|r| serde_json::from_slice::<Value>(&r.body).unwrap()["webhook"].clone())
        .collect();
    assert!(names.contains(&json!("a")) && names.contains(&json!("b")));

    let last = dispatcher.log().last("a").unwrap();
    assert!(last.ok);
    assert_eq!(
        (last.event.as_str(), last.about),
        ("order_failed", About { order: Some(7) })
    );
    assert!(dispatcher.log().history("off").is_empty());
}

// Writing a message can cost the service something: nobody asked, no message.
#[test]
fn a_message_nobody_wants_is_not_written() {
    let hooks = webhooks(&[("w", PLAIN)]);
    assert!(!tell(&dispatcher(), &hooks, Event::OrderPlaced, 7));
}

#[tokio::test(start_paused = true)]
async fn a_queued_send_is_tried_again_and_its_job_followed() {
    logs();
    let hooks = webhooks(&[(
        "w",
        "webhook:\n  url: https://x/launch\n  wait:\n    url: https://x/job\n    until: $poll.status == done\n    fail_if: $poll.status == failed\n",
    )]);
    let answers = [(503, "busy"), (201, "{}"), (200, r#"{"status": "failed"}"#)];
    let receiver = Receiver::new(&answers, Duration::ZERO);
    let dispatcher = dispatcher();
    dispatcher.start(secrets(), receiver.clone());
    tell(&dispatcher, &hooks, Event::OrderFailed, 7);
    assert_eq!(dispatcher.drain(MINUTE).await, 0);
    assert_eq!(
        receiver.urls(),
        ["https://x/launch", "https://x/launch", "https://x/job"]
    );
    // The request was taken, and what it started failed: so did the send.
    let last = dispatcher.log().last("w").unwrap();
    assert_eq!((last.ok, last.attempts, last.status), (false, 2, Some(201)));
    assert_eq!(
        last.error.as_deref(),
        Some("wait: $poll.status is 'failed'")
    );
}

// "Send test": once, whatever the retries say, without following the job.
#[tokio::test]
async fn a_test_is_sent_once_and_answered() {
    let dispatcher = dispatcher();
    let retried = webhook(
        "retry: {attempts: 3}\nwebhook:\n  url: https://x\n  wait:\n    url: https://x/job\n    until: $poll == done\n",
    );
    let own: Message = serde_json::from_value(json!({"order": null})).unwrap();
    for (answer, ok, error) in [
        ((500, "down"), false, Some("HTTP 500: down")),
        ((200, ""), true, None),
    ] {
        let receiver = Receiver::new(&[answer], Duration::ZERO);
        let job = Job::test("w", &retried, Some("https://shop"), own.clone());
        let sent = dispatcher.send_once(&*secrets(), &*receiver, job).await;
        assert_eq!(
            (sent.ok, sent.attempts, sent.error.as_deref()),
            (ok, 1, error)
        );
        assert_eq!(
            (sent.event.as_str(), sent.about),
            ("test", About { order: None })
        );
        assert_eq!(receiver.urls().len(), 1);
    }
    assert_eq!(dispatcher.log().history("w").len(), 2);
}

// A credential that cannot be read is told in the history, and nothing is sent.
#[tokio::test]
async fn a_credential_that_does_not_resolve_is_told() {
    let receiver = Receiver::new(&[(200, "")], Duration::ZERO);
    let hook = webhook("credential: cred-nope\nwebhook:\n  url: https://x\n");
    let job = Job::test("w", &hook, None, Message::new());
    let sent = dispatcher().send_once(&*secrets(), &*receiver, job).await;
    assert_eq!((sent.ok, sent.attempts, sent.status), (false, 0, None));
    assert!(sent.error.unwrap().starts_with("credential 'cred-nope': "));
    assert!(receiver.urls().is_empty());
}

// A receiver that is slow gets eight at a time, and one that never ends does
// not hold a shutdown: drain says how many were left.
#[tokio::test(start_paused = true)]
async fn the_load_on_a_receiver_is_bounded_and_so_is_the_drain() {
    let dispatcher = dispatcher();
    let receiver = Receiver::new(&[(200, "")], Duration::from_secs(10));
    dispatcher.start(secrets(), receiver.clone());
    let hooks = webhooks(&[("w", PLAIN)]);
    for order in 0..20 {
        tell(&dispatcher, &hooks, Event::OrderFailed, order);
    }
    assert_eq!(dispatcher.drain(Duration::from_secs(15)).await, 12);
    assert_eq!(dispatcher.drain(MINUTE).await, 0);
    assert_eq!(receiver.load.lock().unwrap().1, 8);
}

// Nothing sends yet: a thousand wait and the next one is dropped, not kept.
#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_the_new_message() {
    logs();
    let dispatcher = dispatcher();
    let hooks = webhooks(&[("w", PLAIN)]);
    for order in 0..1001 {
        tell(&dispatcher, &hooks, Event::OrderFailed, order);
    }
    assert_eq!(dispatcher.drain(Duration::ZERO).await, 1000);
    dispatcher.start(secrets(), Receiver::new(&[(200, "")], Duration::ZERO));
    assert_eq!(dispatcher.drain(MINUTE).await, 0);
    assert!(
        dispatcher
            .log()
            .history("w")
            .iter()
            .all(|d| d.about.order != Some(1000))
    );
}

// What was queued goes out even when the service lets go of the dispatcher;
// then the worker has nothing more to come, and ends.
#[tokio::test(start_paused = true)]
async fn the_worker_ends_after_its_dispatcher() {
    let dispatcher = dispatcher();
    let receiver = Receiver::new(&[(200, "")], Duration::ZERO);
    dispatcher.start(secrets(), receiver.clone());
    tell(
        &dispatcher,
        &webhooks(&[("w", PLAIN)]),
        Event::OrderFailed,
        7,
    );
    drop(dispatcher);
    tokio::time::sleep(MINUTE).await;
    assert_eq!(receiver.urls().len(), 1);
    // The worker held the receiver, and holds it no more.
    assert_eq!(std::sync::Arc::strong_count(&receiver), 1);
}

// The worker lives in the runtime that started it. With that gone nobody
// reads the queue, and a message is dropped instead of waited for.
#[test]
fn a_message_after_the_worker_ended_is_not_waited_for() {
    let runtime = || {
        let mut builder = tokio::runtime::Builder::new_current_thread();
        builder.enable_all().build().unwrap()
    };
    let dispatcher = dispatcher();
    let first = runtime();
    first.block_on(async {
        dispatcher.start(secrets(), Receiver::new(&[(200, "")], Duration::ZERO));
    });
    drop(first);
    tell(
        &dispatcher,
        &webhooks(&[("w", PLAIN)]),
        Event::OrderFailed,
        7,
    );
    assert_eq!(runtime().block_on(dispatcher.drain(MINUTE)), 0);
    assert!(dispatcher.log().last("w").is_none());
    // The engine is there for the service's other requests.
    let _engine: &http_rs::Engine = dispatcher.engine();
}
