use std::fmt::Debug;

use serde::Serialize;
use serde::de::DeserializeOwned;
use utoipa::ToSchema;

use crate::message::Message;

// What a service's webhooks are about: the one thing two services do not
// share. The crate reads, checks, queues and sends a webhook without knowing
// what an event means; everything it has to ask is here.
//
// The type that implements it holds the keys a webhook has only in this
// service, the ones that choose WHICH of its events are told:
//
//   #[derive(Debug, Clone, PartialEq, Deserialize)]
//   #[serde(deny_unknown_fields)]
//   pub struct Orders {
//       pub shop: String,
//   }
//
// In the YAML those keys sit beside the shared ones, not under a key of their
// own (see Webhook's Deserialize).
//
// The associated types (`type Event`) are how a trait names types it does not
// know: `Webhook<Orders>` has a `Vec<Orders::Event>`, so a webhook of one
// service cannot be given an event of another, and the compiler says so.
pub trait Topic: Clone + Debug + PartialEq + DeserializeOwned + Send + Sync + 'static {
    // The events that exist, an enum that reads and writes snake_case names.
    // An event that is not one of them fails the load.
    type Event: Copy
        + Debug
        + PartialEq
        + DeserializeOwned
        + Serialize
        + ToSchema
        + Send
        + Sync
        + 'static;

    // What a delivery says it was about (`{"order": 7}`), for the history.
    type About: Clone + Debug + Serialize + ToSchema + Send + Sync + 'static;

    // This type's keys as a listing shows them.
    type Shown: Serialize + ToSchema;

    // This type's keys in the YAML, by name: what tells them from the shared
    // ones, so that a key neither knows is an error.
    const FIELDS: &'static [&'static str];

    // The fields of a message, which `$event.<field>` may name. Checked when
    // the configuration loads, so a typo fails there and not on a send.
    const EVENT_FIELDS: &'static [&'static str];

    // What is wrong with these keys, given the events the webhook wants.
    fn errors(&self, _events: &[Self::Event]) -> Vec<String> {
        Vec::new()
    }

    // Read from the message, so a delivery says what was really sent. A test
    // message is about nothing in particular.
    fn about(message: &Message) -> Self::About;

    fn shown(&self) -> Self::Shown;
}

// A topic for this crate's own tests: a shop that tells its orders.
#[cfg(test)]
pub(crate) mod example {
    use super::*;
    use serde::Deserialize;
    use serde_json::Value;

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
        // For order_placed: only orders above this many items.
        #[serde(default)]
        pub above: Option<u64>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
    pub struct About {
        pub order: Option<u64>,
    }

    #[derive(Debug, Serialize, ToSchema)]
    pub struct Shown {
        pub shop: String,
    }

    impl Topic for Orders {
        type Event = Event;
        type About = About;
        type Shown = Shown;
        const FIELDS: &'static [&'static str] = &["shop", "above"];
        const EVENT_FIELDS: &'static [&'static str] = &[
            "event",
            "webhook",
            "description",
            "at",
            "url",
            "order",
            "shop",
        ];

        fn errors(&self, events: &[Event]) -> Vec<String> {
            let misplaced = self.above.is_some() && !events.contains(&Event::OrderPlaced);
            misplaced
                .then(|| "above needs the order_placed event".to_string())
                .into_iter()
                .collect()
        }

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

    // A topic with nothing to check says nothing.
    #[derive(Debug, Clone, PartialEq, Deserialize)]
    struct Anything {}

    impl Topic for Anything {
        type Event = Event;
        type About = About;
        type Shown = About;
        const FIELDS: &'static [&'static str] = &[];
        const EVENT_FIELDS: &'static [&'static str] = &[];

        fn about(_message: &Message) -> About {
            About { order: None }
        }

        fn shown(&self) -> About {
            Self::about(&Message::new())
        }
    }

    #[test]
    fn a_topic_without_checks_has_no_errors() {
        assert!(Anything {}.errors(&[Event::OrderPlaced]).is_empty());
        assert_eq!(Anything {}.shown(), About { order: None });
    }

    // The history says what the message said, whoever wrote the message.
    #[test]
    fn what_a_delivery_was_about_is_read_from_its_message() {
        let message = Message::from_iter([("order".to_string(), Value::from(7))]);
        assert_eq!(Orders::about(&message), About { order: Some(7) });
        assert_eq!(Orders::about(&Message::new()), About { order: None });
    }
}
