mod support;

use std::time::Duration;

use postgres_rs::{Held, Instance, connect, keep_alive, options};
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use support::{Way, database, open};

// Two instances of a service on one database: who works, and what each one
// learns when the lock goes away.

const LOCK: i64 = 0x7465_7374;
// Long enough to ask for the lock, and short enough to do it a few times.
const A_MOMENT: Duration = Duration::from_millis(500);

// The pool of one instance.
async fn pool() -> (PgPool, impl AsyncFn() -> PgPool) {
    let (config, credential) = database().await;
    let options = options(&config, &credential, "tests").unwrap();
    let another = async move || {
        connect(&config, options.clone(), 0, &Migrator::DEFAULT)
            .await
            .unwrap()
    };
    (another().await, another)
}

async fn waits(instance: &Instance) -> bool {
    tokio::time::timeout(A_MOMENT, instance.hold())
        .await
        .is_err()
}

#[tokio::test]
async fn one_instance_at_a_time_works_on_a_database() {
    let (pool, another) = pool().await;
    let first = Instance::new(pool.clone(), LOCK);
    let second = Instance::new(another().await, LOCK);
    assert_eq!(first.hold().await.unwrap(), Held::Taken);
    assert_eq!(first.hold().await.unwrap(), Held::Kept);
    assert!(waits(&second).await, "the first one has it");
    // Another number is another lock.
    let other = Instance::new(another().await, LOCK + 1);
    assert_eq!(other.hold().await.unwrap(), Held::Taken);
    drop(other);

    // The database ends the connection, and the second instance is quicker.
    sqlx::query(
        "SELECT pg_terminate_backend(pid) FROM pg_locks \
         WHERE locktype = 'advisory' AND granted AND database = \
         (SELECT oid FROM pg_database WHERE datname = current_database())",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(second.hold().await.unwrap(), Held::Taken);
    assert!(waits(&first).await, "it knows that it lost it");
    // Giving up once does not make it forget that it had the lock before.
    let (held, ()) = tokio::join!(first.hold(), async {
        // Long enough for the first one to ask, and be told no, again.
        tokio::time::sleep(A_MOMENT * 3).await;
        drop(second);
    });
    assert_eq!(held.unwrap(), Held::TakenAgain);
    assert_eq!(first.hold().await.unwrap(), Held::Kept);
}

#[tokio::test]
async fn a_network_that_swallows_everything_does_not_stop_it() {
    let (mut config, credential) = database().await;
    let way = Way::to(&config).await;
    config.host = "127.0.0.1".to_string();
    config.port = way.port;
    let options = options(&config, &credential, "tests").unwrap();
    let pool = connect(&config, options, 0, &Migrator::DEFAULT)
        .await
        .unwrap();
    let instance = Instance::new(pool, LOCK);
    assert_eq!(instance.hold().await.unwrap(), Held::Taken);
    way.cut();
    let limit = Duration::from_secs(30);
    let held = tokio::time::timeout(limit, instance.hold()).await;
    assert_eq!(held.expect("it gives up").unwrap(), Held::TakenAgain);
}

#[tokio::test]
async fn a_database_that_is_away_is_an_error() {
    let (pool, _) = pool().await;
    let instance = Instance::new(pool.clone(), LOCK);
    pool.close().await;
    assert!(instance.hold().await.is_err());
}

// PostgreSQL's own two hours would keep the lock of a machine that died from
// the one that replaces it.
#[tokio::test]
async fn a_dead_instance_is_noticed_in_a_minute() {
    let (config, credential) = database().await;
    let mut connection = open(&options(&config, &credential, "tests").unwrap()).await;
    keep_alive(&mut connection).await.unwrap();
    for (setting, value) in [("idle", "30"), ("interval", "10"), ("count", "3")] {
        let found: String = sqlx::query_scalar("SELECT current_setting($1)")
            .bind(format!("tcp_keepalives_{setting}"))
            .fetch_one(&mut connection)
            .await
            .unwrap();
        assert_eq!(found, value, "{setting}");
    }
}
