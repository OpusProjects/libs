use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde::Serialize;
use serde_json::{Map, Value};
use utoipa::ToSchema;

use crate::runner::Runner;

// A job template of the controller: what can be launched.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct JobTemplate {
    pub id: i64,
    pub name: String,
    pub organization: Option<String>,
    // The inventory it runs on; None when it asks for one at launch.
    pub inventory: Option<i64>,
    // Without it, the limit of a launch is silently ignored and the job runs
    // on the whole inventory.
    pub accepts_limit: bool,
    // Without it, the variables of a launch are ignored in the same way.
    pub accepts_variables: bool,
}

// A job that was launched.
#[derive(Debug, Clone, PartialEq)]
pub struct Launched {
    pub job_id: i64,
    // Its page in the controller, for a person.
    pub url: String,
    // What the controller says it did not use of the launch request: with
    // `limit` in it, the job is running on every host.
    pub ignored: Vec<String>,
}

// How a job is now.
#[derive(Debug, Clone, PartialEq)]
pub struct JobState {
    // The controller's own word: pending, running, successful, failed...
    pub status: String,
    pub finished: bool,
    pub ok: bool,
}

// Why a launch gave no job. What to do next depends on which one it is, so
// there is no text without it.
#[derive(Debug, Clone, PartialEq)]
pub enum LaunchError {
    // Nothing started: the request could not be sent, or the controller
    // answered no. It can be launched again without risk.
    Refused(String),
    // No clear answer: the job may be running. Launching again could run it
    // twice, so look at the controller first.
    Unknown(String),
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchError::Refused(why) => write!(f, "the job did not start: {why}"),
            LaunchError::Unknown(why) => write!(f, "the job may have started: {why}"),
        }
    }
}

impl std::error::Error for LaunchError {}

// A trait used as `dyn AutomationPort` cannot have `async fn` methods, so each
// one returns a boxed future instead: `Pin` because an async block may borrow
// from itself, `Send` so a tokio task can move it between threads.
//
// The error is a text that says what happened and holds no secret.
pub type RunnerFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

pub type LaunchFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Launched, LaunchError>> + Send + 'a>>;

// The automation controller that runs the jobs, as a service uses it. In its
// tests, a service puts a double in its place.
//
// `id` is the name of the runner in the configuration: it goes to the log.
pub trait AutomationPort: Send + Sync {
    // Reachable, and the credential is accepted.
    fn check<'a>(&'a self, id: &'a str, runner: &'a Runner) -> RunnerFuture<'a, ()>;

    // The job templates that the credential can see, by name; or only the ones
    // with exactly this name, which can be several, one in each organization.
    fn templates<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        name: Option<&'a str>,
    ) -> RunnerFuture<'a, Vec<JobTemplate>>;

    // Whether the inventory has an enabled host of exactly this name.
    fn has_host<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        inventory: i64,
        host: &'a str,
    ) -> RunnerFuture<'a, bool>;

    // Whether it has a group of this name: a limit would mean both.
    fn has_group<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        inventory: i64,
        name: &'a str,
    ) -> RunnerFuture<'a, bool>;

    // Starts a job. `limit` is the part of the inventory it runs on, a host or
    // a pattern; None sends none, and the template decides.
    fn launch<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        template: i64,
        limit: Option<&'a str>,
        extra_vars: &'a Map<String, Value>,
    ) -> LaunchFuture<'a>;

    fn job<'a>(&'a self, id: &'a str, runner: &'a Runner, job: i64) -> RunnerFuture<'a, JobState>;

    // The end of what the job printed, at most this many bytes of it.
    fn output<'a>(
        &'a self,
        id: &'a str,
        runner: &'a Runner,
        job: i64,
        last_bytes: usize,
    ) -> RunnerFuture<'a, String>;

    // Asks for the job to be stopped. It ends a little later: `job` says when.
    fn cancel<'a>(&'a self, id: &'a str, runner: &'a Runner, job: i64) -> RunnerFuture<'a, ()>;
}
