use std::time::Duration;

use sqlx::postgres::PgConnection;
use sqlx::{Connection, PgPool};
use tokio::sync::Mutex;
use tracing::warn;

use crate::error::{DatabaseError, answer};

// How often an instance that waits asks whether the other one ended.
const ASK_AGAIN: Duration = Duration::from_secs(1);

// The only instance of a service that works on a database.
//
// A service that starts work on its own (a scheduler, a queue) must not run
// twice at once: each instance would take the unfinished work of the other for
// its own. So the one that works holds a lock in the database, on a number that
// the service chooses and always uses.
//
//   let instance = Instance::new(pool.clone(), 0x6d79_7365_7276);
//   loop {
//       if instance.hold().await? != Held::Kept {
//           // Nobody else works now: look after what was left unfinished.
//       }
//       work().await;
//   }
//
// The lock lasts as long as one connection, which is taken out of the pool for
// it. When this value is dropped or the process dies, the connection closes and
// PostgreSQL gives the lock to whoever waits.
pub struct Instance {
    pool: PgPool,
    lock: i64,
    state: Mutex<State>,
}

struct State {
    // The connection that holds the lock.
    connection: Option<PgConnection>,
    // The lock was held at some time, also when it no longer is.
    held_before: bool,
}

// How the lock is held after a call to `hold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    // Taken now, for the first time.
    Taken,
    // Held since the last call: nobody else had it in between.
    Kept,
    // It was lost (the database restarted, the network failed) and was taken
    // again now. Another instance may have worked in between.
    TakenAgain,
}

impl Instance {
    pub fn new(pool: PgPool, lock: i64) -> Self {
        Self {
            pool,
            lock,
            state: Mutex::new(State {
                connection: None,
                held_before: false,
            }),
        }
    }

    // Comes back when this is the only instance, however long that takes, and
    // says whether it was all the time since the last call. To be called before
    // each round of work: what checks the lock is this call.
    //
    // An error is a database that does not answer: do not work, and call again.
    // It can be given up at any moment (a timeout, a shutdown): nothing stays
    // behind, and the next call goes on from there.
    pub async fn hold(&self) -> Result<Held, DatabaseError> {
        let mut state = self.state.lock().await;
        if let Some(connection) = state.connection.as_mut() {
            let Err(lost) = answer(connection.ping()).await else {
                return Ok(Held::Kept);
            };
            warn!(error = %lost, "Lost the lock of the only instance: taking it again");
            state.connection = None;
        }
        state.connection = Some(self.take().await?);
        // Writes the new value and gives the one it had.
        Ok(match std::mem::replace(&mut state.held_before, true) {
            true => Held::TakenAgain,
            false => Held::Taken,
        })
    }

    // A connection of its own that has the lock.
    //
    // It asks again and again, instead of letting PostgreSQL wait for the lock:
    // that way it notices a connection that broke while waiting, and a caller
    // that gives up leaves no query behind that would still get the lock.
    async fn take(&self) -> Result<PgConnection, DatabaseError> {
        let mut connection = self.pool.acquire().await?.detach();
        answer(keep_alive(&mut connection)).await?;
        let mut told = false;
        loop {
            let asked = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)").bind(self.lock);
            if answer(asked.fetch_one(&mut connection)).await? {
                return Ok(connection);
            }
            if !told {
                warn!("Another instance is using this database: waiting for it to end");
                told = true;
            }
            tokio::time::sleep(ASK_AGAIN).await;
        }
    }
}

// Has PostgreSQL ask whether this end still lives: after 30 silent seconds,
// three times, 10 seconds apart. By default it asks after two hours, and that
// long a machine that died would keep the lock from the one that replaces it.
//
// `Instance` does it by itself. It is for a service that holds another lock on
// a connection of its own.
pub async fn keep_alive(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT set_config('tcp_keepalives_idle', '30', false), \
         set_config('tcp_keepalives_interval', '10', false), \
         set_config('tcp_keepalives_count', '3', false)",
    )
    .execute(connection)
    .await
    .map(|_| ())
}
