# Projects

How a service uses the `projects-rs` crate: pulling the git repositories it is configured with, knowing
whether those pulls still work, and keeping the last ones to look at.

- [Depending on the crate](#depending-on-the-crate)
- [One pull](#one-pull)
- [Metrics](#metrics)
- [Health and history](#health-and-history)
- [Answering with them](#answering-with-them)
- [The project item](#the-project-item)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
projects-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.7.0" }
```

It builds on `git-rs`, which clones and pulls, and on `secrets-rs`, which resolves the credential. A
service names both too, for the `GitPort` and the `SecretsPort` it wires together.

---

## One pull

A pull is a few steps, and a service puts its own between them, such as installing what a script needs.

```rust
use projects_rs::{RunRecord, checkout_lock, pull, resolve_credential};

let lock = checkout_lock(&dir);
let _writing = lock.write().await;
let credentials = resolve_credential(&*secrets, project.credential_id()).await?;
let pulled = pull(&*git, &dir, &project.remote(), &credentials, project.timeout_seconds).await;

health.record(&id, RunRecord {
    started_at,
    duration_ms: start.elapsed().as_millis() as u64,
    trigger: origin.trigger,
    by: origin.by,
    error: pulled.result.clone().err(),
    revision_before: pulled.before,
    revision: pulled.after,
    detail: (),
});
```

| Step | What it does |
|---|---|
| `checkout_lock(dir)` | The lock of a checkout: a pull holds it for writing, what reads the files for reading |
| `resolve_credential(secrets, id)` | The fields of the credential, empty for a public repository |
| `pull(git, dir, remote, credentials, timeout_seconds)` | Clones or pulls, and reads the commit before and after |

`pull` does not take the lock itself, because a service often holds it for longer than the pull. Without
it two pulls of one checkout collide in git, and each records the commits that the other one brought.

A service that leaves early with `?`, as above, records nothing. Record the run there too: a credential
that does not resolve is a failed pull like any other.

---

## Metrics

`count_git_request` counts one request to a git server, under the prefix of the service.

```rust
count_git_request("my_service", &id, pulled.operation, pulled.result.is_ok(), pulled.took);
```

| Metric | Labels |
|---|---|
| `<prefix>_git_requests_total` | `project`, `operation`, `outcome` (`success` or `error`) |
| `<prefix>_git_request_duration_seconds` | `project`, `operation` |

`pulled.operation` is `clone` or `pull`. A service that asks git for something else, such as an older
commit, counts it with a name of its own.

---

## Health and history

A `SyncHealthRegistry` keeps, for each id, whether its runs still work and what the last 50 were.

```rust
pub type SyncHealthRegistry = projects_rs::SyncHealthRegistry;

let health = SyncHealthRegistry::new();
health.record("scripts", run);
let now = health.get("scripts");
let runs = health.history("scripts");
```

| Method | What it does |
|---|---|
| `record(id, run)` | One run that ended: it moves the health as its `error` says, and joins the history |
| `record_success(id)`, `record_failure(id, error)` | Only the health, for work with no history |
| `get(id)` | The `SyncHealth`, or `None` while nothing was tried |
| `history(id)` | The runs, newest first |
| `forget(id)` | Starts the health over, as for an item that changed; the runs stay |

- **It is in memory only**, so a restart starts it over
- **A failure keeps the time of the last success**, which tells how long something has been failing
- **An error longer than 2000 bytes is cut** in the history. The health has it whole

It is not only for projects: any work that repeats for an item fits, with a registry for each kind. A
service that keeps more about a run names the type of its `detail`:

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct Brought { pub items: usize }

pub type SyncHealthRegistry = projects_rs::SyncHealthRegistry<Brought>;
pub type RunRecord = projects_rs::RunRecord<Brought>;
```

The alias is worth having without a detail too: Rust does not apply the default of a type parameter to a
bare `SyncHealthRegistry::new()`.

---

## Answering with them

`SyncHealth` serializes as it is, and the OpenAPI document knows it as `SyncHealthInfo`.

```json
{
  "last_attempt_age_seconds": 12,
  "last_success_age_seconds": 7212,
  "last_error": "git operation timed out after 300s",
  "consecutive_failures": 4
}
```

A `RunRecord` does not serialize. What an API shows of a run is the service's to say, since who asked for
it may be for administrators only. `run.trigger.name()` and `run.age_seconds()` give the two values that
are not plain fields.

---

## The project item

A service writes its own project item, and takes from here the defaults of the keys every item has.

```rust
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub git_url: String,
    #[serde(default = "projects_rs::default_branch")]
    pub branch: String,
    #[serde(default = "projects_rs::default_timeout_seconds")]
    pub timeout_seconds: u64,
}
```

There is no shared struct to embed: serde cannot refuse unknown keys in an item that flattens another, and
a key with a typo has to fail the load.
