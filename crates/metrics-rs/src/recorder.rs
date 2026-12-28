use std::sync::OnceLock;

use metrics_exporter_prometheus::{PrometheusBuilder, PrometheusHandle};

use crate::process::record_process_gauges;

// The metrics recorder is a process-wide global (like the tracing subscriber),
// so it can only be installed once. OnceLock makes repeated calls share the
// same recorder instead of failing on the second install: every integration
// test of a service builds its own app.
static PROMETHEUS: OnceLock<PrometheusHandle> = OnceLock::new();

// Bucket edges for every histogram in the process. Without them the exporter
// renders histograms as SUMMARIES (client-side quantiles), which cannot be
// aggregated across instances: avg(p99) of two pods is not a p99 of the
// fleet. Buckets can: sum the `_bucket` series and take histogram_quantile
// over the fleet. The spread covers both populations sharing the registry:
// HTTP requests (milliseconds) and the longer work of a service, such as
// scripts and webhooks (seconds, up to a 300-second timeout).
const DURATION_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0,
];

fn handle() -> &'static PrometheusHandle {
    PROMETHEUS.get_or_init(|| {
        PrometheusBuilder::new()
            .set_buckets(DURATION_BUCKETS)
            .expect("bucket list is non-empty")
            .install_recorder()
            .expect("failed to install Prometheus metrics recorder")
    })
}

// Installs the recorder. A service calls it before anything can record,
// because metrics recorded before that are silently dropped. Calling it again
// does nothing. It panics if the process already has a recorder that is not
// from this crate.
pub fn install() {
    handle();
}

// Sets `<prefix>_build_info`: a constant 1 whose label carries the version,
// so any other series can be joined onto it. The service passes its own
// env!("CARGO_PKG_VERSION"): here it would be the version of this crate.
pub fn record_build_info(prefix: &str, version: &'static str) {
    metrics::gauge!(format!("{prefix}_build_info"), "version" => version).set(1.0);
}

// The body of /metrics, in the Prometheus text format. The gauges of the
// process are read here, so they are always of this scrape. A service sets
// its own scrape-time gauges just before.
pub fn render() -> String {
    // First, or on a process that never called install() the gauges below
    // would go nowhere.
    let handle = handle();
    record_process_gauges();
    handle.render()
}
