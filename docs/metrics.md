# Metrics

How a service uses the `metrics-rs` crate: installing the Prometheus recorder, counting its HTTP
requests, and answering `/metrics`.

- [Depending on the crate](#depending-on-the-crate)
- [Installing the recorder](#installing-the-recorder)
- [Counting requests](#counting-requests)
- [The page](#the-page)
- [Requiring a key](#requiring-a-key)
- [The metrics](#the-metrics)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, with the same tag for every crate.

```toml
metrics-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.7.0" }
```

The service keeps `metrics` as its own dependency, for the macros that record what it measures. It has to
be the same version (0.25), or what it records reaches no recorder. It no longer needs
`metrics-exporter-prometheus`.

---

## Installing the recorder

A service calls `install` before anything can record: what is recorded earlier is dropped.

```rust
metrics_rs::install();
```

There is one recorder per process, and calling it again does nothing, so tests that build the service many
times share it. It panics if the process already has a recorder from somewhere else.

---

## Counting requests

`track_requests` is a middleware that counts and times every request, mounted with the service's prefix.

```rust
let router = router.layer(middleware::from_fn(|request, next| {
    metrics_rs::track_requests("example", request, next)
}));
```

Mount it inside the compression layer, so the time is what the service took and not the gzip of the answer.
A request is labeled with its route (`/items/{id}`), never with its address: one series per item would grow
without end. Requests with no route share the label `unmatched`.

---

## The page

The `/metrics` handler stays in the service: it sets the gauges of its own state, then renders.

```rust
async fn metrics(State(state): State<Arc<AppState>>) -> String {
    metrics::gauge!("example_queue_length").set(state.queue.len() as f64);
    metrics_rs::record_build_info("example", env!("CARGO_PKG_VERSION"));
    metrics_rs::render()
}
```

An age grows with the clock, not with events, so a gauge of one is right only when it is set on each scrape.
`render` reads the gauges of the process by itself.

---

## Requiring a key

`authorize` decides whether a request may read the page, for a service that does not leave it public.

```rust
if state.config().metrics_require_auth {
    metrics_rs::authorize(COOKIE_NAME, &headers, &keys, sessions.as_deref())?;
}
```

`keys` and `sessions` are the `ApiKeys` and `Sessions` of `auth-rs` that the router carries as extensions.
Called from the handler, it lets the setting change without a restart.

| The request has | Answer |
|---|---|
| Anything, on a service with no API keys | Allowed: authentication is off there |
| An API key in either header | Allowed if it matches, else `Rejection::InvalidApiKey` |
| No key, and the cookie of a live session | Allowed |
| Neither | `Rejection::MissingApiKey` |

`web-rs` turns a `Rejection` into its `ApiError`, so `?` is enough in a handler that returns one.

---

## The metrics

These are all the metrics the crate records; `<prefix>` is what the service passes.

| Metric | Type | Labels |
|---|---|---|
| `<prefix>_http_requests_total` | Counter | `method`, `path`, `status` |
| `<prefix>_http_request_duration_seconds` | Histogram | `method`, `path` |
| `<prefix>_build_info` | Gauge, always 1 | `version` |
| `process_resident_memory_bytes`, `process_virtual_memory_bytes` | Gauge | None |
| `process_cpu_seconds_total` | Gauge | None |
| `process_threads` | Gauge | None |
| `process_open_fds`, `process_max_fds` | Gauge | None |

The gauges of the process have the standard Prometheus names, so stock dashboards and alerts work. They are
read from `/proc`, and left out on systems that are not Linux.

Every histogram of the process, the service's own included, has the same buckets in seconds: `0.005`, `0.01`,
`0.025`, `0.05`, `0.1`, `0.25`, `0.5`, `1`, `2.5`, `5`, `10`, `30`, `60`, `120` and `300`. Buckets add up across
instances, which quantiles computed in each one do not.
