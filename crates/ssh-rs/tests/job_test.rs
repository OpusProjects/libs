// Jobs against a server on 127.0.0.1 that runs them for real, with the sh and
// the timeout of this machine.

mod host;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use host::{Host, endpoint};
use ssh_rs::{Job, JobEnd, JobId, NotSent, Platform, Session, Stream};

fn job(script: &str) -> Job {
    Job {
        id: JobId::random(),
        platform: Platform::Unix,
        script: script.as_bytes().to_vec(),
        args: Vec::new(),
        variables: BTreeMap::new(),
        sudo: None,
        limit: Duration::from_secs(30),
        grace: Duration::from_secs(1),
    }
}

// A server with a temporary directory of its own, to see what is left there.
async fn session(tmp: &tempfile::TempDir) -> Session {
    let host = Host {
        tmp: Some(tmp.path().to_string_lossy().into_owned()),
        ..Host::default()
    };
    Session::connect(&endpoint(host.start().await), None)
        .await
        .unwrap()
}

async fn run(session: &Session, job: &Job) -> (JobEnd, String, String) {
    try_run(session, job).await.unwrap()
}

async fn try_run(session: &Session, job: &Job) -> Result<(JobEnd, String, String), NotSent> {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let end = session
        .run_job(job, |stream, data| match stream {
            Stream::Stdout => out.extend_from_slice(data),
            Stream::Stderr => err.extend_from_slice(data),
        })
        .await?;
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    Ok((end, text(out), text(err)))
}

fn code(code: i64) -> JobEnd {
    JobEnd::Code {
        code,
        timed_out: false,
        stopped: false,
    }
}

fn left_in(tmp: &tempfile::TempDir) -> Vec<String> {
    (std::fs::read_dir(tmp.path()).unwrap())
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

// Whether a process with this command line runs on this machine.
fn runs(pattern: &str) -> bool {
    let found = std::process::Command::new("pgrep")
        .args(["-f", pattern])
        .status();
    found.unwrap().success()
}

#[tokio::test]
async fn a_job_runs_with_its_arguments_and_variables_and_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let session = session(&tmp).await;
    let mut job = job("echo \"$1|$2|$TOKEN\"; printf 'no newline' >&2; exit 7\n");
    job.args = vec!["a b".to_string(), "it's \"$HOME\"".to_string()];
    job.variables = BTreeMap::from([("TOKEN".to_string(), "x'y\n$z".to_string())]);
    let (end, out, err) = run(&session, &job).await;
    assert_eq!(end, code(7));
    assert_eq!(out, "a b|it's \"$HOME\"|x'y\n$z\n");
    assert_eq!(err, "no newline");
    assert!(left_in(&tmp).is_empty());
}

#[tokio::test]
async fn the_time_limit_stops_everything_the_script_started() {
    let tmp = tempfile::tempdir().unwrap();
    let session = session(&tmp).await;
    let mut job = job("trap '' TERM; sleep 6161 & echo here; sleep 6161; sleep 6161\n");
    job.limit = Duration::from_secs(1);
    let began = Instant::now();
    let (end, out, _) = run(&session, &job).await;
    assert!(
        matches!(
            end,
            JobEnd::Code {
                timed_out: true,
                stopped: false,
                ..
            }
        ),
        "{end:?}"
    );
    assert_eq!(out, "here\n");
    assert!(began.elapsed() < Duration::from_secs(10));
    assert!(!runs("sleep 6161"));
    assert!(left_in(&tmp).is_empty());
}

