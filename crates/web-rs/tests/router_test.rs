// A small service put together by App: what a client sees around its routes, and
// in which order the layers act.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use auth_rs::http::{
    ApiKeyRegistry, AuthContext, BrowserIdentity, Permission, ResolvedApiKey, SessionStore,
};
use auth_rs::login::LoginError;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use tower::ServiceExt;
use utoipa::OpenApi;
use web_rs::login::{LoginForm, SignIn};
use web_rs::router::{App, BrowserUi, LiveSettings};
use web_rs::{Site, Spec};

#[derive(Clone)]
struct Admin;

impl Permission for Admin {
    fn admin() -> Self {
        Admin
    }
}

// The state of the service: settings that a test changes while it runs.
#[derive(Default)]
struct Service {
    limit: Mutex<usize>,
    origins: Mutex<Vec<String>>,
    // The content encoding each response had when it was measured
    measured: Mutex<Vec<Option<String>>>,
}

impl LiveSettings for Service {
    fn max_body_bytes(&self) -> usize {
        *self.limit.lock().unwrap()
    }
    fn cors_allowed_origins(&self) -> Vec<String> {
        self.origins.lock().unwrap().clone()
    }
}

struct NoDirectory;

impl SignIn<Admin> for NoDirectory {
    fn ldap_enabled(&self) -> bool {
        false
    }
    fn home(&self) -> String {
        "/api/v1".to_string()
    }
    async fn ldap_login(&self, _: &str, _: &str) -> Result<(String, Admin), LoginError> {
        Err(LoginError::Unavailable("no directory".to_string()))
    }
}

#[utoipa::path(get, path = "/api/v1/items", responses((status = 200, description = "Items")))]
async fn items() -> Json<Vec<String>> {
    Json(vec!["the same name again and again".to_string(); 50])
}

async fn remove(Path(id): Path<String>, Query(query): Query<HashMap<String, String>>) -> String {
    format!(
        "deleted {id} {}",
        query.get("group").map_or("", String::as_str)
    )
}

#[derive(OpenApi)]
#[openapi(info(title = "a service"), paths(items))]
struct ApiDoc;

fn site() -> Site {
    static SPEC: OnceLock<Spec> = OnceLock::new();
    Site {
        product: "A Service",
        spec: SPEC.get_or_init(|| Spec::new(ApiDoc::openapi())),
        session_cookie: "svc_session",
        login_cookie: "svc_login",
        theme_cookie: "svc_theme",
        raw_routes: &[],
    }
}

async fn measure(State(service): State<Arc<Service>>, request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    let encoding = response.headers().get(header::CONTENT_ENCODING);
    let encoding = encoding.map(|v| v.to_str().unwrap().to_string());
    service.measured.lock().unwrap().push(encoding);
    response
}

fn service() -> Arc<Service> {
    Arc::new(Service {
        limit: Mutex::new(1024),
        ..Service::default()
    })
}

fn app(service: &Arc<Service>, browser: Option<BrowserUi>) -> Router {
    let api_keys = Arc::new(ApiKeyRegistry::new(vec![ResolvedApiKey {
        id: "ci".to_string(),
        name: "ci".to_string(),
        secret: "k3y".to_string(),
        permissions: Admin,
    }]));
    let sessions = Arc::new(SessionStore::new());
    let (login_keys, login_sessions) = (Arc::clone(&api_keys), Arc::clone(&sessions));
    App {
        site: site(),
        api_keys,
        sessions,
        browser,
        api: Router::new()
            .route("/api/v1/items", get(items))
            .route("/api/v1/echo", post(|body: Bytes| async move { body }))
            .route(
                "/api/v1/items/{id}",
                get(|| async { "an item" }).delete(remove),
            )
            .route(
                "/api/v1/jobs/{id}",
                post(|| async { "started" }).delete(remove),
            )
            .route(
                "/api/v1/whoami",
                get(
                    |Extension(auth): Extension<AuthContext<Admin>>| async move {
                        auth.key_name.unwrap_or_default()
                    },
                ),
            ),
        public: Router::new().route("/healthz", get(|| async { "ok" })),
        metrics: get(|| async { "metrics" }),
        login: get(|headers: HeaderMap| async move {
            web_rs::login::login_form(&site(), &NoDirectory, None, &headers)
        })
        .post(
            move |headers: HeaderMap, axum::Form(form): axum::Form<LoginForm>| async move {
                let ttl = Duration::from_secs(60);
                web_rs::login::login_submit(
                    &site(),
                    &NoDirectory,
                    &login_keys,
                    &login_sessions,
                    ttl,
                    &headers,
                    form,
                )
                .await
            },
        ),
    }
    .into_router(
        Arc::clone(service),
        middleware::from_fn_with_state(Arc::clone(service), measure),
    )
}

