use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use git_rs::{GitError, GitFuture, GitPort, Remote, RevisionFuture};
use projects_rs::{Pulled, checkout_lock, pull, resolve_credential};
use secrets_rs::mock::MockSecrets;

// A checkout whose commit moves at the END of each pull, after a pause: c0, c1,
// c2. Two pulls that overlapped would both start from the same commit.
#[derive(Default)]
struct MovingGit {
    at: Mutex<u32>,
    takes: Duration,
    // A pull that moves the checkout and then fails.
    fails: Option<&'static str>,
}

impl GitPort for MovingGit {
    fn ensure(&self, _: &Path, _: &Remote, _: &HashMap<String, String>) -> GitFuture<'_> {
        Box::pin(async move {
            tokio::time::sleep(self.takes).await;
            *self.at.lock().unwrap() += 1;
            match self.fails {
                Some(message) => Err(GitError {
                    message: message.to_string(),
                }),
                None => Ok(()),
            }
        })
    }

    fn revision(&self, _: &Path) -> RevisionFuture<'_> {
        let at = format!("c{}", self.at.lock().unwrap());
        Box::pin(async move { Some(at) })
    }
}

fn remote() -> Remote {
    Remote {
        url: "https://git.example.com/repo.git".to_string(),
        branch: "main".to_string(),
    }
}

async fn pull_in(git: &MovingGit, dir: &Path) -> Pulled {
    pull(git, dir, &remote(), &HashMap::new(), 30).await
}

fn commits(pulled: &Pulled) -> (Option<&str>, Option<&str>) {
    (pulled.before.as_deref(), pulled.after.as_deref())
}

#[tokio::test]
async fn a_pull_says_which_commits_it_moved_between() {
    let git = MovingGit::default();
    let pulled = pull_in(&git, Path::new("/nowhere/moves")).await;
    assert_eq!(pulled.result, Ok(()));
    assert_eq!(commits(&pulled), (Some("c0"), Some("c1")));
}

#[tokio::test]
async fn a_failed_pull_says_why_and_where_it_left_the_checkout() {
    let git = MovingGit {
        fails: Some("remote unreachable"),
        ..MovingGit::default()
    };
    let pulled = pull_in(&git, Path::new("/nowhere/fails")).await;
    assert_eq!(pulled.result, Err("remote unreachable".to_string()));
    assert_eq!(commits(&pulled), (Some("c0"), Some("c1")));
}

#[tokio::test(start_paused = true)]
async fn a_remote_that_never_answers_ends_at_the_limit() {
    let git = MovingGit {
        takes: Duration::MAX,
        ..MovingGit::default()
    };
    let pulled = pull_in(&git, Path::new("/nowhere/hangs")).await;
    assert_eq!(
        pulled.result,
        Err("git operation timed out after 30s".to_string())
    );
    assert_eq!(commits(&pulled), (Some("c0"), Some("c0")));
}

#[tokio::test]
async fn the_first_pull_is_a_clone() {
    let dir = tempfile::tempdir().unwrap();
    let git = MovingGit::default();
    assert_eq!(pull_in(&git, dir.path()).await.operation, "clone");
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    assert_eq!(pull_in(&git, dir.path()).await.operation, "pull");
}

// A person asks for a pull while the timer's is under way: each one says the
// move IT made, never the other's.
#[tokio::test(start_paused = true)]
async fn pulls_that_overlap_take_turns() {
    let git = MovingGit {
        takes: Duration::from_millis(200),
        ..MovingGit::default()
    };
    let dir = Path::new("/nowhere/overlaps");
    let one = || async {
        let lock = checkout_lock(dir);
        let _writing = lock.write().await;
        pull_in(&git, dir).await
    };
    let (first, second) = tokio::join!(one(), one());
    assert_eq!(commits(&first), (Some("c0"), Some("c1")));
    assert_eq!(commits(&second), (Some("c1"), Some("c2")));
}

#[tokio::test]
async fn each_checkout_has_a_lock_of_its_own() {
    let one = checkout_lock(Path::new("/nowhere/one"));
    let _writing = one.write().await;
    let same = checkout_lock(Path::new("/nowhere/one"));
    assert!(same.try_read().is_err());
    let other = checkout_lock(Path::new("/nowhere/two"));
    assert!(other.try_write().is_ok());
}

#[tokio::test]
async fn a_credential_that_does_not_resolve_is_named() {
    let secrets = MockSecrets::new().with("cred-git", [("token", "t")]);
    let fields = resolve_credential(&secrets, Some("cred-git")).await;
    assert_eq!(fields.unwrap()["token"], "t");
    assert_eq!(
        resolve_credential(&secrets, Some("cred-ghost")).await,
        Err("credential 'cred-ghost': Mock: credential 'cred-ghost' not found".to_string())
    );
}

#[tokio::test]
async fn a_public_repository_needs_no_credential() {
    let fields = resolve_credential(&MockSecrets::new(), None).await;
    assert_eq!(fields, Ok(HashMap::new()));
}