#[tokio::test]
async fn a_job_is_stopped_from_another_session() {
    let tmp = tempfile::tempdir().unwrap();
    let (one, other) = (session(&tmp).await, session(&tmp).await);
    let job = job("sleep 6262\n");
    let stopping = async {
        while !runs("sleep 6262") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        other
            .stop_job(&job.id, Platform::Unix, None, job.grace)
            .await
    };
    let ((end, _, _), stopped) = tokio::join!(run(&one, &job), stopping);
    assert_eq!(stopped, Ok(true));
    assert!(
        matches!(
            end,
            JobEnd::Code {
                timed_out: false,
                stopped: true,
                ..
            }
        ),
        "{end:?}"
    );
    assert!(!runs("sleep 6262"));
    // Now there is no such job.
    let again = other
        .stop_job(&job.id, Platform::Unix, None, job.grace)
        .await;
    assert_eq!(again, Ok(false));
}

#[tokio::test]
async fn a_cut_connection_is_unknown_and_the_job_can_still_be_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Host {
        cut_after: Some(Duration::from_secs(1)),
        tmp: Some(tmp.path().to_string_lossy().into_owned()),
        ..Host::default()
    };
    let session = Session::connect(&endpoint(host.start().await), None)
        .await
        .unwrap();
    let job = job("sleep 6363\n");
    let (end, _, _) = run(&session, &job).await;
    assert_eq!(end, JobEnd::Unknown("the connection was lost".to_string()));
    assert!(runs("sleep 6363"), "closing the session stops nothing");
    let closed = session
        .stop_job(&job.id, Platform::Unix, None, job.grace)
        .await;
    assert!(closed.unwrap_err().contains("could not be sent"));
    let again = self::session(&tmp).await;
    let stopped = again
        .stop_job(&job.id, Platform::Unix, None, job.grace)
        .await;
    assert_eq!(stopped, Ok(true));
    assert!(!runs("sleep 6363"));
}

#[tokio::test]
async fn the_same_job_never_starts_twice_on_a_host() {
    let tmp = tempfile::tempdir().unwrap();
    let session = session(&tmp).await;
    let job = job("echo ran\n");
    std::fs::create_dir(tmp.path().join(format!("ssh-job.{}", job.id))).unwrap();
    let (end, out, _) = run(&session, &job).await;
    assert!(
        matches!(&end, JobEnd::NotStarted(why) if why.contains("could not be created")),
        "{end:?}"
    );
    assert_eq!(out, "");
}

