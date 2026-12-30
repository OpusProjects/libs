mod support;

use std::time::{Duration, Instant};

use postgres_rs::{DatabaseConfig, DatabaseError, DatabaseTls, OLDEST_SUPPORTED, connect, options};
use sqlx::migrate::Migrator;
use sqlx::postgres::PgSslMode;
use support::{credential, database, section};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

// From the section of a configuration to a pool, against a real PostgreSQL and
// against servers that are not ready, not safe or not there.

// The migrations of a service, from files as it has them.
async fn migrations(files: &[(&str, &str)]) -> Migrator {
    let folder = tempfile::tempdir().unwrap();
    for (name, sql) in files {
        std::fs::write(folder.path().join(name), sql).unwrap();
    }
    Migrator::new(folder.path()).await.unwrap()
}

#[test]
fn the_options_come_from_the_section_and_the_credential() {
    let mut config = section("db.example.com", 5433);
    for (tls, mode) in [
        (DatabaseTls::VerifyFull, "VerifyFull"),
        (DatabaseTls::VerifyCa, "VerifyCa"),
        (DatabaseTls::Require, "Require"),
        (DatabaseTls::Disable, "Disable"),
    ] {
        config.tls = tls;
        config.ca_file = Some("/etc/db-ca.pem".to_string());
        let options = options(&config, &credential("svc", "s3cret"), "my-service").unwrap();
        assert_eq!(options.get_host(), "db.example.com");
        assert_eq!(options.get_port(), 5433);
        assert_eq!(options.get_username(), "svc");
        assert_eq!(options.get_database(), Some("x"));
        assert_eq!(options.get_application_name(), Some("my-service"));
        let chosen: PgSslMode = options.get_ssl_mode();
        assert_eq!(format!("{chosen:?}"), mode);
    }
}

#[test]
fn a_credential_without_a_field_is_told() {
    let config = section("db", 5432);
    for (username, password, missing) in [("", "x", "username"), ("svc", "", "password")] {
        let error = options(&config, &credential(username, password), "tests").unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("the database credential has no {missing}")
        );
    }
}

#[tokio::test]
async fn a_database_is_migrated_once_and_ready() {
    let (config, credential) = database().await;
    let options = options(&config, &credential, "my-service").unwrap();
    let first = [("1_first.sql", "CREATE TABLE things (id int)")];
    let pool = connect(
        &config,
        options.clone(),
        OLDEST_SUPPORTED,
        &migrations(&first).await,
    )
    .await
    .unwrap();
    let seen: (String, i64) =
        sqlx::query_as("SELECT current_setting('application_name'), (SELECT count(*) FROM things)")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(seen, ("my-service".to_string(), 0));
    assert_eq!(pool.options().get_max_connections(), 2);

    // The next version of the service brings one more, and one that is wrong.
    let next = [
        first[0],
        ("2_next.sql", "ALTER TABLE things ADD name text"),
        ("3_wrong.sql", "ALTER TABLE nothing ADD name text"),
    ];
    let error = connect(&config, options, OLDEST_SUPPORTED, &migrations(&next).await)
        .await
        .unwrap_err();
    assert!(matches!(error, DatabaseError::Migrations(_)));
    assert!(
        error.to_string().starts_with("migrations: ") && error.to_string().contains("nothing"),
        "{error}"
    );
    sqlx::query("SELECT name FROM things")
        .execute(&pool)
        .await
        .expect("the second one was done");
}

#[tokio::test]
async fn an_old_postgresql_is_refused() {
    let (config, credential) = database().await;
    let options = options(&config, &credential, "tests").unwrap();
    let error = connect(&config, options, 1000, &migrations(&[]).await)
        .await
        .unwrap_err();
    let text = error.to_string();
    assert!(
        text.starts_with("PostgreSQL 1000 or later is needed, and this is "),
        "{text}"
    );
}

// Whether an error came at once, and not after the minute it could wait.
async fn refused_at_once(mut config: DatabaseConfig, password: &str) -> String {
    config.wait_seconds = 60;
    let options = options(&config, &credential("nobody", password), "tests").unwrap();
    let start = Instant::now();
    let error = connect(&config, options, 0, &migrations(&[]).await)
        .await
        .unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(30), "{error}");
    let text = error.to_string();
    assert!(!text.contains(password), "{text}");
    text
}

#[tokio::test]
async fn what_waiting_does_not_fix_is_told_at_once() {
    let (config, _) = database().await;
    let text = refused_at_once(config, "wr0ng-password").await;
    assert!(text.contains("nobody"), "{text}");

    // A server that says it has no TLS, when the configuration wants it.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = section("127.0.0.1", listener.local_addr().unwrap().port());
    config.tls = DatabaseTls::VerifyFull;
    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        client.read_exact(&mut [0; 8]).await.unwrap();
        client.write_all(b"N").await.unwrap();
    });
    let text = refused_at_once(config, "s3cret").await;
    assert!(text.contains("does not support TLS"), "{text}");
}

// What PostgreSQL says to whoever comes while it starts: an error (E) with its
// severity (S), its code (C) and its text (M).
fn starting() -> Vec<u8> {
    let fields = b"SFATAL\0VFATAL\0C57P03\0Mthe database system is starting up\0\0";
    let mut message = vec![b'E'];
    message.extend((fields.len() as u32 + 4).to_be_bytes());
    message.extend(fields);
    message
}

#[tokio::test]
async fn a_database_that_is_starting_is_waited_for() {
    let (mut config, credential) = database().await;
    let real = (config.host.clone(), config.port);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    config.host = "127.0.0.1".to_string();
    config.port = listener.local_addr().unwrap().port();
    config.wait_seconds = 60;
    // The first one who asks is told to wait, and the next ones get through.
    tokio::spawn(async move {
        let (mut early, _) = listener.accept().await.unwrap();
        let _ = early.read(&mut [0; 1024]).await.unwrap();
        early.write_all(&starting()).await.unwrap();
        loop {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut server = TcpStream::connect(&real).await.unwrap();
            tokio::spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    });
    let options = options(&config, &credential, "tests").unwrap();
    let pool = connect(&config, options, 0, &migrations(&[]).await)
        .await
        .unwrap();
    sqlx::query("SELECT 1").execute(&pool).await.unwrap();
}

// With virtual time (start_paused), which jumps ahead whenever nothing else is
// left to do.
#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_is_given_up() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = section("127.0.0.1", listener.local_addr().unwrap().port());
    config.wait_seconds = 20;
    let options = options(&config, &credential("svc", "s3cret"), "tests").unwrap();
    let none = migrations(&[]).await;
    let start = tokio::time::Instant::now();
    let error = connect(&config, options, 0, &none).await.unwrap_err();
    assert_eq!(error.to_string(), "the database does not answer");
    let took = start.elapsed().as_secs();
    assert!((20..30).contains(&took), "{took}");
}
