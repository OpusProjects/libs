// projects-rs: the git projects of a service, repositories it pulls again and
// again, for the scripts or the settings in them.
//
// Cloning and pulling is git-rs. What a service repeats around it is here:
//
// - `checkout`: one pull at a time for each checkout, its credential, its time
//   limit, the commits before and after it, and the metrics of git requests
// - `health`: whether the pulls of a project still work, and its last runs. It
//   also fits other work that repeats, such as asking a system for its data
// - `defaults`: the values of the keys a project item leaves out
//
// The project item itself, when each one is pulled, and what a new commit
// means are the service's business.

pub mod checkout;
pub mod defaults;
pub mod health;

pub use checkout::{Pulled, checkout_lock, count_git_request, pull, resolve_credential};
pub use defaults::{default_branch, default_timeout_seconds};
pub use health::{HISTORY, RunOrigin, RunRecord, RunTrigger, SyncHealth, SyncHealthRegistry};
