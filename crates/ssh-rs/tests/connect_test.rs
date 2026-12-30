// Sessions and single commands against a real server on 127.0.0.1.

mod host;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use host::{Host, OTHER_PUBLIC, RSA_KEY, endpoint, endpoint_with, key_login};
use ssh_rs::{
    ConnectError, End, Endpoint, HostKeys, KnownHosts, Login, NotSent, Secret, Session, read_key,
    stream_command,
};

// An address where nothing listens: a port that was just given back.
async fn nobody() -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap()
}

fn refused(result: Result<Session, ConnectError>) -> ConnectError {
    result.err().expect("no session")
}

#[tokio::test]
async fn a_command_runs_and_says_how_it_ended() {
    let at = Host::default().start().await;
    let session = Session::connect(&endpoint(at), None).await.unwrap();
    assert!(!session.is_closed());
    let running = session
        .start("cat; echo oops >&2; exit 7", Some(b"hello".to_vec()))
        .await
        .unwrap();
    let done = running.finish(usize::MAX).await;
    assert_eq!(done.stdout, b"hello");
    assert_eq!(done.stderr, b"oops\n");
    assert_eq!(done.end, End::Code(7));
}

#[tokio::test]
async fn a_large_input_is_read_while_the_command_answers() {
    let at = Host::default().start().await;
    let session = Session::connect(&endpoint(at), None).await.unwrap();
    let input = vec![b'x'; 5 * 1024 * 1024];
    let running = session.start("cat", Some(input.clone())).await.unwrap();
    assert_eq!(running.finish(usize::MAX).await.stdout.len(), input.len());
}

#[tokio::test]
async fn a_streamed_script_runs_from_its_own_file() {
    let at = Host::default().start().await;
    let session = Session::connect(&endpoint(at), None).await.unwrap();
    let script = b"#!/bin/sh\necho \"$1\"; case \"$0\" in */my-service.*) echo named;; esac\n";
    let line = stream_command("my-service", script, &["it's".to_string()]).unwrap();
    let running = session.start(&line, Some(script.to_vec())).await.unwrap();
    let done = running.finish(1024).await;
    assert_eq!(String::from_utf8_lossy(&done.stdout), "it's\nnamed\n");
    // Only a part of it arrives: nothing of it runs.
    let running = session
        .start(&line, Some(script[..20].to_vec()))
        .await
        .unwrap();
    let done = running.finish(1024).await;
    assert_eq!(done.end, End::Code(75));
    assert!(done.stdout.is_empty());
}

#[tokio::test]
async fn every_other_end_has_its_name() {
    let at = Host::default().start().await;
    for (command, end) in [
        ("play refused", End::Refused),
        ("play no status", End::NoStatus),
        ("play signal", End::Signal("KILL".to_string())),
        ("play lost", End::Lost),
        ("play status lost", End::Lost),
        ("play not closed", End::Code(3)),
    ] {
        let session = Session::connect(&endpoint(at), None).await.unwrap();
        let mut running = session.start(command, None).await.unwrap();
        assert_eq!(
            running.next().await,
            Some(ssh_rs::Piece::End(end)),
            "{command}"
        );
        assert_eq!(running.next().await, None);
    }
}

#[tokio::test]
async fn nothing_is_sent_on_a_closed_connection() {
    let at = Host::default().start().await;
    let session = Session::connect(&endpoint(at), None).await.unwrap();
    session
        .start("play lost", None)
        .await
        .unwrap()
        .finish(0)
        .await;
    while !session.is_closed() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let NotSent(why) = session.start("id", None).await.err().unwrap();
    assert!(why.contains("could not be sent"), "{why}");
    assert_eq!(NotSent(why.clone()).to_string(), why);
}

#[tokio::test]
async fn a_wrong_or_unknown_key_is_refused_before_signing_in() {
    let host = Host::default();
    let sign_ins = Arc::clone(&host.sign_ins);
    let at = host.start().await;
    let changed = refused(Session::connect(&endpoint_with(at, OTHER_PUBLIC), None).await);
    assert!(matches!(&changed, ConnectError::HostKey(why) if why.contains("CHANGED")));
    let mut unknown = endpoint(at);
    unknown.host_keys = HostKeys::Known(Arc::new(KnownHosts::parse("")));
    let unknown = refused(Session::connect(&unknown, None).await);
    assert!(matches!(&unknown, ConnectError::HostKey(why) if why.contains("no recorded key")));
    assert_eq!(sign_ins.load(Ordering::SeqCst), 0);
    // Only who asks for it gets this.
    let any = Endpoint {
        host_keys: HostKeys::AcceptAny,
        ..endpoint(at)
    };
    assert!(Session::connect(&any, None).await.is_ok());
}

