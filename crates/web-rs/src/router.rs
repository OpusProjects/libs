use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use auth_rs::http::{ApiKeyRegistry, ApiKeys, Permission, SessionStore, Sessions};
use axum::extract::rejection::FormRejection;
use axum::extract::{DefaultBodyLimit, Form, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{MethodRouter, Route, any, get, post};
use axum::{Extension, Router};
use tower::{Layer, Service, ServiceExt};
use tower_http::compression::CompressionLayer;
use tower_http::cors::{Any, CorsLayer};
use tower_http::request_id::{
    MakeRequestId, PropagateRequestIdLayer, RequestId, SetRequestIdLayer,
};
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use utoipa_swagger_ui::{Config, SwaggerUi};

use crate::error::ApiError;
use crate::login::{self, LoginQuery, SessionTtl};
use crate::site::Site;
use crate::ui_assets::{self, UiAssets};

// Everything around the routes of a service: sign-in, the web UI, the API
// documentation, and the layers every request goes through. The routes and the
// document that describes them are the service's own, and come in as routers.
//
// The order of the layers is the point of this module. It is written once, in
// App::into_router and guard, and it decides what a client sees: which failure
// is a page, what the histogram measures, which log line has the request id.

// The two settings that a reload can change without a new router. They are
// asked for on every request, so the next request sees the new value.
pub trait LiveSettings: Send + Sync + 'static {
    // server.max_body_bytes
    fn max_body_bytes(&self) -> usize;
    // server.cors_allowed_origins
    fn cors_allowed_origins(&self) -> Vec<String>;
}

// What the browsable API is given. Without it there is no sign-in form, no
// cookie credential, no page in place of JSON and no method override: a service
// that wants nothing to do with browsers has none of it.
pub struct BrowserUi {
    // The directory of the built web UI, when this service serves one
    pub assets_dir: Option<PathBuf>,
    // How long a browser session lasts
    pub session_ttl: Duration,
}

// The parts of a service that this module puts together. `S` is the state of
// its handlers, and `P` what a caller may do.
pub struct App<S, P> {
    pub site: Site,
    pub api_keys: Arc<ApiKeyRegistry<P>>,
    pub sessions: Arc<SessionStore<P>>,
    // None turns off everything the browsable API adds
    pub browser: Option<BrowserUi>,
    // The routes that ask for an API key or a session
    pub api: Router<Arc<S>>,
    // The routes that ask for neither, such as the health probes
    pub public: Router<Arc<S>>,
    // GET /metrics. Always public here: whether it asks for a key is decided
    // by the handler on every scrape, so that a reload can change it.
    pub metrics: MethodRouter<Arc<S>>,
    // GET and POST /api/v1/login, which know the directory of the service.
    // Only mounted with `browser`.
    pub login: MethodRouter<Arc<S>>,
}

impl<S: LiveSettings, P: Permission> App<S, P> {
    // The complete router. `measure` is the layer that counts and times each
    // request, under the metric names of the service.
    pub fn into_router<L>(self, state: Arc<S>, measure: L) -> Router
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        let site = self.site;
        let keys = Extension(ApiKeys::new(Arc::clone(&self.api_keys)));
        let sessions = Extension(Sessions::new(Arc::clone(&self.sessions)));

        let api = guard(
            self.api,
            site,
            keys.clone(),
            self.browser.as_ref().map(|_| sessions.clone()),
        );

        // The built UI, when there is one. Only with the browsable API on: it
        // signs in through the login page.
        let assets = self
            .browser
            .as_ref()
            .and_then(|browser| browser.assets_dir.as_ref())
            .map(|dir| {
                UiAssets::new(dir, site.session_cookie)
                    .with_gate(Arc::clone(&self.api_keys), Arc::clone(&self.sessions))
            });

        // It carries the keys itself, since the key middleware only wraps the
        // group above. The sessions too: a signed-in browser is let in by its
        // session, as it is everywhere else.
        let metrics = Router::new()
            .route("/metrics", self.metrics)
            .layer(keys.clone())
            .layer(sessions.clone());
        let metrics = match &assets {
            Some(assets) => metrics.layer(middleware::from_fn_with_state(
                assets.clone(),
                ui_assets::page_for_browsers::<P>,
            )),
            None => metrics,
        };

        // Sign-in is public by necessity: a page that asks for a credential
        // cannot require one. Sign-out is POST only: a state change does not
        // belong on a GET, where a prefetch, an <img> or a link in someone
        // else's page can reach it.
        let login = match &self.browser {
            Some(browser) => Router::new()
                .route("/api/v1/login", self.login)
                .route("/api/v1/logout", logout::<P, _>(site))
                .layer(keys)
                .layer(sessions)
                .layer(Extension(SessionTtl(browser.session_ttl))),
            None => Router::new(),
        };

