// metrics-rs: the Prometheus metrics every service has.
//
// What a service measures about its own work is its own. Around that, each
// one needs the same things, and this crate holds them:
//
// - `recorder`: the recorder of the process, its histogram buckets, the
//   build info, and the text of the /metrics page
// - `requests`: the middleware that counts and times every HTTP request
// - `process`: the memory, CPU time, threads and open files of the process
// - `access`: who may read /metrics when it is not public
//
// The names of the metrics start with a prefix the service passes in. The
// service keeps its /metrics handler, and sets its own gauges there.

pub mod access;
mod process;
pub mod recorder;
pub mod requests;

pub use access::authorize;
pub use recorder::{install, record_build_info, render};
pub use requests::track_requests;
