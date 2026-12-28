use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use dashmap::DashMap;
use git_rs::{GitPort, Remote};
use secrets_rs::SecretsPort;
use tokio::sync::RwLock;

// The steps of bringing a checkout up to date. They are separate functions and
// not one, because what a service does between them is its own: what it installs
// after a pull, whom it tells, and which of it happens under the lock.

// The lock of one checkout directory, made on first use.
//
// Several things can write to one checkout: its timer, a person who asks for a
// pull, a reload that clones what is missing. Two at once collide in git
// (`index.lock`), and each would record the commits the other one brought. So a
// pull holds the lock for writing, from before it reads the commit until after
// it reads it again. What only reads the files holds it for reading, so that a
// pull never changes them halfway.
//
// One map for the whole process, by directory: that is what is shared, and a
// pull at the start may run before a service has built its state. Entries are
// never removed: it is one small lock for each project ever configured.
pub fn checkout_lock(dir: &Path) -> Arc<RwLock<()>> {
    static LOCKS: OnceLock<DashMap<PathBuf, Arc<RwLock<()>>>> = OnceLock::new();
    LOCKS
        .get_or_init(DashMap::new)
        .entry(dir.to_path_buf())
        .or_default()
        .clone()
}

// The fields of the credential a project pulls with, as GitPort takes them.
// None is a public repository, which needs none. The error names the credential.
pub async fn resolve_credential(
    secrets: &dyn SecretsPort,
    credential_id: Option<&str>,
) -> Result<HashMap<String, String>, String> {
    match credential_id {
        Some(id) => secrets
            .resolve(id)
            .await
            .map_err(|e| format!("credential '{id}': {}", e.message)),
        None => Ok(HashMap::new()),
    }
}

// What one pull did.
#[derive(Debug, Clone, PartialEq)]
pub struct Pulled {
    pub result: Result<(), String>,
    // "clone" when there was no checkout yet, "pull" when there was: the
    // `operation` of count_git_request.
    pub operation: &'static str,
    // How long git took, for count_git_request.
    pub took: Duration,
    // The commit the checkout was at, and is at now.
    pub before: Option<String>,
    pub after: Option<String>,
}

// Clones or pulls one checkout. The caller holds its checkout_lock for writing.
//
// Bounded, because a remote that never answers would hold up whatever waits for
// the pull. Dropping git's future at the limit also stops the git process, so
// nothing keeps running behind.
pub async fn pull(
    git: &dyn GitPort,
    dir: &Path,
    remote: &Remote,
    credentials: &HashMap<String, String>,
    timeout_seconds: u64,
) -> Pulled {
    let operation = if dir.join(".git").exists() {
        "pull"
    } else {
        "clone"
    };
    let before = git.revision(dir).await;
    let started = Instant::now();
    let limit = Duration::from_secs(timeout_seconds);
    let result = match tokio::time::timeout(limit, git.ensure(dir, remote, credentials)).await {
        Ok(result) => result.map_err(|e| e.message),
        Err(_elapsed) => Err(format!("git operation timed out after {timeout_seconds}s")),
    };
    let took = started.elapsed();
    // Read even when the pull failed: one that died after its reset leaves the
    // checkout somewhere else.
    let after = git.revision(dir).await;
    Pulled {
        result,
        operation,
        took,
        before,
        after,
    }
}

// One request to a git server, counted and timed as
// `<metrics_prefix>_git_requests_total` and
// `<metrics_prefix>_git_request_duration_seconds`. `pull` does not call it: a
// service decides whether it publishes them, and which requests it counts.
pub fn count_git_request(
    metrics_prefix: &str,
    project_id: &str,
    operation: &'static str,
    ok: bool,
    took: Duration,
) {
    let outcome = if ok { "success" } else { "error" };
    metrics::counter!(
        format!("{metrics_prefix}_git_requests_total"),
        "project" => project_id.to_string(),
        "operation" => operation,
        "outcome" => outcome
    )
    .increment(1);
    metrics::histogram!(
        format!("{metrics_prefix}_git_request_duration_seconds"),
        "project" => project_id.to_string(),
        "operation" => operation
    )
    .record(took.as_secs_f64());
}
