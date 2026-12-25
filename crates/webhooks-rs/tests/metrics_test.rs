mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use metrics::{
    Counter, CounterFn, Gauge, Histogram, HistogramFn, Key, KeyName, Metadata, Recorder,
    SharedString, Unit,
};
use support::{PLAIN, Receiver, dispatcher, secrets, webhook};
use webhooks_rs::{Job, Message};

// The metrics a service publishes about its webhooks, by name and labels: a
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
    fn record(&self, _value: f64) {
        self.1.lock().unwrap().push(self.0.clone());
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

#[tokio::test]
async fn every_send_is_counted_and_timed_under_the_services_name() {
    let seen = Seen::default();
    metrics::set_global_recorder(Recording(Arc::clone(&seen)))
        .ok()
        .unwrap();
    let dispatcher = dispatcher();
    let receiver = Receiver::new(&[(200, ""), (404, "")], Duration::ZERO);
    for _ in 0..2 {
        let job = Job::test("w", &webhook(PLAIN), None, Message::new());
        dispatcher.send_once(&*secrets(), &*receiver, job).await;
    }
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "example_webhooks_total{webhook=w,event=test,outcome=success} +1",
            "example_webhook_duration_seconds{webhook=w}",
            "example_webhooks_total{webhook=w,event=test,outcome=error} +1",
            "example_webhook_duration_seconds{webhook=w}",
        ]
    );
}
