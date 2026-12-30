// What the two test files share: a database for each test, and servers that
// stand between a test and the real one.
#![allow(dead_code)] // each test binary uses its part

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use postgres_rs::{DatabaseConfig, DatabaseTls, options};
use sqlx::Connection;
use sqlx::postgres::{PgConnectOptions, PgConnection};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

// The variable that names the PostgreSQL of the tests. Not DATABASE_URL, which
// many have pointing at a database they care about.
const VARIABLE: &str = "POSTGRES_TEST_URL";

const HOW: &str = "these tests need a throwaway PostgreSQL, with a user that can create databases:

    docker run --rm -d --name libs-postgres -e POSTGRES_PASSWORD=test \\
      -p 127.0.0.1:5433:5432 postgres:18
    export POSTGRES_TEST_URL=postgres://postgres:test@127.0.0.1:5433/postgres

or leave them out with `cargo test --workspace --exclude postgres-rs`";

pub fn credential(username: &str, password: &str) -> HashMap<String, String> {
    HashMap::from([
        ("username".to_string(), username.to_string()),
        ("password".to_string(), password.to_string()),
    ])
}

// The section of a database that is not looked for, only asked about.
pub fn section(host: &str, port: u16) -> DatabaseConfig {
    DatabaseConfig {
        host: host.to_string(),
        port,
        name: "x".to_string(),
        credential: "cred-db".to_string(),
        tls: DatabaseTls::Disable,
        ca_file: None,
        max_connections: 2,
        wait_seconds: 0,
    }
}

// A new, empty database for one test, as a service has it: a section and a
// credential. Nothing removes it, since the server is a throwaway one.
pub async fn database() -> (DatabaseConfig, HashMap<String, String>) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let Ok(address) = std::env::var(VARIABLE) else {
        panic!("{VARIABLE} is not set: {HOW}");
    };
    let address = url::Url::parse(&address).expect("the variable holds an address");
    let mut config = section(
        address.host_str().expect("it names a host"),
        address.port().unwrap_or(5432),
    );
    config.name = address.path().trim_start_matches('/').to_string();
    let credential = credential(address.username(), address.password().unwrap_or(""));

    let mut admin = open(&options(&config, &credential, "tests").unwrap()).await;
    let name = format!(
        "test_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    );
    // A server that outlives the tests may have one of the same name, of an
    // older process.
    for statement in [
        format!("DROP DATABASE IF EXISTS {name}"),
        format!("CREATE DATABASE {name}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut admin)
            .await
            .expect("the user can create databases");
    }
    config.name = name;
    (config, credential)
}

pub async fn open(options: &PgConnectOptions) -> PgConnection {
    PgConnection::connect_with(options).await.expect("connects")
}

// A way to the database that can fail: it passes everything on until `cut`.
// From then on the client hears nothing more, as when a network swallows
// everything, while the database sees that the connection ended. New
// connections pass again.
pub struct Way {
    pub port: u16,
    cut: watch::Sender<()>,
}

impl Way {
    pub async fn to(config: &DatabaseConfig) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (cut, _) = watch::channel(());
        let to = (config.host.clone(), config.port);
        let cuts = cut.clone();
        tokio::spawn(async move {
            loop {
                let (mut client, _) = listener.accept().await.unwrap();
                let mut server = TcpStream::connect(&to).await.unwrap();
                let mut cut = cuts.subscribe();
                tokio::spawn(async move {
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut client, &mut server) => {}
                        _ = cut.changed() => {
                            drop(server);
                            // The client's end stays open, and silent.
                            std::future::pending::<()>().await;
                        }
                    }
                });
            }
        });
        Self { port, cut }
    }

    pub fn cut(&self) {
        self.cut.send(()).unwrap();
    }
}
