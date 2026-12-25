// http-rs — one HTTP request, described in YAML and sent.
//
// An item that reaches another system (a webhook, a call to an API) says in the
// configuration where the request goes, how it authenticates and signs, which
// answers count and how it travels. This crate reads that, checks it when the
// configuration loads, and sends it:
//
// - `spec`: HttpSpec and what is inside it (auth, signature, TLS, rate limit),
//   Retry and Wait, each with everything that is wrong with it as messages
// - `template`: the `$` templates a request is written with, and the conditions
//   that read an answer
// - `engine`: Engine, which turns a spec into a request, sends it, tries it
//   again, and follows what it started
// - `port`: HttpSenderPort, the one trait every request leaves through
// - `client`: ReqwestSender, the port over reqwest
//
// What a request is about (its event, its file, its body) is the service's:
// it arrives as the roots a template may name. Credentials are resolved
// through secrets-rs, once per send.

pub mod client;
pub mod engine;
pub mod port;
pub mod spec;
pub mod template;

// The names a service uses most, at the crate root.
pub use client::ReqwestSender;
pub use engine::{Call, Credentials, Engine, Outcome, Payload};
pub use port::{HttpSenderPort, OutboundRequest, OutboundResponse, SendError, SendFuture};
pub use spec::{HttpSpec, Retry, Wait};
pub use template::{Allowed, Scope};
