# Development

How the workspace is laid out, what CI checks, how the tests work, and how a service depends on
these crates, including building it against a local copy before anything is released.

- [Layout](#layout)
- [CI gates](#ci-gates)
- [How a service depends on the crates](#how-a-service-depends-on-the-crates)
- [Working on a service against a local copy](#working-on-a-service-against-a-local-copy)
- [Where new code goes](#where-new-code-goes)
- [Tests and coverage](#tests-and-coverage)

---

## Layout

One Cargo workspace with every crate in it, sharing one version and one `Cargo.lock`.

```
Cargo.toml                    # the workspace: members, shared version, shared dependency versions
crates/
├── secrets-rs/src/           # credential, port, env, vault, cache, reloadable, chain, delivery, mock
├── auth-rs/src/              # directory, ldap_directory, ldap, login, http/ (auth, session)
├── web-rs/src/               # router, error, audit, credentials, ui_assets, spec, site, pages, login, url
├── config-rs/src/            # yaml, files, items, errors, store, reload, keys, api, handlers
├── git-rs/src/               # port, cli, redact
├── http-rs/src/              # spec, template, engine, port, client
├── webhooks-rs/src/          # webhook, topic, message, dispatcher, delivery, listing
├── logs-rs/src/              # one file: the format and the start of the log
├── connectors-rs/src/        # script, venv, environment, redact
├── projects-rs/src/          # checkout, health, defaults
├── metrics-rs/src/           # recorder, requests, process, access
├── ssh-rs/src/               # connect, known_hosts, run, script, job, windows
├── cron-rs/src/              # one file: the expression, its next times, the time zones
├── rrule-rs/src/             # one file: the rule, its start, its next times, the dates left out
├── redact-rs/src/            # redactor, automaton, address
├── postgres-rs/src/          # config, connect, instance, error
└── ascender-rs/src/          # runner, port, client
docs/                         # this documentation, one page per crate
release-please-config.json    # release-please: version files, changelog sections
.release-please-manifest.json # the last released version
```

`config-rs` depends on `web-rs` (its errors and audit events) and on `auth-rs` (who a caller is, the
API keys a reload swaps), `web-rs` on `auth-rs` and `secrets-rs` (the credentials it lists), and
`auth-rs` on `secrets-rs` (the LDAP bind credential), never the reverse. `http-rs` depends on
`secrets-rs` too, for the credentials a request reads, and `webhooks-rs` and `ascender-rs` on both.
`projects-rs` depends on `git-rs` and `secrets-rs`, and `metrics-rs` on `auth-rs` (who may read the
page). `git-rs`, `logs-rs`, `connectors-rs`, `ssh-rs`, `cron-rs`, `rrule-rs`, `redact-rs` and
`postgres-rs` depend on none of them. A service that only needs secrets, git, the log or scripts
depends on that crate alone.

---

## CI gates

`.github/workflows/build.yaml` runs these on every pull request; `test`, `audit` and `deny` are required.

| Job | What it checks |
|---|---|
| `test` | `cargo fmt --check`, clippy with warnings as errors, a check under the MSRV, tests with 100% line coverage |
| `audit` | `cargo audit`: no RUSTSEC advisory in `Cargo.lock` (also nightly, on `main`) |
| `deny` | `cargo deny check`: licenses, sources and advisories, per `deny.toml` (also nightly) |

The MSRV is `rust-version` in `Cargo.toml`, the same as the services': a language feature newer
than their pinned toolchain must fail here, not in their builds.

---

## How a service depends on the crates

A service names a release tag of this repository in its `Cargo.toml`, one line per crate it uses.

```toml
secrets-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
auth-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
web-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
config-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
git-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
http-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
webhooks-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
logs-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
connectors-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
projects-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
metrics-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
ssh-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
cron-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
rrule-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
redact-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
postgres-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
ascender-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.9.0" }
```

Every line names the same tag: the crates are released together, and two releases of a crate are two
sets of types that do not fit each other. A service that runs cargo-deny allows this one git source
(`[sources] allow-git`).

---

## Working on a service against a local copy

A change here is a change in every service that pins it, so build one against it before it is merged.

With this repository checked out next to the service, add a `[patch]` section to the service's
`Cargo.toml` **without committing it**, with the crates that the change touches:

```toml
[patch."https://github.com/OpusProjects/libs"]
secrets-rs = { path = "../libs/crates/secrets-rs" }
auth-rs = { path = "../libs/crates/auth-rs" }
web-rs = { path = "../libs/crates/web-rs" }
config-rs = { path = "../libs/crates/config-rs" }
git-rs = { path = "../libs/crates/git-rs" }
http-rs = { path = "../libs/crates/http-rs" }
webhooks-rs = { path = "../libs/crates/webhooks-rs" }
logs-rs = { path = "../libs/crates/logs-rs" }
connectors-rs = { path = "../libs/crates/connectors-rs" }
projects-rs = { path = "../libs/crates/projects-rs" }
metrics-rs = { path = "../libs/crates/metrics-rs" }
ssh-rs = { path = "../libs/crates/ssh-rs" }
cron-rs = { path = "../libs/crates/cron-rs" }
rrule-rs = { path = "../libs/crates/rrule-rs" }
redact-rs = { path = "../libs/crates/redact-rs" }
postgres-rs = { path = "../libs/crates/postgres-rs" }
ascender-rs = { path = "../libs/crates/ascender-rs" }
```

Then run the service's own gates (`cargo clippy --all-targets -- -D warnings` and `cargo test`):
its tests are what prove a change here did not alter what the service does. Remove the section
before committing anything in the service.

---

## Where new code goes

New code goes in the crate whose job it is, with its tests beside it.

- **A new secrets backend:** a `SecretsPort` adapter in `secrets-rs`, and a route to it in
  `chain.rs`. The YAML fields it adds belong on `Credential`, strict like the rest.
- **A new way to sign in:** a `DirectoryPort` adapter, or a new use case beside `login.rs`, in
  `auth-rs`; a new way to authenticate a request belongs in its `http` module.
- **How any route answers on the web:** `web-rs`. What a service's routes do stays in the service.
- **Anything about the configuration folder:** `config-rs`. The sections, their items and the checks
  between them stay in the service.
- **Something git can do with a checkout:** an operation of `GitPort` in `git-rs`.
- **A new way to authenticate, sign or carry a request:** `http-rs`. What a request is about stays in
  the service, as the roots its templates may name.
- **How a webhook is described, queued or listed:** `webhooks-rs`. Which events exist, and when one
  happens, stays in the service, behind the `Topic` trait.
- **How a script is run:** `connectors-rs`. What its answer means stays in the service.
- **How a project is pulled, and what is remembered of it:** `projects-rs`. When to pull, and what follows,
  stays in the service.
- **What every service measures of itself:** `metrics-rs`. The numbers of what it does stay in the service.
- **How something runs on another host:** `ssh-rs`. What to run, where and when stays in the service.
- **How a cron expression is read, and when it runs next:** `cron-rs`. Waiting for that time, and what
  runs then, stays in the service.
- **How a recurrence rule is read, and when it runs next:** `rrule-rs`. Waiting for that time, and what
  runs then, stays in the service.
- **How a secret is hidden in what is printed:** `redact-rs`. Which values are secret stays with who knows them.
- **How a service reaches its database, and works there alone:** `postgres-rs`. Its tables stay in the service.
- **How a job of Ascender or AWX is launched and followed:** `ascender-rs`. Which one, and when, stays in the service.
- **How the log is written:** `logs-rs`. What is logged, and when, stays where it happens.
- **Something new that two services need:** a crate of its own under `crates/`, with a page in `docs/`.
- **Anything one service needs and the others do not:** in that service, not here.

Every new line comes with the test that runs it; see [Tests and coverage](#tests-and-coverage).

---

## Tests and coverage

Every line of the crates runs in a test, and the `test` check fails a pull request that changes that.

| Where | What goes there |
|---|---|
| `#[cfg(test)] mod tests` at the bottom of a file in `src/` | Unit tests of that file, including its private functions |
| `secrets-rs/tests/vault_test.rs` | The Vault adapter against a fake Vault: a few axum routes on `127.0.0.1` |
| `auth-rs/tests/ldap_directory_test.rs` | The LDAP adapter against a fake directory that speaks just enough LDAP |
| `web-rs/tests/` | A real router over a temporary UI build, an OpenAPI document and a log subscriber |
| `config-rs/tests/` | Real configuration directories, and a small service that mounts the seven routes |
| `git-rs/tests/cli_test.rs` | `CliGit` against real repositories in temporary directories, over `file://` |
| `git-rs/tests/no_git_test.rs`, `no_tar_test.rs` | What every operation answers without `git`, or without `tar`, on `PATH` |
| `http-rs/tests/send_test.rs` | A request from its YAML to a real server on `127.0.0.1`, with a job to wait for |
| `webhooks-rs/tests/` | A small service's events through the dispatcher, on tokio's virtual time, and its metrics |
| `logs-rs/tests/` | The lines of each format read back, and `init` in a process of its own |
| `connectors-rs/tests/` | Real shell scripts: what they see, what they print, and how they are stopped |
| `projects-rs/tests/` | Pulls that overlap, hang or fail, with a git that is told what to do, and their metrics |
| `metrics-rs/tests/` | A small service that counts its requests, and the page that a scraper reads |
| `ssh-rs/tests/` | A real SSH server inside the test that runs what it is sent: sessions, jobs and their ends |
| `cron-rs/src/lib.rs` | Expressions, right and wrong, and their times on the days the clocks change in Madrid |
| `rrule-rs/src/lib.rs` | The examples of the RFC with the dates it lists, clock changes in Madrid, rules without a time |
| `redact-rs/tests/redact_test.rs` | Texts and streams with random splits, against a slow search that is easy to believe |
| `postgres-rs/tests/` | A real PostgreSQL, and servers that are starting, have no TLS, never answer or go silent |
| `ascender-rs/tests/` | The client over real HTTP, against a small controller that answers what each test says |

The suite needs `git`, `pgrep`, `timeout`, a `python3` with `venv` and a PostgreSQL, and no
directory, Vault, SSH server or network. The two `no_*` files are their own test binaries because
each changes `PATH` for the whole process. Test code under `tests/` is not counted by `cargo
llvm-cov`, which is why the fakes and helpers live there.

```bash
cargo llvm-cov --workspace --all-features --summary-only    # the number CI checks (lines: 100%)
cargo llvm-cov --workspace --all-features --html --open     # which lines a change left uncovered
```

Two habits keep the number honest. A value logged as a field is computed into a local first
(`let groups = user.member_of.len(); tracing::warn!(groups, ...)`), because `tracing` expands a field
expression twice and one copy only runs without a subscriber. And a failure that cannot happen with
the dependencies as configured is an `expect` naming why, not an error path no test can reach.

The tests of `postgres-rs` make databases of their own in the server that `POSTGRES_TEST_URL` names, and leave them
there: give them a throwaway one. In CI it is a service of the `test` job. Without the variable they fail and say this:

```bash
docker run --rm -d --name libs-postgres -e POSTGRES_PASSWORD=test -p 127.0.0.1:5433:5432 postgres:18
export POSTGRES_TEST_URL=postgres://postgres:test@127.0.0.1:5433/postgres

cargo test --workspace --all-features --exclude postgres-rs       # everything else, without a PostgreSQL
```
