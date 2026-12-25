// webhooks-rs — telling other systems what happened in a service.
//
// A webhook says which events it wants and describes the HTTP request that
// tells them (http-rs). Any receiver that takes an HTTP request will do: the
// body is a template, shaped into whatever that receiver expects.
//
// - `webhook`: Webhook, one item of the configuration, and its load checks
// - `topic`: Topic, what a service brings: its events, their fields, and the
//   keys that choose among them
// - `message`: the body and headers one message becomes, and the test message
// - `delivery`: Delivery and DeliveryLog, how each webhook's last sends went
// - `dispatcher`: Dispatcher, the queue, the worker that sends it, and "send
//   one now"
// - `listing`: what a listing and a detail page answer about a webhook
//
// What happened is the service's to say. This crate never makes an event: it
// takes a message (a JSON object) and carries it.

pub mod delivery;
pub mod dispatcher;
pub mod listing;
pub mod message;
pub mod topic;
pub mod webhook;

// The names a service uses most, at the crate root.
pub use delivery::{Delivery, DeliveryLog};
pub use dispatcher::{Dispatcher, Job, Service};
pub use listing::{RequestInfo, WebhookDetail, WebhookSummary};
pub use message::{Message, rfc3339};
pub use topic::Topic;
pub use webhook::{ContentType, Webhook, WebhookRequest};
