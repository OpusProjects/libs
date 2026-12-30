// ascender-rs: a client of the API that Ascender and AWX share (/api/v2).
//
// Both are automation controllers: they keep job templates, and run them on the
// hosts of an inventory. A service that has something to run there needs the
// same few things, and this crate holds them:
//
// - `runner`: Runner, the controller as an item of the configuration, and what
//   is wrong with it
// - `port`: AutomationPort, the interface a service codes against, and the types
//   it speaks (JobTemplate, Launched, JobState, LaunchError)
// - `client`: Ascender, the AutomationPort over HTTP
//
// The requests leave through http-rs, and the credential is resolved for each
// one through secrets-rs, so a changed token is used at once. What to launch,
// when, and what the end of a job means is the service's business.

pub mod client;
pub mod port;
pub mod runner;

pub use client::Ascender;
pub use port::{
    AutomationPort, JobState, JobTemplate, LaunchError, LaunchFuture, Launched, RunnerFuture,
};
pub use runner::{Runner, RunnerType};
