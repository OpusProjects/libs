// What the integration tests share: a service that tells its orders, and a
// receiver that answers what it is told to and records what it got.
#![allow(dead_code)] // each test binary compiles this file and uses a part

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_rs::{HttpSenderPort, OutboundRequest, OutboundResponse, SendFuture};
use secrets_rs::mock::MockSecrets;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use webhooks_rs::{Dispatcher, Message, Service, Topic, Webhook};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    OrderPlaced,
    OrderFailed,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Orders {
    pub shop: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct About {
    pub order: Option<u64>,
}

#[derive(Serialize, ToSchema)]
pub struct Shown {
    pub shop: String,
}

impl Topic for Orders {
    type Event = Event;
    type About = About;
    type Shown = Shown;
    const FIELDS: &'static [&'static str] = &["shop"];
    const EVENT_FIELDS: &'static [&'static str] =
        &["event", "webhook", "description", "at", "url", "order"];

    fn about(message: &Message) -> About {
        About {
            order: message.get("order").and_then(Value::as_u64),
        }
    }

    fn shown(&self) -> Shown {
        Shown {
            shop: self.shop.clone(),
        }
    }
}

pub fn webhook(yaml: &str) -> Webhook<Orders> {
    serde_saphyr::from_str(&format!("shop: madrid\nevents: [order_failed]\n{yaml}")).unwrap()
}

pub const PLAIN: &str = "webhook:\n  url: https://x\n";

pub fn dispatcher() -> Dispatcher<Orders> {
    Dispatcher::new(Service {
        user_agent: "example/1.2".into(),
        event_header: "X-Example-Event".into(),
        metrics_prefix: "example".into(),
    })
}

pub fn failed(order: u64) -> Message {
    let fields = json!({"event": "order_failed", "order": order});
    serde_json::from_value(fields).unwrap()
}

pub fn secrets() -> Arc<MockSecrets> {
    Arc::new(MockSecrets::new().with("cred-chat", [("url", "https://chat/s3cret")]))
}

// Answers in order, the last one forever, each after `takes`.
pub struct Receiver {
    answers: Mutex<VecDeque<(u16, &'static str)>>,
    takes: Duration,
    pub got: Mutex<Vec<OutboundRequest>>,
    // Requests being answered now, and the most there were at once.
    pub load: Mutex<(usize, usize)>,
}

impl Receiver {
    pub fn new(answers: &[(u16, &'static str)], takes: Duration) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.iter().copied().collect()),
            takes,
            got: Mutex::default(),
            load: Mutex::default(),
        })
    }

    pub fn urls(&self) -> Vec<String> {
        self.got
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.url.clone())
            .collect()
    }
}

impl HttpSenderPort for Receiver {
    fn send(&self, request: OutboundRequest) -> SendFuture<'_> {
        self.got.lock().unwrap().push(request);
        let mut answers = self.answers.lock().unwrap();
        let next = answers.pop_front().unwrap();
        if answers.is_empty() {
            answers.push_back(next);
        }
        Box::pin(async move {
            {
                let mut load = self.load.lock().unwrap();
                load.0 += 1;
                load.1 = load.1.max(load.0);
            }
            tokio::time::sleep(self.takes).await;
            self.load.lock().unwrap().0 -= 1;
            Ok(OutboundResponse {
                status: next.0,
                body: next.1.into(),
                headers: Vec::new(),
            })
        })
    }
}
