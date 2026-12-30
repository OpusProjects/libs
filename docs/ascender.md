# Ascender

How a service uses the `ascender-rs` crate: naming an Ascender or AWX controller in its configuration, launching
a job template there, following the job and reading what it printed.

- [Depending on the crate](#depending-on-the-crate)
- [The runner item](#the-runner-item)
- [The client](#the-client)
- [Launching a job](#launching-a-job)
- [When a launch fails](#when-a-launch-fails)
- [Following a job](#following-a-job)
- [The output of a job](#the-output-of-a-job)
- [Testing a service](#testing-a-service)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
ascender-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.8.0" }
```

It builds on `http-rs`, which sends the requests, and on `secrets-rs`, which resolves the credential. A
service names both too, for the `ReqwestSender` and the `SecretsPort` it wires together.

---

## The runner item

A `Runner` is one controller in the configuration, strict like the rest: a typo fails the load.

```yaml
runners:
  - name: ascender-prod
    type: ascender
    url: https://ascender.example.com
    credential: cred-ascender
    tls: {ca_file: /etc/ssl/internal-ca.pem}
```

| Key | Default | What it is |
|---|---|---|
| `type` | required | `ascender`, also for AWX, which has the same API |
| `url` | required | The address of the controller, without `/api` |
| `credential` | required | A credential with a `token`, or with `username` and `password` |
| `tls` | the system's CAs | `ca_file`, `client_credential` or `insecure_skip_verify`, as in `http-rs` |
| `enabled` | `true` | For the service to read: this crate does not look at it |
| `description`, `labels` | none | For the service and its people |

`errors(id)` gives everything that is wrong with the item, such as a login written into the address, and
`credentials()` the names of the credentials it reads, so that the service can check that they exist.

---

## The client

`Ascender` is the client, and `AutomationPort` the trait it implements, which a service codes against.

```rust
use ascender_rs::{Ascender, AutomationPort};

let automation: Arc<dyn AutomationPort> =
    Arc::new(Ascender::new(http, secrets, concat!("my-service/", env!("CARGO_PKG_VERSION"))));
automation.check("ascender-prod", &runner).await?;
```

| Function | What it does |
|---|---|
| `check` | Whether the controller is reachable and accepts the credential |
| `templates` | The job templates that the credential can see, or the ones with a name, 2000 at most |
| `has_host`, `has_group` | Whether an inventory has an enabled host, or a group, of exactly this name |
| `launch` | Starts a job from a template |
| `job` | How a job is now |
| `output` | The end of what a job printed |
| `cancel` | Asks for a job to be stopped |

One client serves every runner. Each request is tried once, with 30 seconds to answer, and resolves the credential
again, so a token that was changed is used at once. The third argument of `new` is the `User-Agent` of the requests.

---

## Launching a job

`launch` takes the template, the limit and the variables, and gives the job that started.

```rust
let launched = automation
    .launch("ascender-prod", &runner, template.id, Some("web01"), &extra_vars)
    .await?;
```

- **`limit`** is the host or the pattern to run on. `None` sends none, and the job runs where the template says
- **An empty limit is refused** before it is sent, because for the controller it means every host
- **`launched.ignored`** names what the controller did not use of the request
- **`launched.url`** is the page of the job in the controller, for a person

A template that does not ask for a limit at launch ignores the one it gets, and runs on its whole inventory. The answer
tells it when the job is already running, so look at `accepts_limit` of the template first.

---

## When a launch fails

The error says whether a job may be running, which decides if launching again is safe.

| `LaunchError` | What it means | When |
|---|---|---|
| `Refused` | Nothing started | The credential was not resolved, the request could not be built, or the answer was below 500 |
| `Unknown` | It may have started | No answer, a 5xx, or an answer that names no job |

A 5xx is `Unknown` because a proxy can give it for a controller that did start the job. A connection that failed is
`Unknown` too, since it is not told apart from an answer that was lost on the way.

---

## Following a job

`job` answers how the job is now, and the service decides how often to ask.

```rust
let state = automation.job("ascender-prod", &runner, launched.job_id).await?;
if state.finished && !state.ok {
    tracing::warn!(status = %state.status, "the job failed");
}
```

A job has finished when it is `successful`, `failed`, `error` or `canceled`, and only the first one is `ok`. `cancel`
returns before the job ends: ask `job` until it has finished.

---

## The output of a job

`output` gives the end of what the job printed, as plain text and with a size that the caller chooses.

```rust
let end = automation.output("ascender-prod", &runner, launched.job_id, 16 * 1024).await?;
```

The size is in bytes, and a character that would be cut in two is left out. It can be asked for while the job runs.

The whole output is read to find its end, and `http-rs` keeps 1 MiB of an answer. A longer output is an error, never a
piece from the middle. A controller has a limit of its own, also 1 MiB unless it was changed. Above it, the text
that comes back is one sentence, in which the controller says that the output is too large to show.

What a job prints can have secrets in it. Hide them before it is shown or stored.

---

## Testing a service

A service that codes against `AutomationPort` puts a double in its place, and needs no controller in its tests.

Its functions return boxed futures, so that the trait works as `dyn AutomationPort`: a double answers with
`Box::pin(async { Ok(...) })`. A test that should also go through the requests can keep `Ascender` and give it a double of
the `HttpSenderPort` of `http-rs`, which sees each request whole and answers it.
