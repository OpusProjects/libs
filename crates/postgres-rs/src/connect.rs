use std::collections::HashMap;
use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgConnection, PgPoolOptions, PgSslMode};
use sqlx::{ConnectOptions, Connection, PgPool};
// tokio's clock, not std's: the same time in production, and the one that a
// test with virtual time moves.
use tokio::time::Instant;
use tracing::warn;

use crate::config::{DatabaseConfig, DatabaseTls};
use crate::error::{DatabaseError, answer};

// The oldest major version that still gets corrections from PostgreSQL, for a
// service that needs nothing newer.
pub const OLDEST_SUPPORTED: u32 = 15;

// How long between two tries at a database that is starting.
const TRY_AGAIN: Duration = Duration::from_secs(1);

// How long a query waits for a free connection of the pool. It then fails and
// says so, instead of piling up behind the others.
const ACQUIRE: Duration = Duration::from_secs(10);

// PostgreSQL's code for "the database is starting" (or stopping).
const NOT_READY: &str = "57P03";

// How to connect: the address of the configuration, and the `username` and the
// `password` of the credential. `application` is the name that the
// administrator of the database sees for these connections (pg_stat_activity).
//
// The answer can be changed before it is used. Do not print it: its Debug has
// the password.
pub fn options(
    config: &DatabaseConfig,
    credential: &HashMap<String, String>,
    application: &str,
) -> Result<PgConnectOptions, DatabaseError> {
    let field = |name: &'static str| {
        credential
            .get(name)
            .filter(|value| !value.is_empty())
            .ok_or(DatabaseError::NoField(name))
    };
    // Without new_without_pgpass, a ~/.pgpass of whoever starts the service
    // would fill in what the configuration doesn't say.
    let mut options = PgConnectOptions::new_without_pgpass()
        .host(&config.host)
        .port(config.port)
        .database(&config.name)
        .username(field("username")?)
        .password(field("password")?)
        .application_name(application)
        .ssl_mode(match config.tls {
            DatabaseTls::VerifyFull => PgSslMode::VerifyFull,
            DatabaseTls::VerifyCa => PgSslMode::VerifyCa,
            DatabaseTls::Require => PgSslMode::Require,
            DatabaseTls::Disable => PgSslMode::Disable,
        });
    if let Some(file) = &config.ca_file {
        options = options.ssl_root_cert(file);
    }
    // At its default level, each statement would be a line of the log.
    Ok(options.log_statements(tracing::log::LevelFilter::Trace))
}

// A database that is ready: reachable (it often starts together with the
// service, and later), of the major version `oldest` or a newer one, and with
// the migrations of the service done.
//
// `config` says how long to wait and how many connections the pool has;
// `options` are the ones made from it.
pub async fn connect(
    config: &DatabaseConfig,
    options: PgConnectOptions,
    oldest: u32,
    migrations: &Migrator,
) -> Result<PgPool, DatabaseError> {
    let wait = Duration::from_secs(config.wait_seconds);
    let mut connection = first_connection(&options, wait).await?;
    // 180003 is version 18.3.
    let version = "SELECT current_setting('server_version_num')::int / 10000";
    let found: i32 = answer(sqlx::query_scalar(version).fetch_one(&mut connection)).await?;
    let found = found.unsigned_abs();
    if found < oldest {
        return Err(DatabaseError::TooOld { found, oldest });
    }
    // With no time limit, since a migration can take long. sqlx takes a lock of
    // its own for them, so two instances that start together don't both do them.
    migrations
        .run(&mut connection)
        .await
        .map_err(DatabaseError::Migrations)?;
    connection.close().await?;
    let pool = PgPoolOptions::new()
        .max_connections(config.max_connections)
        .acquire_timeout(ACQUIRE)
        .connect_with(options)
        .await?;
    Ok(pool)
}

// Tries until the database answers or the time is up.
async fn first_connection(
    options: &PgConnectOptions,
    wait: Duration,
) -> Result<PgConnection, DatabaseError> {
    let start = Instant::now();
    loop {
        let error = match answer(PgConnection::connect_with(options)).await {
            Ok(connection) => return Ok(connection),
            Err(error) => error,
        };
        if !may_pass(&error) || start.elapsed() >= wait {
            return Err(error);
        }
        warn!(error = %error, "Waiting for the database");
        tokio::time::sleep(TRY_AGAIN).await;
    }
}

// Whether waiting can help. A wrong password, a database that does not exist or
// a certificate that is not trusted is the same a second later.
fn may_pass(error: &DatabaseError) -> bool {
    match error {
        DatabaseError::Database(sqlx::Error::Database(said)) => {
            said.code().as_deref() == Some(NOT_READY)
        }
        DatabaseError::Database(sqlx::Error::Tls(_) | sqlx::Error::Configuration(_)) => false,
        _ => true,
    }
}
