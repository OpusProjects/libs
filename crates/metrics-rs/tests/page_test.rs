// The page of a small service: its routes behind the middleware, a gauge of its
// own, and /metrics read as Prometheus reads it.
//
// The recorder is one per process and the tests of this file share it, so each
// test uses a prefix of its own.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware;
use axum::routing::get;
use tower::ServiceExt;

fn service(prefix: &'static str) -> Router {
    metrics_rs::install();
    Router::new()
        .route("/items/{id}", get(|| async { "item" }))
        .route("/broken", get(|| async { StatusCode::BAD_GATEWAY }))
        .layer(middleware::from_fn(move |request, next| {
            metrics_rs::track_requests(prefix, request, next)
        }))
}

async fn ask(app: &Router, method: &str, path: &str) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(request).await.unwrap();
}

fn has_line(page: &str, line: &str) {
    assert!(page.lines().any(|l| l == line), "no {line} in:\n{page}");
}

#[tokio::test]
async fn requests_are_counted_by_method_route_and_status() {
    let app = service("counted");
    ask(&app, "GET", "/items/1").await;
    ask(&app, "GET", "/items/2").await;
    ask(&app, "GET", "/broken").await;
    ask(&app, "POST", "/broken").await;

    let page = metrics_rs::render();
    has_line(&page, "# TYPE counted_http_requests_total counter");
    // Two items, one series: the label is the route, not the address
    has_line(
        &page,
        r#"counted_http_requests_total{method="GET",path="/items/{id}",status="200"} 2"#,
    );
    has_line(
        &page,
        r#"counted_http_requests_total{method="GET",path="/broken",status="502"} 1"#,
    );
    has_line(
        &page,
        r#"counted_http_requests_total{method="POST",path="/broken",status="405"} 1"#,
    );
}

#[tokio::test]
async fn addresses_without_a_route_share_one_label() {
    let app = service("lost");
    ask(&app, "GET", "/a").await;
    ask(&app, "GET", "/b").await;
    has_line(
        &metrics_rs::render(),
        r#"lost_http_requests_total{method="GET",path="unmatched",status="404"} 2"#,
    );
}

#[tokio::test]
async fn durations_are_buckets_and_carry_no_status() {
    let app = service("timed");
    ask(&app, "GET", "/items/1").await;

    let page = metrics_rs::render();
    has_line(
        &page,
        "# TYPE timed_http_request_duration_seconds histogram",
    );
    let start =
        r#"timed_http_request_duration_seconds_bucket{method="GET",path="/items/{id}",le=""#;
    let edges: Vec<&str> = page
        .lines()
        .filter_map(|line| line.strip_prefix(start)?.split('"').next())
        .collect();
    assert_eq!(
        edges,
        [
            "0.005", "0.01", "0.025", "0.05", "0.1", "0.25", "0.5", "1", "2.5", "5", "10", "30",
            "60", "120", "300", "+Inf"
        ]
    );
    has_line(
        &page,
        r#"timed_http_request_duration_seconds_count{method="GET",path="/items/{id}"} 1"#,
    );
}

#[test]
fn the_build_is_a_constant_one_with_its_version() {
    metrics_rs::install();
    metrics_rs::record_build_info("built", "1.2.3");
    has_line(
        &metrics_rs::render(),
        r#"built_build_info{version="1.2.3"} 1"#,
    );
}

#[test]
fn the_gauges_of_the_service_are_on_the_same_page() {
    metrics_rs::install();
    // A second install keeps the recorder, and what it holds
    metrics::gauge!("own_queue_length").set(7.0);
    metrics_rs::install();
    has_line(&metrics_rs::render(), "own_queue_length 7");
}

#[cfg(target_os = "linux")]
#[test]
fn the_process_has_the_standard_names() {
    let page = metrics_rs::render();
    // No process_max_fds: with no limit on open files it is left out
    for name in [
        "process_resident_memory_bytes",
        "process_virtual_memory_bytes",
        "process_threads",
        "process_cpu_seconds_total",
        "process_open_fds",
    ] {
        has_line(&page, &format!("# TYPE {name} gauge"));
    }
}
