// Real environments, built with python3 and pip. The requirements hold no
// package, so pip has nothing to download and the tests need no network.
use std::path::Path;

use connectors_rs::venv::{VENVS_DIR, bin_dir};
use connectors_rs::{MockVenv, PyVenv, VenvOutcome, VenvPort};

fn checkout(projects: &Path, requirements: &str) {
    std::fs::create_dir_all(projects.join("prj-a")).unwrap();
    std::fs::write(projects.join("prj-a/requirements.txt"), requirements).unwrap();
}

async fn error(projects: &Path) -> String {
    let error = PyVenv::new().ensure(projects, "prj-a").await.unwrap_err();
    error.to_string()
}

#[tokio::test]
async fn a_checkout_without_requirements_builds_nothing() {
    let projects = tempfile::tempdir().unwrap();
    std::fs::create_dir(projects.path().join("prj-a")).unwrap();
    let outcome = PyVenv::new().ensure(projects.path(), "prj-a").await;
    assert_eq!(outcome, Ok(VenvOutcome::NoRequirements));
    assert!(!projects.path().join(VENVS_DIR).exists());
    assert_eq!(bin_dir(projects.path(), "prj-a"), None);
}

#[tokio::test]
async fn an_environment_is_built_once_and_again_when_its_requirements_change() {
    let projects = tempfile::tempdir().unwrap();
    checkout(projects.path(), "# one\n");
    let venv = PyVenv::new();
    let ensure = || venv.ensure(projects.path(), "prj-a");
    assert_eq!(ensure().await, Ok(VenvOutcome::Installed));
    let bin = projects.path().join(".venvs/prj-a/bin");
    assert!(bin.join("python3").exists());
    assert_eq!(
        bin_dir(projects.path(), "prj-a").as_deref(),
        bin.to_str(),
        "the scripts look for it where it was built"
    );
    assert_eq!(ensure().await, Ok(VenvOutcome::Unchanged));
    checkout(projects.path(), "# two\n");
    assert_eq!(ensure().await, Ok(VenvOutcome::Installed));
    assert_eq!(ensure().await, Ok(VenvOutcome::Unchanged));
}

#[tokio::test]
async fn an_install_that_failed_is_tried_again() {
    let projects = tempfile::tempdir().unwrap();
    checkout(projects.path(), "=not a package=\n");
    for _ in 0..2 {
        let error = error(projects.path()).await;
        let start = "pip install -r requirements.txt failed (exit status: 1): ";
        assert!(error.starts_with(start), "{error}");
        assert!(error.contains("not a package"), "{error}");
    }
}

// A pull has a time limit, and it can end while the environment is being made.
#[tokio::test]
async fn an_environment_that_was_cut_off_is_completed() {
    let projects = tempfile::tempdir().unwrap();
    checkout(projects.path(), "# none\n");
    let bin = projects.path().join(".venvs/prj-a/bin");
    let cut = std::process::Command::new("python3")
        .args(["-m", "venv", "--without-pip", ".venvs/prj-a"])
        .current_dir(projects.path())
        .status()
        .unwrap();
    assert!(cut.success() && bin.join("python3").exists() && !bin.join("pip").exists());
    let outcome = PyVenv::new().ensure(projects.path(), "prj-a").await;
    assert_eq!(outcome, Ok(VenvOutcome::Installed));
    assert!(bin.join("pip").exists());
}

#[tokio::test]
async fn every_step_that_fails_says_which() {
    let projects = tempfile::tempdir().unwrap();
    let root = projects.path();
    // The requirements are a folder.
    std::fs::create_dir_all(root.join("prj-a/requirements.txt")).unwrap();
    let why = error(root).await;
    let start = format!("read '{}/prj-a/requirements.txt': ", root.display());
    assert!(why.starts_with(&start), "{why}");
    // The place of the environments is a file.
    std::fs::remove_dir(root.join("prj-a/requirements.txt")).unwrap();
    checkout(root, "# none\n");
    std::fs::write(root.join(VENVS_DIR), "").unwrap();
    let why = error(root).await;
    assert!(why.starts_with("python3 -m venv failed (exit"), "{why}");
    // An environment whose pip can't run.
    std::fs::remove_file(root.join(VENVS_DIR)).unwrap();
    let bin = root.join(".venvs/prj-a/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("pip"), "").unwrap();
    let why = error(root).await;
    let start = "failed to run pip install -r requirements.txt: ";
    assert!(why.starts_with(start), "{why}");
    // One that can't keep what was installed.
    std::fs::remove_file(bin.join("pip")).unwrap();
    std::os::unix::fs::symlink("/bin/true", bin.join("pip")).unwrap();
    std::fs::create_dir(root.join(".venvs/prj-a/.requirements.installed")).unwrap();
    let why = error(root).await;
    assert!(why.starts_with("write venv marker: "), "{why}");
}

#[tokio::test]
async fn the_double_answers_what_it_was_told_and_counts() {
    let venv = MockVenv::new();
    assert_eq!(venv.calls(), 0);
    let outcome = venv.ensure(Path::new("unused"), "prj-a").await;
    assert_eq!(outcome, Ok(VenvOutcome::Installed));
    assert_eq!(venv.calls(), 1);
    let venv = MockVenv::failing("no such package");
    let error = venv.ensure(Path::new("unused"), "prj-a").await.unwrap_err();
    assert_eq!(error.message, "no such package");
}