        let router = Router::new()
            .merge(self.public)
            .merge(metrics)
            .merge(login)
            .merge(api)
            .merge(documentation(site))
            .with_state(Arc::clone(&state));
        // "/" is the UI when there is one, and the documentation otherwise. So
        // is every path that no route matched: the UI's files and pages, where
        // ui_assets keeps an unknown API path a JSON 404.
        let router = match assets {
            Some(assets) => router.fallback(any(ui_assets::serve::<P>).with_state(assets)),
            None => router.route("/", get(|| async { Redirect::permanent("/swagger-ui/") })),
        };

        // Each layer added wraps the ones before it, so the last one is the
        // first to see a request.
        let router = router
            .layer(middleware::from_fn_with_state(
                Arc::clone(&state),
                body_limit::<S>,
            ))
            .layer(middleware::from_fn_with_state(state, cors::<S>))
            // Inside the compression layer, so the histogram measures what the
            // service did and not the gzip of the response body.
            .layer(measure)
            // Only for a client that sends Accept-Encoding: gzip. The others
            // are served the same bytes as ever.
            .layer(CompressionLayer::new())
            // The response echoes the request id. Inside the trace layer: it
            // copies the id that the outermost layer has already assigned.
            .layer(PropagateRequestIdLayer::x_request_id())
            // One span and one response line per request (method, path, status,
            // latency) at INFO, so there are access logs and not only business
            // logs. RUST_LOG tunes them (tower_http=debug for more).
            .layer(
                TraceLayer::new_for_http()
                    .make_span_with(request_span)
                    .on_response(DefaultOnResponse::new().level(tracing::Level::INFO)),
            )
            // Outermost: the id is there before anything can log it. One sent
            // by the client is kept (the layer only fills the header when it is
            // absent), so a caller can follow our lines in its own trace.
            .layer(SetRequestIdLayer::x_request_id(CounterRequestId::default()));

        // The form of a page that deletes becomes a DELETE. Around the router
        // and not a layer of it: those run once the route is picked, by the
        // method the request came with.
        if self.browser.is_none() {
            return router;
        }
        Router::new().fallback_service(tower::service_fn(move |request: Request| {
            let router = router.clone();
            async move {
                let request = auth_rs::http::form_method(site.session_cookie, request).await;
                router.oneshot(request).await
            }
        }))
    }
}

// The routes that ask for a key. With browser sessions, a browser may use its
// session in place of a key, and is answered with pages.
fn guard<S: Send + Sync + 'static, P: Permission>(
    api: Router<Arc<S>>,
    site: Site,
    keys: Extension<ApiKeys<P>>,
    sessions: Option<Extension<Sessions<P>>>,
) -> Router<Arc<S>> {
    // "Stay signed in". Behind the key middleware, unlike sign-in: only a live
    // session can be extended, and only with its CSRF token.
    let api = match &sessions {
        Some(_) => api.route("/api/v1/session/extend", extend::<P, _>(site)),
        None => api,
    };

    let api = api
        .layer(middleware::from_fn(
            move |request: Request, next: Next| async move {
                auth_rs::http::require_api_key::<P>(site.session_cookie, request, next)
                    .await
                    .map_err(ApiError::from)
            },
        ))
        .layer(keys);

    let Some(sessions) = sessions else {
        return api;
    };
    api.layer(sessions)
        // Outside the key middleware: it lifts a browser form's CSRF token out
        // of the body before the key middleware needs it.
        .layer(middleware::from_fn(auth_rs::http::form_action))
        // Outside the key middleware too, so a browser that has not signed in
        // gets a page saying so and not a JSON body it shows as raw text.
        .layer(middleware::from_fn_with_state(
            site,
            crate::pages::negotiate,
        ))
}

// POST /api/v1/logout
fn logout<P: Permission, S: Clone + Send + Sync + 'static>(site: Site) -> MethodRouter<S> {
    post(
        move |Extension(sessions): Extension<Sessions<P>>,
              headers: HeaderMap,
              form: Result<Form<LoginQuery>, FormRejection>| async move {
            let next = form.ok().and_then(|Form(form)| form.next);
            login::logout(&site, &sessions.0, &headers, next)
        },
    )
}

// POST /api/v1/session/extend: the session's time starts again, for the page
// that warns before it ends.
fn extend<P: Permission, S: Clone + Send + Sync + 'static>(site: Site) -> MethodRouter<S> {
    post(
        move |Extension(sessions): Extension<Sessions<P>>, headers: HeaderMap| async move {
            login::extend(&site, &sessions.0, &headers)
        },
    )
}

