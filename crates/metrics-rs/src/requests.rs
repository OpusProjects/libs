use std::time::Instant;

use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::Response;

// Every HTTP request as a counter and a latency histogram, labeled by the
// MATCHED route pattern ("/api/v1/items/{id}"), never the raw path: the URL of
// each item would mint a fresh label value and grow the registry without
// bound. Requests that matched no route share one "unmatched" label for the
// same reason. Status only on the counter: the route already dominates
// latency, and route × method × status on a 15-bucket histogram would multiply
// series for little insight.
//
// `prefix` starts both names. A service mounts this through a short closure
// that passes it.
pub async fn track_requests(prefix: &str, request: Request, next: Next) -> Response {
    let method = request.method().as_str().to_string();
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_string())
        .unwrap_or_else(|| "unmatched".to_string());

    let start = Instant::now();
    let response = next.run(request).await;

    metrics::counter!(
        format!("{prefix}_http_requests_total"),
        "method" => method.clone(),
        "path" => path.clone(),
        "status" => response.status().as_u16().to_string(),
    )
    .increment(1);
    metrics::histogram!(
        format!("{prefix}_http_request_duration_seconds"),
        "method" => method,
        "path" => path,
    )
    .record(start.elapsed().as_secs_f64());

    response
}