#[tokio::test]
async fn keys_and_passwords_sign_in_or_are_rejected() {
    let at = Host::default().start().await;
    let with = |login: Login| Endpoint {
        login,
        ..endpoint(at)
    };
    let password = |text: &str| Login {
        user: "tester".to_string(),
        secret: Secret::Password(text.to_string()),
    };
    assert!(
        Session::connect(&with(key_login(RSA_KEY)), None)
            .await
            .is_ok()
    );
    assert!(
        Session::connect(&with(password("hunter22")), None)
            .await
            .is_ok()
    );
    let wrong = refused(Session::connect(&with(password("wrong")), None).await);
    assert!(matches!(&wrong, ConnectError::Login(why) if why.contains("Password")));

    let closed = Host {
        closed: true,
        ..Host::default()
    };
    let at = closed.start().await;
    let rejected = refused(Session::connect(&endpoint(at), None).await);
    assert_eq!(
        rejected.to_string(),
        "Public key authentication rejected by 127.0.0.1"
    );
    assert!(read_key("not a key", None).is_err());
}

#[tokio::test]
async fn a_host_is_reached_through_a_jump_host() {
    let inside = Host::default().start().await;
    let door = Host::default().start().await;
    let session = Session::connect(&endpoint(inside), Some(&endpoint(door)))
        .await
        .unwrap();
    let running = session.start("echo inside", None).await.unwrap();
    assert_eq!(running.finish(100).await.stdout, b"inside\n");

    // The jump host is checked like any other, and named when it fails.
    for (jump, expected) in [
        (endpoint_with(door, OTHER_PUBLIC), "Jump host: Host key"),
        (endpoint(nobody().await), "Jump host: Connection"),
        (
            Endpoint {
                login: Login {
                    user: "x".to_string(),
                    secret: Secret::Password("wrong".to_string()),
                },
                ..endpoint(door)
            },
            "Jump host: Password",
        ),
    ] {
        let why = refused(Session::connect(&endpoint(inside), Some(&jump)).await).to_string();
        assert!(why.starts_with(expected), "{why}");
    }
    let gone = endpoint(nobody().await);
    let why = refused(Session::connect(&gone, Some(&endpoint(door))).await);
    assert!(matches!(&why, ConnectError::Unreachable(why) if why.contains("through 127.0.0.1")));
}

#[tokio::test]
async fn the_next_address_is_tried_only_when_nothing_answers() {
    let at = Host::default().start().await;
    let limit = Duration::from_secs(5);
    let addresses = ["127.0.0.2".to_string(), "127.0.0.1".to_string()];
    // Nothing listens on 127.0.0.2, so the second address is the one.
    let session = Session::connect_first(&endpoint(at), &addresses, None, limit).await;
    assert!(session.is_ok());

    // A refused key is an answer: the second address is never tried.
    let twice = ["127.0.0.1".to_string(), "127.0.0.1".to_string()];
    let bad = endpoint_with(at, OTHER_PUBLIC);
    let why = refused(Session::connect_first(&bad, &twice, None, limit).await);
    assert!(matches!(why, ConnectError::HostKey(_)));

    let none = refused(Session::connect_first(&endpoint(at), &[], None, limit).await);
    assert_eq!(none.to_string(), "the host has no address");

    // Something that accepts the connection and never says a word.
    let mute = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent = endpoint(mute.local_addr().unwrap());
    let why =
        refused(Session::connect_first(&silent, &twice, None, Duration::from_millis(50)).await);
    assert!(why.to_string().contains("timed out"), "{why}");
}

#[tokio::test]
async fn something_that_is_no_ssh_server_is_unreachable() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
    });
    let why = refused(Session::connect(&endpoint(at), None).await);
    assert!(matches!(why, ConnectError::Unreachable(_)), "{why}");
}
