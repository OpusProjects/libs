# Libs

[![libs CI](https://github.com/OpusProjects/libs/actions/workflows/build.yaml/badge.svg)](https://github.com/OpusProjects/libs/actions/workflows/build.yaml)
[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-edition%202024-orange.svg?logo=rust)](https://www.rust-lang.org/)

The libraries our web services share, written in Rust.

Libs holds what several services need and none should own: reading a credential, signing a person
in, answering on the web, looking after a configuration folder, keeping a git checkout up to date,
sending an HTTP request, telling other systems what happened, writing the log, running scripts,
knowing how each pull went, counting requests, running jobs on other hosts, telling when a cron
expression or a recurrence rule runs next, hiding secrets in what is printed, getting a database
ready, and launching automation jobs. A fix lands in every service that uses it at once instead of
being copied from one to the next.

The crates live in one workspace and are released together under one tag. A service depends on the
ones it needs, and compiles nothing of the others.

| Crate | What it does |
|---|---|
| `secrets-rs` | Resolves credentials from environment variables, JSON files or HashiCorp Vault |
| `auth-rs` | Signs people in with a directory account or an API key, and keeps them signed in |
| `web-rs` | The web layer of a REST API: errors, audit events, the UI, browsable pages, the sign-in form |
| `config-rs` | The configuration folder: reads it strictly, writes it safely, reloads it and serves it |
| `git-rs` | Keeps a local checkout of a repository up to date and reads from it |
| `http-rs` | Describes an HTTP request in YAML, checks it when the configuration loads, and sends it |
| `webhooks-rs` | Tells other systems what happened: events, message templates, a queue and its history |
| `logs-rs` | Starts the log of a service: text for people, or JSON for a log collector |
| `connectors-rs` | Runs the scripts that connect a service to a system, with limits and no leaks |
| `projects-rs` | Pulls the git projects of a service one at a time, and remembers how each pull went |
| `metrics-rs` | Counts and times the requests of a service, and answers `/metrics` for Prometheus |
| `ssh-rs` | Runs commands and scripts on other hosts over SSH, with limits that hold on the host |
| `cron-rs` | Reads cron expressions, checks them when the configuration loads, and finds their next times |
| `rrule-rs` | Reads recurrence rules (RFC 5545), checks them when the configuration loads, and finds their next times |
| `redact-rs` | Hides secret values in a text, and in output that arrives in pieces |
| `postgres-rs` | Connects a service to its PostgreSQL, checked and migrated, and lets one instance work |
| `ascender-rs` | Launches the job templates of Ascender or AWX, follows the jobs and reads their output |

---

## ✨ Features

- **One credential model**: env vars, a JSON file or Vault KV v2, chosen per credential
- **Native Vault**: token or Kubernetes auth, several Vaults side by side, each with its own cache
- **LDAP / Active Directory sign-in**: search-then-bind, StartTLS or LDAPS, a private CA
- **Login throttle**: per-account failure limit, equal timing for wrong users and passwords
- **API keys and browser sessions**: constant-time checks, revocation, CSRF on every write
- **One error shape**: every failure is a status and `{"error": "..."}`, never an empty body
- **Audit events**: who did what to which resource and how it ended, under the `audit` target
- **The web UI on the API's address**: served behind sign-in, with an API miss never the app
- **One router for every service**: request ids, access logs, CORS, compression and limits, in one order
- **Strict configuration**: a typo fails the load, and one run reports every problem with its file
- **Config over HTTP**: read, write, validate and reload the configuration directory, admin-only
- **Browsable API**: a browser gets a page for any JSON route, with help, links and actions
- **Git checkouts**: clone or pull in one call, what a pull brought, and folders at older commits
- **Credentials off the command line**: tokens, passwords and keys never in a process's arguments
- **HTTP requests in YAML**: templates, OAuth 2.0 or a login call, HMAC signatures, mutual TLS
- **Sends that survive**: retries with backoff, `Retry-After`, rate limits, following a started job
- **Webhooks**: each service brings its events; the queue, retries and send history are shared
- **Logs a collector can read**: `LOG_FORMAT=json` writes one flat JSON object per line, for Loki and others
- **Scripts in any language**: a clean environment, a time limit, and errors without secrets
- **Pulls you can explain**: who started each one, how it ended, which commits, the last 50 kept
- **Metrics for Prometheus**: requests by route, the memory and CPU of the process, open or behind a key
- **Jobs over SSH**: checked host keys, jump hosts, `sudo`, time limits and stopping, on Linux and Windows
- **Cron schedules**: a wrong one fails the load, in UTC or a time zone, with clock changes defined
- **Recurrence rules**: every other week, the last working day, ten times; checked at load
- **Secrets out of the output**: values hidden also when they are split over several pieces of it
- **A database that is ready**: waits for it, checks its version, migrates it, one instance at work
- **Jobs on Ascender and AWX**: launch, follow, read and stop, and know if a failed launch may have started
- **Pinned by tag**: a service depends on a `vX.Y.Z` tag of this repository, never on `main`

---

## 📚 Documentation

| Document | What it covers |
|---|---|
| [Secrets](docs/secrets.md) | `secrets-rs`: credentials, the backends, `build_chain` and caching |
| [Auth](docs/auth.md) | `auth-rs`: LDAP, access rules, the login, API keys, sessions |
| [Web](docs/web.md) | `web-rs`: errors, audit events, the router, the web UI, route help, pages, the sign-in form |
| [Config](docs/config.md) | `config-rs`: the folder, loading it, YAML, what a reload changed, the configuration API |
| [Git](docs/git.md) | `git-rs`: `GitPort`, `CliGit`, credentials, each operation, redacting addresses |
| [HTTP](docs/http.md) | `http-rs`: the request in YAML, authentication, signatures, retries, templates |
| [Webhooks](docs/webhooks.md) | `webhooks-rs`: the webhook in YAML, a service's events, the dispatcher, the listing |
| [Logs](docs/logs.md) | `logs-rs`: starting the log, its variables, text and JSON, sending it to Loki |
| [Connectors](docs/connectors.md) | `connectors-rs`: running a script, what it sees, its limits, errors and paths |
| [Projects](docs/projects.md) | `projects-rs`: one pull of a checkout, its lock, the health and the history |
| [Metrics](docs/metrics.md) | `metrics-rs`: the recorder, the requests, the process, who may read `/metrics` |
| [SSH](docs/ssh.md) | `ssh-rs`: signing in, host keys, commands, jobs with a time limit, and stopping them |
| [Cron](docs/cron.md) | `cron-rs`: the expressions, their next times, time zones, clock changes |
| [Rrule](docs/rrule.md) | `rrule-rs`: the rules, their start, their next times, dates left out, clock changes |
| [Redact](docs/redact.md) | `redact-rs`: hiding values in a text or a stream, which ones, addresses with a login |
| [PostgreSQL](docs/postgres.md) | `postgres-rs`: the database section, connecting, migrations, a single instance |
| [Ascender](docs/ascender.md) | `ascender-rs`: the runner item, launching a job, its errors, its state and output |
| [Development](docs/development.md) | The workspace, the CI gates, the tests, and using a local copy in a service |
| [Releasing](docs/releasing.md) | How release-please cuts a version, and how a service moves to it |

---

## 🤝 Contributing

Contributions are welcome: [CONTRIBUTING.md](CONTRIBUTING.md) covers the PR workflow, commit style, CI gates and design rules.

Security issues: see [SECURITY.md](SECURITY.md) for private reporting.

---

## 👥 Authors

- [Fernando Roca](https://github.com/fernandorocagonzalez)
- [Blai Peidro](https://github.com/blaipr)

---

## ⚖️ License

[Apache 2.0](LICENSE)
