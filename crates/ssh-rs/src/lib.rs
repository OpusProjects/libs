// ssh-rs — running something on another host over SSH.
//
// A service that reaches many hosts has to get the same things right every
// time: who the host is, what happened when a connection is cut half-way, and
// how to stop what it started. This crate holds them:
//
// - `connect`: a session with one host, directly or through a jump host, with
//   its host key checked as the caller explicitly says
// - `known_hosts`: the file of host keys, as OpenSSH and ssh-keyscan write it
// - `run`: one command on a session, its output piece by piece, and how it ended
// - `script`: the command line that runs a script sent over standard input
// - `job`: a script with a time limit that holds on the host itself, secrets
//   that no command line shows, and a way to stop it from another session
// - `windows`: the same jobs on a Windows host, in PowerShell
//
// What to run, on which hosts and how many at a time is the service's business.

pub mod connect;
pub mod job;
pub mod known_hosts;
pub mod run;
pub mod script;
mod windows;

pub use connect::{ConnectError, Endpoint, HostKeys, Login, Secret, Session, read_key};
pub use job::{Job, JobEnd, JobId, Platform, Stream};
pub use known_hosts::{HostKeyCheck, KnownHosts};
pub use run::{End, Finished, NotSent, Piece, Running};
pub use script::{shell_quote, stream_command, under_sh};
