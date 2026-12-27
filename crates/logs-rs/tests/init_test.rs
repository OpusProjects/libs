// init() changes the whole process, and reads its environment: a test binary of
// its own, with one test, so nothing runs beside it.

use logs_rs::{FORMAT_VARIABLE, init};

fn set(variable: &str, value: &str) {
    // SAFETY: this is the only test of the binary, so no other thread reads
    // the environment meanwhile.
    unsafe { std::env::set_var(variable, value) };
}

#[test]
fn the_environment_chooses_and_the_log_starts_once() {
    set("NO_COLOR", "1");
    set(FORMAT_VARIABLE, "xml");
    assert_eq!(
        init(),
        Err("LOG_FORMAT is 'xml': it must be text or json".to_string())
    );
    set(FORMAT_VARIABLE, "json");
    assert_eq!(init(), Ok(()));
    assert!(tracing::enabled!(tracing::Level::INFO));
    let again = init().unwrap_err();
    assert!(again.starts_with("the log could not start"), "{again}");
}
