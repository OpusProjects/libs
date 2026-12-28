// The log line of a request, read back from a log subscriber. Its own test
// binary, because a line that another test writes first with no subscriber stays
// off for the whole process.
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use auth_rs::http::{ApiKeyRegistry, AuthContext, Permission, ResolvedApiKey, SessionStore};
use axum::body::Body;
use axum::http::Request;
use axum::middleware::{self, Next};
use axum::routing::get;
use axum::{Extension, Router};
use tower::ServiceExt;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use web_rs::router::{App, LiveSettings};
use web_rs::{Site, Spec};

#[derive(Clone)]
struct Admin;

impl Permission for Admin {
    fn admin() -> Self {
        Admin
    }
}

struct Settings;

impl LiveSettings for Settings {
    fn max_body_bytes(&self) -> usize {
        1024
    }
    fn cors_allowed_origins(&self) -> Vec<String> {
        vec!["bad\norigin".to_string()]
    }
}

// What the log writes, kept to be read back.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_request_is_one_line_that_says_which_one_and_whose() {
    static SPEC: OnceLock<Spec> = OnceLock::new();
    let lines = Lines::default();
    let writer = lines.clone();
    // The id and the key are there for a filter that asks for tower_http alone,
    // and says nothing of this crate but its warnings.
    let filter: Targets = "tower_http=debug,web_rs=warn".parse().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish()
        .with(filter);
    let _guard = tracing::subscriber::set_default(subscriber);

    let app = App {
        site: Site {
            product: "A Service",
            spec: SPEC.get_or_init(|| Spec::new(Default::default())),
            session_cookie: "svc_session",
            login_cookie: "svc_login",
            theme_cookie: "svc_theme",
            raw_routes: &[],
        },
        api_keys: Arc::new(ApiKeyRegistry::new(vec![ResolvedApiKey {
            id: "ci".to_string(),
            name: "ci".to_string(),
            secret: "k3y".to_string(),
            permissions: Admin,
        }])),
        sessions: Arc::new(SessionStore::new()),
        browser: None,
        api: Router::new().route(
            "/api/v1/items",
            get(|_: Extension<AuthContext<Admin>>| async { "items" }),
        ),
        public: Router::new(),
        metrics: get(|| async { "metrics" }),
        login: get(|| async { "form" }),
    }
    .into_router(
        Arc::new(Settings),
        middleware::from_fn(|request, next: Next| next.run(request)),
    );
    let request = Request::get("/api/v1/items?x=1")
        .header("x-api-key", "k3y")
        .header("x-request-id", "trace-7")
        .body(Body::empty())
        .unwrap();
    app.oneshot(request).await.unwrap();

    let log = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    let line = log.lines().find(|l| l.contains("status=200"));
    let line = line.unwrap_or_else(|| panic!("no line in: {log}"));
    for part in [
        "INFO request{method=GET uri=/api/v1/items?x=1 version=HTTP/1.1 request_id=trace-7",
        "key_name=",
        "finished processing request",
    ] {
        assert!(line.contains(part), "{part} is not in: {line}");
    }
    // A typo in an origin is said, not dropped in silence.
    assert!(log.contains("ignoring invalid CORS origin"), "{log}");
}
