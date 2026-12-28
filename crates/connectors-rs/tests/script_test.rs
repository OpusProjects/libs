// Real scripts, started as a service starts them.
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use connectors_rs::{Failure, Script, ScriptError, environment, find, spawn};

fn sh(text: &str) -> Script {
    Script::new("sh").arg("-c").arg(text)
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

#[tokio::test]
async fn a_script_gets_what_it_was_given_and_nothing_of_the_service() {
    // SAFETY: a name of its own, that nothing else reads.
    unsafe { std::env::set_var("CONNECTORS_TEST_KEY_OF_THE_SERVICE", "leaked") };
    let dir = tempfile::tempdir().unwrap();
    let credentials = HashMap::from([("api_token".to_string(), "t0ken".to_string())]);
    let output = Script::new("sh")
        .args(&["-c".to_string(), "env; pwd; echo \"$1\"; cat".to_string()])
        .arg("name")
        .arg("a $HOME b")
        .directory(dir.path())
        .variable("PLAIN", "yes")
        .json("SOURCE_CONFIG", &HashMap::from([("url", "https://x")]))
        .credentials(&credentials)
        .input("asked")
        .run()
        .await
        .unwrap();
    let stdout = text(output.stdout);
    for part in [
        "PATH=",
        "PLAIN=yes",
        "SOURCE_CONFIG={\"url\":\"https://x\"}",
        "CREDENTIAL_API_TOKEN=t0ken",
        dir.path().file_name().unwrap().to_str().unwrap(),
        "a $HOME b\nasked",
    ] {
        assert!(stdout.contains(part), "{part}: {stdout}");
    }
    assert!(!stdout.contains("leaked"), "{stdout}");
}

#[tokio::test]
async fn a_virtual_environment_comes_first() {
    let venv = tempfile::tempdir().unwrap();
    let python = venv.path().join("bin/python3");
    std::fs::create_dir(venv.path().join("bin")).unwrap();
    std::fs::write(&python, "#!/bin/sh\necho \"mine $VIRTUAL_ENV\"\n").unwrap();
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = sh("python3").venv(venv.path()).run().await.unwrap();
    assert_eq!(
        text(output.stdout),
        format!("mine {}\n", venv.path().display())
    );
}

#[tokio::test]
async fn a_failure_says_why_without_the_credentials() {
    let credentials = HashMap::from([("password".to_string(), "hunter22".to_string())]);
    let error = sh("echo first >&2; echo \"refused: $CREDENTIAL_PASSWORD\" >&2; exit 3")
        .credentials(&credentials)
        .run()
        .await
        .unwrap_err();
    assert_eq!(error.failure, Failure::Exit(Some(3)));
    assert_eq!(error.stderr, "first\nrefused: ***");
    assert_eq!(
        error.to_string(),
        "the script ended with code 3: refused: ***"
    );
}

#[tokio::test]
async fn every_failure_has_its_words() {
    let words = |failure| {
        ScriptError {
            failure,
            stderr: String::new(),
        }
        .to_string()
    };
    assert_eq!(
        words(Failure::TooLong(5)),
        "the script printed more than 5 bytes"
    );
    let error = sh("kill -9 $$").run().await.unwrap_err();
    assert_eq!(error.failure, Failure::Exit(None));
    assert_eq!(error.to_string(), "the script was stopped by a signal");
    let error = Script::new("/no/such/file").run().await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "the script could not start: /no/such/file: No such file or directory (os error 2)"
    );
    assert_eq!(
        error.failure,
        Failure::Start {
            program: "/no/such/file".to_string(),
            why: "No such file or directory (os error 2)".to_string(),
        }
    );
}

#[tokio::test]
async fn one_that_takes_too_long_is_stopped_with_all_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let error = sh("(sleep 2; touch late) & echo half; sleep 60")
        .directory(dir.path())
        .timeout(Duration::from_secs(1))
        .run()
        .await
        .unwrap_err();
    assert_eq!(error.failure, Failure::Timeout(Duration::from_secs(1)));
    assert_eq!(error.to_string(), "the script did not end within 1 seconds");
    assert!(started.elapsed() < Duration::from_secs(30));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!dir.path().join("late").exists());
}

#[tokio::test]
async fn one_that_prints_too_much_is_stopped() {
    let started = Instant::now();
    let error = sh("yes")
        .max_output(1000)
        .timeout(Duration::from_secs(60))
        .run()
        .await
        .unwrap_err();
    assert_eq!(error.failure, Failure::TooLong(1000));
    assert!(started.elapsed() < Duration::from_secs(30));
    let exact = sh("printf 12345").max_output(5).run().await.unwrap();
    assert_eq!(exact.stdout, b"12345");
}

