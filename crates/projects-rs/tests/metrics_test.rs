use std::sync::{Arc, Mutex};
use std::time::Duration;

use metrics::{
    Counter, CounterFn, Gauge, Histogram, HistogramFn, Key, KeyName, Metadata, Recorder,
    SharedString, Unit,
};
use projects_rs::count_git_request;

// The metrics a service publishes about its git requests, by name and labels: a
// dashboard and an alert are written against them. In a test binary of its
// own, because the recorder is one for the whole process.

type Seen = Arc<Mutex<Vec<String>>>;

struct Recording(Seen);

// One metric, written down each time it moves.
struct Metric(String, Seen);

impl CounterFn for Metric {
    fn increment(&self, value: u64) {
        self.1.lock().unwrap().push(format!("{} +{value}", self.0));
    }
    fn absolute(&self, _value: u64) {}
}

impl HistogramFn for Metric {
    fn record(&self, value: f64) {
        self.1.lock().unwrap().push(format!("{} {value}", self.0));
    }
}

impl Recording {
    fn metric(&self, key: &Key) -> Arc<Metric> {
        let labels: Vec<String> = key
            .labels()
            .map(|l| format!("{}={}", l.key(), l.value()))
            .collect();
        let name = format!("{}{{{}}}", key.name(), labels.join(","));
        Arc::new(Metric(name, Arc::clone(&self.0)))
    }
}

impl Recorder for Recording {
    fn describe_counter(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_gauge(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_histogram(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn register_counter(&self, key: &Key, _: &Metadata<'_>) -> Counter {
        Counter::from_arc(self.metric(key))
    }
    fn register_gauge(&self, _: &Key, _: &Metadata<'_>) -> Gauge {
        Gauge::noop()
    }
    fn register_histogram(&self, key: &Key, _: &Metadata<'_>) -> Histogram {
        Histogram::from_arc(self.metric(key))
    }
}

#[test]
fn every_request_is_counted_and_timed_under_the_services_name() {
    let seen = Seen::default();
    metrics::set_global_recorder(Recording(Arc::clone(&seen)))
        .ok()
        .unwrap();
    count_git_request("example", "p", "clone", true, Duration::from_millis(1500));
    count_git_request("example", "p", "pull", false, Duration::from_secs(2));
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "example_git_requests_total{project=p,operation=clone,outcome=success} +1",
            "example_git_request_duration_seconds{project=p,operation=clone} 1.5",
            "example_git_requests_total{project=p,operation=pull,outcome=error} +1",
            "example_git_request_duration_seconds{project=p,operation=pull} 2",
        ]
    );
}