#[tokio::test]
async fn something_left_in_the_background_does_not_hold_the_job() {
    let tmp = tempfile::tempdir().unwrap();
    let session = session(&tmp).await;
    let began = Instant::now();
    let (end, _, _) = run(&session, &job("sleep 20 & echo started\n")).await;
    assert_eq!(end, code(0));
    assert!(began.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn sudo_runs_it_as_another_user_or_says_why_not() {
    let (tmp, bin) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let sudo = |text: &str| {
        let path = bin.path().join("sudo");
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let host = Host {
        path: Some(bin.path().to_string_lossy().into_owned()),
        tmp: Some(tmp.path().to_string_lossy().into_owned()),
        ..Host::default()
    };
    let session = Session::connect(&endpoint(host.start().await), None)
        .await
        .unwrap();
    let mut job = job("echo \"as $AS_USER\"\n");
    job.sudo = Some("backup".to_string());
    sudo(
        "#!/bin/sh\n[ \"$1 $2 $4\" = '-n -u --' ] || exit 9\nexport AS_USER=\"$3\"; shift 4; exec \"$@\"\n",
    );
    assert_eq!(run(&session, &job).await.1, "as backup\n");

    job.id = JobId::random();
    sudo("#!/bin/sh\necho 'sudo: a password is required' >&2; exit 1\n");
    let (end, _, err) = run(&session, &job).await;
    let why = "sudo: a password is required (exit code 1)".to_string();
    assert_eq!(end, JobEnd::NotStarted(why));
    assert_eq!(err, "sudo: a password is required\n");
    let stopped = session
        .stop_job(&job.id, Platform::Unix, Some("backup"), job.grace)
        .await;
    assert!(stopped.unwrap_err().contains("a password is required"));
    let bad = session
        .stop_job(&job.id, Platform::Unix, Some("; id"), job.grace)
        .await;
    assert!(bad.unwrap_err().contains("not a user name"));
}

#[tokio::test]
async fn a_launcher_that_dies_leaves_it_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let session = session(&tmp).await;
    // The script kills the launcher, its grandparent.
    let script = "kill -9 $(ps -o ppid= -p $PPID)\nsleep 1\n";
    let (end, _, _) = run(&session, &job(script)).await;
    assert!(
        matches!(&end, JobEnd::Unknown(why) if why.contains("without saying")),
        "{end:?}"
    );
}

#[tokio::test]
async fn a_job_that_cannot_work_is_never_sent() {
    let tmp = tempfile::tempdir().unwrap();
    let session = session(&tmp).await;
    let mut bad = job("id\n");
    bad.limit = Duration::ZERO;
    let why = try_run(&session, &bad).await.unwrap_err();
    assert!(why.0.contains("time limit"), "{why}");
}

// A Windows host is only pretended here: its programs are not on this machine.
#[tokio::test]
async fn a_windows_host_is_asked_for_powershell() {
    let bin = tempfile::tempdir().unwrap();
    let path = bin.path().join("powershell");
    // It answers as the launcher would, with the id it reads in the settings.
    let text = "#!/bin/sh\nread a; read settings; id=$(echo \"$settings\" | base64 -d | grep -o '\"id\":\"[0-9a-f]*' | cut -d'\"' -f4)\n[ -n \"$id\" ] || exit 3\nprintf '\\036%s started\\n' \"$id\" >&2; echo hi; printf '\\036%s ended 5 no\\nrest\\036' \"$id\" >&2; exit 5\n";
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let host = Host {
        path: Some(bin.path().to_string_lossy().into_owned()),
        ..Host::default()
    };
    let session = Session::connect(&endpoint(host.start().await), None)
        .await
        .unwrap();
    let mut job = job("Write-Output hi");
    job.platform = Platform::Windows;
    let (end, out, err) = run(&session, &job).await;
    assert_eq!((end, out.as_str()), (code(5), "hi\n"));
    assert_eq!(err, "rest\u{1e}");
    let stopped = session
        .stop_job(&job.id, Platform::Windows, None, job.grace)
        .await;
    assert_eq!(stopped, Ok(false));
}

// Time only moves when nothing else happens, so the minute goes by at once.
#[tokio::test]
async fn a_host_that_stops_answering_is_given_up() {
    let bin = tempfile::tempdir().unwrap();
    let path = bin.path().join("sudo");
    std::fs::write(&path, "#!/bin/sh\nexec sleep 3\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let host = Host {
        path: Some(bin.path().to_string_lossy().into_owned()),
        ..Host::default()
    };
    // No signs of life asked for: with this clock they would all be late.
    let endpoint = ssh_rs::Endpoint {
        keepalive: None,
        ..endpoint(host.start().await)
    };
    let session = Session::connect(&endpoint, None).await.unwrap();
    let mut job = job("id\n");
    job.sudo = Some("root".to_string());
    tokio::time::pause();
    let (end, _, _) = run(&session, &job).await;
    let why = "the host stopped answering".to_string();
    assert_eq!(end, JobEnd::Unknown(why.clone()));
    let stopped = session
        .stop_job(&job.id, Platform::Unix, Some("root"), job.grace)
        .await;
    assert_eq!(stopped, Err(why));
}

#[tokio::test]
async fn a_host_that_runs_nothing_started_nothing() {
    let bin = tempfile::tempdir().unwrap();
    let host = Host {
        path: Some(bin.path().to_string_lossy().into_owned()),
        closed_to_commands: true,
        ..Host::default()
    };
    let session = Session::connect(&endpoint(host.start().await), None)
        .await
        .unwrap();
    let (end, _, _) = run(&session, &job("id\n")).await;
    assert!(matches!(end, JobEnd::NotStarted(_)), "{end:?}");
}