fn browser(assets: Option<&tempfile::TempDir>) -> Option<BrowserUi> {
    Some(BrowserUi {
        assets_dir: assets.map(|dir| dir.path().to_path_buf()),
        session_ttl: Duration::from_secs(60),
    })
}

fn built_ui() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "the app").unwrap();
    dir
}

const KEY: (&str, &str) = ("x-api-key", "k3y");
const PAGE: (&str, &str) = ("accept", "text/html");
const FORM: (&str, &str) = ("content-type", "application/x-www-form-urlencoded");

async fn ask(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Response {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body.to_string())).unwrap();
    app.clone().oneshot(request).await.unwrap()
}

async fn text(response: Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn header_of(response: &Response, name: &str) -> String {
    let value = response.headers().get(name);
    value.map_or(String::new(), |v| v.to_str().unwrap().to_string())
}

// The value of the cookie a response sets.
fn cookie_of(response: &Response, name: &str) -> String {
    let mut set = response.headers().get_all(header::SET_COOKIE).iter();
    let cookie = set
        .find_map(|v| v.to_str().unwrap().strip_prefix(&format!("{name}=")))
        .unwrap();
    cookie.split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn only_the_routes_of_the_api_ask_for_a_key() {
    let app = app(&service(), None);
    for path in ["/healthz", "/metrics", "/api-docs/openapi.json"] {
        let response = ask(&app, "GET", path, &[], "").await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
    let refused = ask(&app, "GET", "/api/v1/items", &[], "").await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert!(text(refused).await.starts_with(r#"{"error":"#));
    let let_in = ask(&app, "GET", "/api/v1/whoami", &[KEY], "").await;
    assert_eq!(text(let_in).await, "ci");
}

#[tokio::test]
async fn without_the_browsable_api_there_is_nothing_for_browsers() {
    let app = app(&service(), None);
    for path in ["/api/v1/login", "/api/v1/logout", "/api/v1/session/extend"] {
        let response = ask(&app, "POST", path, &[KEY], "").await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let items = ask(&app, "GET", "/api/v1/items", &[KEY, PAGE], "").await;
    assert_eq!(header_of(&items, "content-type"), "application/json");
}

#[tokio::test]
async fn the_root_is_the_documentation_when_no_ui_is_served() {
    let app = app(&service(), browser(None));
    let root = ask(&app, "GET", "/", &[], "").await;
    assert_eq!(root.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(header_of(&root, "location"), "/swagger-ui/");
    let start = ask(&app, "GET", "/swagger-ui/swagger-initializer.js", &[], "").await;
    let start = text(start).await;
    assert!(start.contains("/api-docs/openapi.json"), "{start}");
    assert!(start.contains(r#""activated": false"#), "{start}");
    let document = ask(&app, "GET", "/api-docs/openapi.json", &[], "").await;
    assert!(text(document).await.contains("/api/v1/items"));
}

#[tokio::test]
async fn a_browser_without_a_session_gets_a_page_and_not_json() {
    let app = app(&service(), browser(None));
    let refused = ask(&app, "GET", "/api/v1/items", &[PAGE], "").await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert!(header_of(&refused, "content-type").starts_with("text/html"));
}

// The cookie and the CSRF token of a browser that signed in.
async fn signed_in(app: &Router) -> (String, String) {
    let form = ask(app, "GET", "/api/v1/login", &[], "").await;
    let challenge = cookie_of(&form, "svc_login");
    let cookie = format!("svc_login={challenge}");
    let body = format!("key=k3y&_csrf={challenge}");
    let headers = [FORM, ("cookie", cookie.as_str())];
    let signed_in = ask(app, "POST", "/api/v1/login", &headers, &body).await;
    let session = format!("svc_session={}", cookie_of(&signed_in, "svc_session"));
    let signed = [("cookie", session.as_str())];
    let who = ask(app, "GET", "/api/v1/whoami", &signed, "").await;
    let csrf = &who.extensions().get::<BrowserIdentity>().unwrap().csrf;
    let csrf = csrf.clone();
    (session, csrf)
}

// The page of an item has a button that deletes it. A browser sends it as a
// POST, and the route is chosen by the method that it stands for.
#[tokio::test]
async fn a_form_reaches_the_route_that_deletes() {
    let app = app(&service(), browser(None));
    let (session, csrf) = signed_in(&app).await;
    let headers = [FORM, ("cookie", session.as_str())];
    let delete = format!("_csrf={csrf}&_method=DELETE&group=a%20b");

    // Without a POST of its own, and with one that must not run instead
    for path in ["/api/v1/items/7", "/api/v1/jobs/7"] {
        let deleted = ask(&app, "POST", path, &headers, &delete).await;
        assert_eq!(deleted.status(), StatusCode::OK, "{path}");
        assert_eq!(text(deleted).await, "deleted 7 a b", "{path}");
    }
    let started = format!("_csrf={csrf}");
    let started = ask(&app, "POST", "/api/v1/jobs/7", &headers, &started).await;
    assert_eq!(text(started).await, "started");

    // It is let in by the same rules as any other request
    let forged = "_csrf=wrong&_method=DELETE";
    let refused = ask(&app, "POST", "/api/v1/items/7", &headers, forged).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    // Only for a browser that signed in: a client with a key has a real DELETE
    let client = ask(&app, "POST", "/api/v1/items/7", &[FORM, KEY], &delete).await;
    assert_eq!(client.status(), StatusCode::METHOD_NOT_ALLOWED);
    let too_long = "x".repeat(9000);
    let refused = ask(&app, "POST", "/api/v1/jobs/7", &headers, &too_long).await;
    assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn a_browser_signs_in_stays_signed_in_and_signs_out() {
    let app = app(&service(), browser(None));

    let form = ask(&app, "GET", "/api/v1/login", &[], "").await;
    let challenge = cookie_of(&form, "svc_login");
    let cookie = format!("svc_login={challenge}");
    let signed_in = ask(
        &app,
        "POST",
        "/api/v1/login",
        &[FORM, ("cookie", &cookie)],
        &format!("key=k3y&_csrf={challenge}"),
    )
    .await;
    assert_eq!(signed_in.status(), StatusCode::SEE_OTHER);
    let session = format!("svc_session={}", cookie_of(&signed_in, "svc_session"));
    let signed = ("cookie", session.as_str());

    // What a page knows of who is signed in, its CSRF token included.
    let who = ask(&app, "GET", "/api/v1/whoami", &[signed], "").await;
    let csrf = who.extensions().get::<BrowserIdentity>().unwrap();
    let csrf = csrf.csrf.clone();
    assert_eq!(text(who).await, "ci");

    // Behind the key middleware, which asks a session for its CSRF token. A
    // form sends it in the body, and form_action lifts it out.
    let refused = ask(&app, "POST", "/api/v1/session/extend", &[signed], "").await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let extended = ask(
        &app,
        "POST",
        "/api/v1/session/extend",
        &[signed, FORM],
        &format!("_csrf={csrf}"),
    )
    .await;
    assert_eq!(extended.status(), StatusCode::NO_CONTENT);

    let out = ask(&app, "POST", "/api/v1/logout", &[signed, FORM], "next=/").await;
    assert_eq!(header_of(&out, "location"), "/api/v1/login?next=/");
    let who = ask(&app, "GET", "/api/v1/whoami", &[signed], "").await;
    assert_eq!(who.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_ui_answers_what_no_route_does_except_api_paths() {
    let dir = built_ui();
    let app = app(&service(), browser(Some(&dir)));

    // Signed out, a page load goes to the sign-in form, /metrics included.
    for path in ["/", "/items/7", "/metrics"] {
        let page = ask(&app, "GET", path, &[PAGE], "").await;
        assert_eq!(page.status(), StatusCode::SEE_OTHER, "{path}");
    }
    let scrape = ask(&app, "GET", "/metrics", &[], "").await;
    assert_eq!(text(scrape).await, "metrics");
    let unknown = ask(&app, "GET", "/api/v1/nothing", &[], "").await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert!(text(unknown).await.starts_with(r#"{"error":"#));
}

#[tokio::test]
async fn the_body_limit_follows_the_settings() {
    let service = service();
    let app = app(&service, None);
    let echo = async || ask(&app, "POST", "/api/v1/echo", &[KEY], "12345678").await;

    assert_eq!(echo().await.status(), StatusCode::OK);
    *service.limit.lock().unwrap() = 4;
    let refused = echo().await;
    assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        text(refused).await,
        r#"{"error":"request body exceeds server.max_body_bytes (4 bytes)"}"#
    );
}

#[tokio::test]
async fn cors_follows_the_settings() {
    let service = service();
    let app = app(&service, None);
    let allowed = async |origins: &[&str]| {
        *service.origins.lock().unwrap() = origins.iter().map(|o| o.to_string()).collect();
        let from = ("origin", "https://a.example.com");
        let response = ask(&app, "GET", "/healthz", &[from], "").await;
        header_of(&response, "access-control-allow-origin")
    };
    assert_eq!(allowed(&[]).await, "");
    assert_eq!(allowed(&["https://b.example.com"]).await, "");
    // A bad origin is left out, and the others still count.
    let origins = ["bad\norigin", "https://a.example.com"];
    assert_eq!(allowed(&origins).await, "https://a.example.com");
    assert_eq!(allowed(&["*"]).await, "*");

    // A preflight is answered before the key middleware could refuse it.
    let preflight = [
        ("origin", "https://a.example.com"),
        ("access-control-request-method", "GET"),
    ];
    let response = ask(&app, "OPTIONS", "/api/v1/items", &preflight, "").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(header_of(&response, "access-control-allow-methods"), "*");
}

#[tokio::test]
async fn a_request_is_measured_before_its_response_is_compressed() {
    let service = service();
    let app = app(&service, None);
    let gzip = ("accept-encoding", "gzip");
    let response = ask(&app, "GET", "/api/v1/items", &[KEY, gzip], "").await;
    assert_eq!(header_of(&response, "content-encoding"), "gzip");
    let plain = ask(&app, "GET", "/api/v1/items", &[KEY], "").await;
    assert_eq!(header_of(&plain, "content-encoding"), "");
    assert_eq!(*service.measured.lock().unwrap(), [None, None]);
}

// The response carries the id. Its log line is in request_log_test.rs.
#[tokio::test]
async fn every_response_has_the_id_of_its_request() {
    let app = app(&service(), None);
    for id in ["req-0", "req-1"] {
        let response = ask(&app, "GET", "/healthz", &[], "").await;
        assert_eq!(header_of(&response, "x-request-id"), id);
    }
    // The id of the client is kept.
    let id = ("x-request-id", "trace-7");
    let response = ask(&app, "GET", "/healthz", &[id], "").await;
    assert_eq!(header_of(&response, "x-request-id"), "trace-7");
}
