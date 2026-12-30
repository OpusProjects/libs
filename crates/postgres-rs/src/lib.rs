// postgres-rs: a service and its PostgreSQL database.
//
// Every service that keeps something in a database repeats the same start: read
// where it is, wait until it is up, see that it is recent enough, bring its
// tables up to date. And one that works on its own, with nobody asking, has to
// be alone on its database. This crate holds both:
//
// - `config`: DatabaseConfig, the `database` section of a configuration, and
//   what is wrong with it
// - `connect`: from that section and a credential to a pool that is ready
// - `instance`: Instance, which holds a lock on the database so that only one
//   instance of the service works at a time
// - `error`: DatabaseError, why there is no database
//
// The tables, the queries and the migrations are the service's. The credential
// comes in already resolved (a map of field names to values), so where it is
// stored is the service's business too.

pub mod config;
pub mod connect;
pub mod error;
pub mod instance;

pub use config::{DatabaseConfig, DatabaseTls};
pub use connect::{OLDEST_SUPPORTED, connect, options};
pub use error::DatabaseError;
pub use instance::{Held, Instance, keep_alive};