// Swagger UI at /swagger-ui, over the same document the pages read.
//
// Swagger UI colours every response with highlight.js, which turns the body
// into one DOM node per token. A list of 10MB becomes millions of nodes and the
// tab stops responding: the service answered in milliseconds and the browser
// never finishes painting it. With highlighting off the body is a single <pre>:
// no colours, but it renders. It is fixed here because it is a property of the
// UI and not of the response, and not every route can be asked for less.
fn documentation(site: Site) -> SwaggerUi {
    SwaggerUi::new("/swagger-ui")
        .url("/api-docs/openapi.json", site.spec.document().clone())
        // Its urls are left empty on purpose: the axum adapter fills them in
        // from url() above, so the address is written in one place.
        .config(Config::default().with_syntax_highlight(false))
}

// The span every line of a request is written in. It has the request id and,
// filled in by the key middleware once it knows, the name of the key: a line
// says who did what, and an error report that quotes an id finds its line.
// Its target is the one of the line that TraceLayer writes for the response, so
// a filter such as `RUST_LOG=my_service=debug,tower_http=debug` keeps both. A
// target of this crate would drop the id and the key from every line.
fn request_span(request: &Request) -> tracing::Span {
    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("-");
    tracing::info_span!(
        target: "tower_http::trace",
        "request",
        method = %request.method(),
        uri = %request.uri(),
        version = ?request.version(),
        request_id = %request_id,
        key_name = tracing::field::Empty,
    )
}

// Request ids from a counter of the process, not a UUID: the id only needs to
// be unique within one process's log, a counter does that with no new
// dependency, and ordered ids sort by arrival. A restart uses the ids again.
// Logs carry timestamps, so that does not confuse a search within an incident.
#[derive(Clone, Default)]
struct CounterRequestId {
    counter: Arc<AtomicU64>,
}

impl MakeRequestId for CounterRequestId {
    fn make_request_id<B>(&mut self, _: &axum::http::Request<B>) -> Option<RequestId> {
        let id = self.counter.fetch_add(1, Ordering::Relaxed);
        HeaderValue::from_str(&format!("req-{id}"))
            .ok()
            .map(RequestId::new)
    }
}

// The rest of the stack as a service, for a layer that is built per request.
//
// `next.run` consumes `next`, but service_fn wants an FnMut. Option::take joins
// the two, and oneshot makes a single call, so the expect is never reached.
fn rest_of_the_stack(
    next: Next,
) -> impl Service<Request, Response = Response, Error = Infallible, Future: Send> {
    let mut next = Some(next);
    tower::service_fn(move |request: Request| {
        let next = next.take().expect("oneshot calls the service exactly once");
        async move { Ok(next.run(request).await) }
    })
}

// The limit of a request body, read from the settings on every request, which
// is what makes it reloadable: a DefaultBodyLimit layer of its own would keep
// the value of the start. It is axum's own limit wrapped around the rest of the
// stack, so the extractors see the mechanism they always do.
//
// The 413 gets the {"error": ...} body, naming the setting and the limit that
// refused it. That is safe for any response because no handler answers 413.
async fn body_limit<S: LiveSettings>(
    State(settings): State<Arc<S>>,
    request: Request,
    next: Next,
) -> Response {
    let limit = settings.max_body_bytes();
    let Ok(response) = DefaultBodyLimit::max(limit)
        .layer(rest_of_the_stack(next))
        .oneshot(request)
        .await;

    if response.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body exceeds server.max_body_bytes ({limit} bytes)"),
        )
        .into_response();
    }
    response
}

// CORS from the settings of the moment. It is tower-http's CorsLayer built per
// request, not the protocol written again, so preflights, the allow-* headers
// and vary are what that layer does. Building it costs parsing a handful of
// origins, which is nothing next to the request.
async fn cors<S: LiveSettings>(
    State(settings): State<Arc<S>>,
    request: Request,
    next: Next,
) -> Response {
    let Some(layer) = cors_layer(&settings.cors_allowed_origins()) else {
        return next.run(request).await;
    };
    let Ok(response) = layer.layer(rest_of_the_stack(next)).oneshot(request).await;
    response
}

// No origins means no CORS headers at all, which is right for a service that
// only other servers call.
fn cors_layer(origins: &[String]) -> Option<CorsLayer> {
    if origins.is_empty() {
        return None;
    }

    let layer = if origins.iter().any(|origin| origin == "*") {
        CorsLayer::new().allow_origin(Any)
    } else {
        // A bad origin is warned about, not dropped in silence, so that a typo
        // in the configuration does not close the door with no explanation.
        let list: Vec<HeaderValue> = origins
            .iter()
            .filter_map(|origin| match origin.parse() {
                Ok(value) => Some(value),
                Err(_) => {
                    tracing::warn!(origin = %origin, "ignoring invalid CORS origin");
                    None
                }
            })
            .collect();
        CorsLayer::new().allow_origin(list)
    };

    Some(layer.allow_methods(Any).allow_headers(Any))
}
