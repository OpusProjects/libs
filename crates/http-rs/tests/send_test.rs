use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode, Uri};
use serde_json::{Value, json};

use http_rs::engine::parse_body;
use http_rs::{Call, Credentials, Engine, HttpSpec, Payload, ReqwestSender, Retry, Scope, Wait};
use secrets_rs::mock::MockSecrets;

// A request from its YAML to a real server on 127.0.0.1: the credential read
// through secrets-rs, the request built by the engine, sent by reqwest, tried
// again, and what it started followed to its end. The unit tests check each
// part against doubles; this checks that the parts fit.

// What the server was asked, in order: method, path with its query, headers
// and body.
type Seen = Arc<Mutex<Vec<(String, HeaderMap, Bytes)>>>;

// A server that is busy the first time, then starts a job; the job is running
// the first time it is asked about, then done.
async fn server() -> (String, Seen) {
    let seen: Seen = Arc::default();
    let recorder = Arc::clone(&seen);
    let answer = move |method: axum::http::Method, uri: Uri, headers: HeaderMap, body: Bytes| {
        let recorder = Arc::clone(&recorder);
        async move {
            let asked = format!("{method} {uri}");
            let mut seen = recorder.lock().unwrap();
            let before = seen.iter().filter(|(a, _, _)| *a == asked).count();
            seen.push((asked, headers, body));
            match (uri.path(), before) {
                ("/launch", 0) => (StatusCode::SERVICE_UNAVAILABLE, "busy".to_string()),
                ("/launch", _) => (StatusCode::CREATED, json!({"job": "/jobs/7"}).to_string()),
                (_, 0) => (StatusCode::OK, json!({"status": "running"}).to_string()),
                _ => (StatusCode::OK, json!({"status": "done"}).to_string()),
            }
        }
    };
    let app = axum::Router::new().fallback(answer);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}"), seen)
}

#[tokio::test]
async fn a_request_goes_from_its_yaml_to_the_server_and_waits_for_the_job() {
    let (base, seen) = server().await;
    let spec: HttpSpec = serde_saphyr::from_str(&format!(
        "url: {base}/launch\nquery: {{host: $event.host}}\nsignature: {{credential: cred-sign}}\nproxy: none\n"
    ))
    .unwrap();
    let wait: Wait = serde_saphyr::from_str(&format!(
        "url: {base}$response.job\nuntil: $poll.status == done\ninterval_seconds: 0\n"
    ))
    .unwrap();
    let secrets = MockSecrets::new()
        .with("cred-api", [("token", "t0k")])
        .with("cred-sign", [("secret", "key")]);
    let item = "cred-api".to_string();
    let credentials = Credentials::resolve(&secrets, Some(&item), &spec)
        .await
        .unwrap();
    let call = Call {
        item: "launch",
        spec: &spec,
        credentials: &credentials,
        timeout: Duration::from_secs(5),
        retry: Retry {
            initial_delay_seconds: 0,
            ..Retry::default()
        },
    };
    let scope = Scope::new().with("event", json!({"host": "web01"}));
    let payload = Payload {
        method: "POST".into(),
        body: Some((b"{}".to_vec(), "application/json".into())),
        headers: Vec::new(),
    };
    let http = ReqwestSender::default();
    let engine = Engine::new("example/1.2");

    let outcome = engine.send(&http, &call, &scope, &payload).await;
    assert!(outcome.ok, "{:?}", outcome.error);
    assert_eq!((outcome.attempts, outcome.status), (2, Some(201)));
    let response = outcome.response.unwrap();
    assert_eq!(parse_body(&response), json!({"job": "/jobs/7"}));
    engine
        .wait(&http, &call, &scope, &wait, &response)
        .await
        .unwrap();

    let seen = seen.lock().unwrap();
    let asked: Vec<&str> = seen.iter().map(|(a, _, _)| a.as_str()).collect();
    assert_eq!(
        asked,
        [
            "POST /launch?host=web01",
            "POST /launch?host=web01",
            "GET /jobs/7",
            "GET /jobs/7",
        ]
    );
    let (_, headers, body) = &seen[1];
    assert_eq!(headers["user-agent"], "example/1.2");
    assert_eq!(headers["authorization"], "Bearer t0k");
    assert_eq!(headers["content-type"], "application/json");
    // HMAC-SHA256 of `{}` with the key `key`.
    assert!(
        headers["x-hub-signature-256"]
            .to_str()
            .unwrap()
            .starts_with("sha256=")
    );
    assert_eq!(serde_json::from_slice::<Value>(body).unwrap(), json!({}));
    // A poll authenticates as the request did, and signs nothing.
    let (_, headers, _) = &seen[3];
    assert_eq!(headers["authorization"], "Bearer t0k");
    assert!(!headers.contains_key("x-hub-signature-256"));
}

// A credential that cannot be read is named, and nothing is sent.
#[tokio::test]
async fn a_credential_that_does_not_resolve_is_named() {
    let secrets = MockSecrets::new().with("cred-api", [("token", "t0k")]);
    let known = "cred-api".to_string();
    let unknown = "cred-nope".to_string();
    let spec: HttpSpec = serde_saphyr::from_str(
        "url: https://x\ntls: {client_credential: cred-mtls}\nsignature: {credential: cred-api}\n",
    )
    .unwrap();
    let cases = [
        (Some(&unknown), "cred-nope"),
        (Some(&known), "cred-mtls"),
        (None, "cred-mtls"),
    ];
    for (item, missing) in cases {
        let e = Credentials::resolve(&secrets, item, &spec)
            .await
            .unwrap_err();
        assert!(e.starts_with(&format!("credential '{missing}': ")), "{e}");
    }
}

// The address is often the secret itself, so an error never repeats it.
#[tokio::test]
async fn an_error_never_shows_the_address() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed = listener.local_addr().unwrap();
    drop(listener);
    let secrets = MockSecrets::new()
        .with(
            "cred-chat",
            [("url", format!("http://{closed}/s3cret").leak() as &str)],
        )
        .with("cred-typo", [("url", "s3cret")]);
    let spec: HttpSpec =
        serde_saphyr::from_str("url: $credential.url\nauth: none\nproxy: none\n").unwrap();
    for (id, expected) in [("cred-chat", "could not connect"), ("cred-typo", "url: ")] {
        let id = id.to_string();
        let credentials = Credentials::resolve(&secrets, Some(&id), &spec)
            .await
            .unwrap();
        let call = Call {
            item: "chat",
            spec: &spec,
            credentials: &credentials,
            timeout: Duration::from_secs(5),
            retry: Retry {
                attempts: 1,
                ..Retry::default()
            },
        };
        let scope = Scope::new().with("credential", credentials.as_value());
        let payload = Payload {
            method: "POST".into(),
            body: None,
            headers: Vec::new(),
        };
        let outcome = Engine::new("example/1.2")
            .send(&ReqwestSender::new(), &call, &scope, &payload)
            .await;
        let error = outcome.error.unwrap();
        assert!(error.starts_with(expected), "{error}");
        assert!(!error.contains("s3cret"), "{error}");
    }
}
