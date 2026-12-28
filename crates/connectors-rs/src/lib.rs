// connectors-rs — the scripts people write to connect a service to a system.
//
// A connector is a program in any language: it gets its settings and its
// credentials in the environment, prints its answer, and ends with 0. What a
// service has to get right around it is the same for every kind of answer, and
// this crate holds it:
//
// - `script`: Script, which runs one with a clean environment, its
//   credentials, and a limit on its time and on what it prints
// - `venv`: the Python virtual environment of a project, built from its
//   requirements.txt
// - `environment`: which of the service's own variables a script may see
// - `redact`: removing the values of the credentials from what a script says
//
// What the answer means, and where the scripts come from, is the service's
// business: this crate hands back bytes.

pub mod environment;
pub mod redact;
pub mod script;
pub mod venv;

pub use redact::redact_values;
pub use script::{Failure, Output, Script, ScriptError, find, spawn};
pub use venv::{MockVenv, PyVenv, VenvError, VenvFuture, VenvOutcome, VenvPort};
