// The warning about a wrong UI directory, read back from a log subscriber.
// Alone in its file, and so in its own process: tracing remembers for the
// whole process whether anyone listens to an event, and a test beside it that
// reaches the same warning with no subscriber can turn it off for this one.
use std::sync::Arc;

use auth_rs::http::Permission;
use web_rs::UiAssets;

#[derive(Clone)]
struct Perm;

impl Permission for Perm {
    fn admin() -> Self {
        Perm
    }
}

const COOKIE: &str = "test_session";

// Collects what the subscriber writes, so the startup warning can be read.
#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// A wrong ui directory is said once, at startup, naming the directory.
#[test]
fn a_directory_without_index_html_is_warned_at_startup() {
    let empty = tempfile::tempdir().unwrap();
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let _ = UiAssets::<Perm>::new(empty.path(), COOKIE);
    });
    let log = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("no index.html"), "{log}");
    assert!(log.contains(&empty.path().display().to_string()), "{log}");
}
