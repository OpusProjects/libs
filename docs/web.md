# Web

How a service uses the `web-rs` crate: the error type its handlers return, the audit events, serving
its web UI, the layers around its routes, the list of its credentials, and the route help its
browsable pages read from the OpenAPI document.

- [Depending on the crate](#depending-on-the-crate)
- [Errors](#errors)
- [Audit events](#audit-events)
- [Serving the web UI](#serving-the-web-ui)
- [The router](#the-router)
- [The list of credentials](#the-list-of-credentials)
- [Route help from the OpenAPI document](#route-help-from-the-openapi-document)
- [The service's Site](#the-services-site)
- [Browsable pages](#browsable-pages)
- [The sign-in form](#the-sign-in-form)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, with the same tag for every crate.

```toml
web-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.7.0" }
auth-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.7.0" }
```

Both lines name the same tag: the types the UI gate and the audit events take are `auth-rs` types,
and two releases of a crate are two sets of types.

---

## Errors

A handler returns `Result<T, ApiError>`, and every failure reaches the client as a status and `{"error": "..."}`.

| Constructor | Status |
|---|---|
| `ApiError::new(status, message)` | Any |
| `not_found(message)` | 404 |
| `forbidden(message)`, `admin_only()` | 403 |
| `bad_request(message)` | 400 |
| `internal(message)` | 500 |
| `missing_api_key()`, `invalid_api_key()` | 401 |
| `csrf_required()` | 403 |

A refusal from `auth-rs`'s middleware converts with `ApiError::from(rejection)`, so the wrapper a
service mounts it with is one `map_err`. `ErrorBody` is the body's schema: name it in each
`#[utoipa::path]` (`body = ErrorBody`) and the OpenAPI document shows the shape every error has.

Refusals a service's own routes share (an id that is not configured, a resource a key may not see)
go in an extension trait in the service, so the wording stays identical across its handlers:

```rust
pub trait SourceErrors {
    fn source_not_configured(id: &str) -> Self;
}

impl SourceErrors for ApiError {
    fn source_not_configured(id: &str) -> Self {
        ApiError::not_found(format!("source '{id}' is not configured"))
    }
}
```

---

## Audit events

`audit::record` logs one event per operation that changed something, where who and what meet: the handler.

```rust
web_rs::audit::record(&auth, &headers, "sync", &id, "ok");
```

The event is logged at INFO under the `audit` target with five fields: `actor` (the API key's label,
or `open` when no keys are configured), `action`, `resource`, `outcome`, and `request_id` (the
`x-request-id` header, the key that joins it to the access log). `RUST_LOG=audit=info` keeps these
and nothing else. Record only what ran: a refused request is already in the access log.

---

## Serving the web UI

`UiAssets` serves a built single-page app at `/`, on the API's own address.

```rust
let assets = UiAssets::new(&config.ui_dir, COOKIE_NAME).with_gate(keys, sessions);
let router = router.fallback(serve).with_state(assets);
```

`serve` and `page_for_browsers` are generic over the permissions type, so a service mounts them
through two small wrappers, or names the type (`serve::<Permissions>`). For a request nothing else
in the router matched:

| The request | The answer |
|---|---|
| A path under `/api`, `/swagger-ui` or `/api-docs` | The API's JSON 404, never the app |
| Anything but `GET` or `HEAD` | 405: the UI's files are read-only |
| A page load (`Accept: text/html`) with keys configured and no live session | A redirect to `/api/v1/login?next=<the page>` |
| A file of the build | The file; under `/assets/`, cached for a year (the names change with the content) |
| Any other path | The app's `index.html`, `Cache-Control: no-cache`, whose own router draws the page |

`with_gate` takes the service's API key registry and session store; without it, or with no keys
configured, the app is open as the API is. `page_for_browsers` is a middleware for a path that is
both an API route and an app page, such as `/metrics`: a browser gets the app, a scraper the route.

---

## The router

`router::App` puts together a service's routes and everything around them, always in the same order.

```rust
impl LiveSettings for AppState {
    fn max_body_bytes(&self) -> usize {
        self.config().max_body_bytes
    }
    fn cors_allowed_origins(&self) -> Vec<String> {
        self.config().cors_allowed_origins.clone()
    }
}

App {
    site: site(),
    api_keys,
    sessions: Arc::clone(&state.sessions),
    browser: Some(BrowserUi { assets_dir, session_ttl }), // None: nothing for browsers
    api: Router::new().route("/api/v1/items", get(list_items)),
    public: Router::new().route("/healthz", get(healthz)),
    metrics: get(metrics),
    login: get(login_form).post(login_submit),
}
.into_router(state, middleware::from_fn(track_requests))
```

The service gives its own routes, and the crate adds these:

| Path | What answers |
|---|---|
| `/metrics` | The `metrics` handler, or the app's page for a browser when a UI is served |
| `/api/v1/login` | The `login` handlers, with `browser` only |
| `/api/v1/logout`, `/api/v1/session/extend` | Sign-out and "stay signed in", with `browser` only |
| `/swagger-ui`, `/api-docs/openapi.json` | The document of the `Site`, without syntax highlighting |
| `/` | The web UI, or a redirect to the documentation when there is none |
| Anything else | The web UI, which keeps an unknown API path a JSON 404. Without a UI, a plain 404 |

A request goes through the layers in this order, and its response comes back through them in reverse:

1. The request id: `x-request-id` is kept when the client sent one, and is `req-<n>` otherwise.
2. The trace: a span with the method, the address, the id and the name of the key, and one line per response. Both have the target `tower_http`.
3. The id is copied to the response.
4. Compression, for a client that accepts gzip.
5. The layer given to `into_router`, which measures the request without the time of the compression.
6. CORS, with the origins of the moment. No origins means no CORS headers.
7. The body limit of the moment. A larger body is a 413 that names `server.max_body_bytes`.
8. For `api` only: the browsable pages, the forms of a browser, and the API key or session.

With `browser`, a signed-in browser's form that deletes becomes a DELETE before all of them, since the
route is picked by the method.

`LiveSettings` is asked on every request, so a reload changes both settings without a new router.

---

## The list of credentials

`credentials::list` says where the secrets of each credential come from and if they resolve, never a value.

```rust
#[derive(Serialize, ToSchema)]
pub struct CredentialInfo {
    pub name: String,
    #[serde(flatten)]
    #[schema(inline)]
    pub details: CredentialDetails,
    pub used_by: Vec<String>, // the service's own
}

let listed = web_rs::credentials::list(&config.credentials, secrets, cache_ttl_seconds).await;
let infos: Vec<CredentialInfo> = listed
    .into_iter()
    .map(|(id, _, details)| CredentialInfo {
        name: id.clone(),
        details,
        used_by: ids_where(&config.projects, |p| p.credential.as_deref() == Some(id)),
    })
    .collect();
```

The list is sorted by id. The last argument is the deprecated `secrets.cache_ttl_seconds`: while it is
set, it is the cache shown for every Vault, because it is the one in effect. A service without that key
passes `None`. The route is for admins only: a map of where every secret lives is not for every key.

---

## Route help from the OpenAPI document

`Spec` answers questions about the service's routes from its OpenAPI document, so the help a page shows and the published contract cannot drift.

```rust
static SPEC: OnceLock<Spec> = OnceLock::new();
let spec = SPEC.get_or_init(|| Spec::new(ApiDoc::openapi()));
```

| Method | Answers |
|---|---|
| `lookup(path, method)` | The route a concrete path matched: template, methods, description, parameters, responses |
| `is_gettable(path)` | Whether the path is a GET route, so a breadcrumb can link it |
| `accepts_limit(path)` | Whether the GET route takes `limit`, so a page can offer paging |
| `document()` | The document itself, to publish it |
| `actions(template)` | What a page can offer to do: the route's own writes, and a POST one segment below |

A template matches segment by segment, the way axum's router does, and the most specific template
wins (`/config/validate` over `/config/{file}`). `/api/v1/config/{file}` takes the rest of the path,
slashes included. An action that needs a path value the page does not have is not offered.

---

## The service's Site

`Site` is what the pages and the sign-in form know about the service, fixed for the life of the process.

| Field | What it is |
|---|---|
| `product` | The name in every page's title and header |
| `spec` | The service's `Spec`, built once from its OpenAPI document |
| `session_cookie`, `login_cookie`, `theme_cookie` | The cookie names, so two services on one host never overwrite each other's |
| `raw_routes` | Route templates whose body is the service's product (an output it serves), never drawn as a page |

---

## Browsable pages

`pages::negotiate` is a middleware: the same route answers JSON to a client and a page to a browser.

```rust
router.layer(middleware::from_fn_with_state(site(), web_rs::pages::negotiate))
```

A request whose `Accept` names `text/html` gets the JSON drawn as a page.

What the page shows:
- every value escaped;
- every path the document answers with a GET, as a link;
- breadcrumbs that link only real routes;
- the route's help from the document (description, parameters, responses, the methods it allows);
- for a signed-in browser, a button for each write the object's own `related` declares, with the
  session's CSRF token in its form.

Left as they are:
- `?format=json` gives the bytes back;
- a response that is not JSON passes through;
- a route in `raw_routes` passes through.

A body too large to draw sends the browser to the first page (`?limit=200`) when the route pages,
and to a short explanation when it does not. A window the caller named is drawn whatever its size.

Pages are served with a CSP that allows only their inline style, `Cache-Control: no-store`, and
`Vary: accept, cookie`. `?theme=` picks one of six palettes and the theme cookie remembers it.

---

## The sign-in form

`login` holds the routes behind the sign-in form: an API key or a directory account becomes a browser session.

| Function | Route |
|---|---|
| `login_form(site, sign_in, next, headers)` | `GET /api/v1/login`: the form, with a fresh challenge |
| `login_submit(site, sign_in, keys, sessions, ttl, headers, form)` | `POST /api/v1/login`: checks it, opens the session, redirects to `next` |
| `extend(site, sessions, headers)` | `POST /api/v1/session/extend`: gives the session its lifetime again, and renews its cookie |
| `logout(site, sessions, headers, next)` | `POST /api/v1/logout`: ends the session server-side |

The form only accepts a submission paired with the challenge cookie it planted, so a page on another
site cannot sign a browser in under someone else's key. `next` must be a path on this origin, or
the service's home is used instead. An API key is checked against the key registry in constant time.
A directory account goes through the service's `SignIn`:

```rust
impl SignIn<Permissions> for Directory<'_> {
    fn ldap_enabled(&self) -> bool { ... }
    fn home(&self) -> String { ... }
    async fn ldap_login(&self, username: &str, password: &str)
        -> Result<(String, Permissions), LoginError> { ... }
}
```

What an account may touch comes from the service's own access rules, which is why checking it is
the service's: `ldap_login` answers the account's name and its permissions, or one of the
`LoginError`s. Each error is shown in its own words, with a status that tells the cases apart.

A service mounts `extend` behind its key middleware, so it takes the session cookie and the
`X-CSRF-Token` header; the other routes are public. It answers `204` with the new time left in
`X-Session-Expires-In`, or `401` when the cookie holds no live session. How long a session can be
extended is in [Browser sessions](auth.md#browser-sessions).