// A pipe holds 64 KiB: whoever writes, reads and waits in turns stops there.
#[tokio::test]
async fn long_texts_go_through_in_both_directions() {
    let input = "x".repeat(1024 * 1024);
    let output = sh("cat").input(input.clone()).run().await.unwrap();
    assert_eq!(output.stdout.len(), input.len());
    // One that reads nothing is no failure.
    let output = sh("echo done").input(input).run().await.unwrap();
    assert_eq!(output.stdout, b"done\n");
}

#[tokio::test]
async fn only_the_end_of_a_long_stderr_is_kept() {
    let output = sh(
        "i=0; while [ $i -lt 20000 ]; do echo 'línea é é é é'; i=$((i+1)); done >&2; echo last >&2",
    )
    .run()
    .await
    .unwrap();
    assert!(output.stderr.ends_with("last"));
    assert!(output.stderr.len() <= 4096);
}

#[tokio::test]
async fn a_service_can_have_all_of_stderr_as_it_came() {
    let credentials = HashMap::from([("password".to_string(), "hunter22".to_string())]);
    let error = sh("echo \"$CREDENTIAL_PASSWORD\" >&2; yes 1234567 | head -n 50000 >&2; exit 1")
        .credentials(&credentials)
        .whole_stderr()
        .run()
        .await
        .unwrap_err();
    assert!(error.stderr.starts_with("***\n1234567\n"));
    assert!(error.stderr.ends_with("1234567\n"));
    assert_eq!(error.stderr.len(), 4 + 8 * 50_000);
}

#[tokio::test]
async fn a_service_can_set_the_limits_itself() {
    let dir = tempfile::tempdir().unwrap();
    let unlimited = |text| {
        sh(text)
            .directory(dir.path())
            .timeout(Duration::MAX)
            .max_output(usize::MAX)
    };
    let output = unlimited("echo done").run().await.unwrap();
    assert_eq!(output.stdout, b"done\n");
    // Dropping the run stops what the script started too.
    let run = unlimited("(sleep 2; touch late) & sleep 60").run();
    let stopped = tokio::time::timeout(Duration::from_secs(1), run).await;
    assert!(stopped.is_err());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!dir.path().join("late").exists());
}

#[tokio::test]
async fn without_input_there_is_no_pipe_to_read_from() {
    let kind = "if [ -p /dev/stdin ]; then echo pipe; else echo none; fi; cat";
    let output = sh(kind).run().await.unwrap();
    assert_eq!(output.stdout, b"none\n");
    let output = sh(kind).input("asked").run().await.unwrap();
    assert_eq!(output.stdout, b"pipe\nasked");
}

// What a service with a runner of its own builds on.
#[tokio::test]
async fn a_command_can_be_started_without_a_script() {
    let mut command = environment::clean(Path::new("/bin/sh"));
    environment::activate(&mut command, Path::new("/venvs/a"));
    command
        .args(["-c", "echo \"$PATH $VIRTUAL_ENV\""])
        .stdout(std::process::Stdio::piped());
    let output = spawn(&mut command).await.unwrap().wait_with_output().await;
    let stdout = text(output.unwrap().stdout);
    assert!(stdout.starts_with("/venvs/a/bin:"), "{stdout}");
    assert!(stdout.ends_with(" /venvs/a\n"), "{stdout}");
    // The error is the system's own, for the service to put in its words.
    let missing = spawn(&mut environment::clean(Path::new("/no/such/file"))).await;
    assert_eq!(
        missing.unwrap_err().to_string(),
        "No such file or directory (os error 2)"
    );
}

#[tokio::test]
async fn a_busy_file_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("script");
    std::fs::write(&path, "#!/bin/sh\necho ran\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let open = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    let writer = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        drop(open);
    });
    let output = Script::new(&path).run().await.unwrap();
    assert_eq!(output.stdout, b"ran\n");
    writer.await.unwrap();
}

#[test]
fn a_script_is_a_file_inside_its_repository() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir_all(root.join("folder")).unwrap();
    std::fs::write(root.join("folder/a.py"), "").unwrap();
    std::fs::write(dir.path().join("secret"), "").unwrap();
    std::os::unix::fs::symlink("../secret", root.join("out")).unwrap();
    std::os::unix::fs::symlink("folder/a.py", root.join("in")).unwrap();
    assert!(find(&root, "folder/a.py").unwrap().ends_with("folder/a.py"));
    assert!(find(&root, "in").is_ok());
    for (path, why) in [
        ("", "not a path"),
        ("../secret", "not a path"),
        ("/etc/passwd", "not a path"),
        (".git/config", "not a path"),
        ("b.py", "no file"),
        ("folder", "not a file"),
        ("out", "link out"),
    ] {
        assert!(find(&root, path).unwrap_err().contains(why), "{path}");
    }
    assert!(find(Path::new("/no/such"), "a").is_err());
}
