use std::collections::VecDeque;

use dashmap::DashMap;
use serde::Serialize;
use utoipa::ToSchema;

// One send of a webhook, for the API and the UI. `A` is what it was about, in
// the service's words (Topic::About); in the JSON its fields sit beside these.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Delivery<A> {
    pub event: String,
    #[serde(flatten)]
    #[schema(inline)]
    pub about: A,
    // Unix seconds.
    pub at: u64,
    pub ok: bool,
    pub attempts: u32,
    // The receiver's HTTP status, when it answered.
    pub status: Option<u16>,
    pub error: Option<String>,
}

// How many sends each webhook keeps. In memory: a restart starts it over.
pub const DELIVERY_HISTORY: usize = 50;

// Each webhook's recent sends, newest first.
pub struct DeliveryLog<A> {
    sends: DashMap<String, VecDeque<Delivery<A>>>,
}

// By hand: `#[derive(Default)]` would ask for `A: Default`, which an empty
// log does not need.
impl<A> Default for DeliveryLog<A> {
    fn default() -> Self {
        Self {
            sends: DashMap::new(),
        }
    }
}

impl<A: Clone> DeliveryLog<A> {
    pub fn last(&self, webhook_id: &str) -> Option<Delivery<A>> {
        self.sends.get(webhook_id).and_then(|h| h.front().cloned())
    }

    pub fn history(&self, webhook_id: &str) -> Vec<Delivery<A>> {
        self.sends
            .get(webhook_id)
            .map(|h| h.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn record(&self, webhook_id: &str, delivery: Delivery<A>) {
        let mut history = self.sends.entry(webhook_id.to_string()).or_default();
        history.push_front(delivery);
        history.truncate(DELIVERY_HISTORY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topic::example::About;
    use serde_json::json;

    fn delivery(order: u64) -> Delivery<About> {
        Delivery {
            event: "order_failed".into(),
            about: About { order: Some(order) },
            at: 1,
            ok: false,
            attempts: 4,
            status: Some(500),
            error: Some("HTTP 500: down".into()),
        }
    }

    #[test]
    fn the_newest_are_kept_first_and_the_oldest_go() {
        let log = DeliveryLog::default();
        assert!(log.last("w").is_none() && log.history("w").is_empty());
        for order in 0..60 {
            log.record("w", delivery(order));
        }
        let kept: Vec<Option<u64>> = log.history("w").iter().map(|d| d.about.order).collect();
        assert_eq!(kept.len(), DELIVERY_HISTORY);
        assert_eq!((kept[0], kept[49]), (Some(59), Some(10)));
        assert_eq!(log.last("w").unwrap().about.order, Some(59));
        assert!(log.last("other").is_none());
    }

    // What it was about is one more field, not an object inside.
    #[test]
    fn a_delivery_is_one_flat_object() {
        assert_eq!(
            serde_json::to_value(delivery(7)).unwrap(),
            json!({
                "event": "order_failed",
                "order": 7,
                "at": 1,
                "ok": false,
                "attempts": 4,
                "status": 500,
                "error": "HTTP 500: down",
            })
        );
    }
}
