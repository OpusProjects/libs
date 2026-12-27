// What a line of the log looks like in each format, read back as a person or a
// log collector would.

use std::io::Write;
use std::sync::{Arc, Mutex};

use logs_rs::{Format, subscriber};
use tracing_subscriber::EnvFilter;

// A writer that keeps what is written, instead of the standard output.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// The lines that one request writes, at this level of detail.
fn lines(format: Format, filter: &str, colors: bool) -> Vec<String> {
    let kept = Kept::default();
    let writer = kept.clone();
    let log = subscriber(format, EnvFilter::new(filter), colors, move || {
        writer.clone()
    });
    // Only for this closure and this thread: the tests run side by side.
    tracing::subscriber::with_default(log, || {
        let request = tracing::info_span!("request", request_id = "req-7");
        let _inside = request.enter();
        tracing::info!(host = "web01", problem = 54, "Problem changed");
        tracing::debug!("a detail");
    });
    let bytes = kept.0.lock().unwrap().clone();
    let text = String::from_utf8(bytes).unwrap();
    text.lines().map(str::to_string).collect()
}

#[test]
fn json_is_one_flat_object_on_each_line() {
    let lines = lines(Format::Json, "info", true);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(line["level"], "INFO");
    assert_eq!(line["message"], "Problem changed");
    assert_eq!(line["host"], "web01");
    assert_eq!(line["problem"], 54, "a number stays a number");
    assert_eq!(line["span"]["request_id"], "req-7");
    assert!(line["timestamp"].is_string());
    assert!(line.get("spans").is_none(), "said once");
}

#[test]
fn text_has_colors_only_when_asked_for() {
    let plain = lines(Format::Text, "info", false);
    assert_eq!(plain.len(), 1, "{plain:?}");
    assert!(plain[0].contains("INFO"), "{plain:?}");
    assert!(
        plain[0].contains("Problem changed host=\"web01\" problem=54"),
        "{plain:?}"
    );
    assert!(!plain[0].contains('\u{1b}'), "{plain:?}");
    assert!(lines(Format::Text, "info", true)[0].contains('\u{1b}'));
}

#[test]
fn the_filter_says_how_much() {
    assert_eq!(lines(Format::Json, "debug", false).len(), 2);
    assert!(lines(Format::Json, "warn", false).is_empty());
}
