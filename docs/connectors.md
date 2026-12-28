# Connectors

How a service uses the `connectors-rs` crate: running the scripts people write to connect it to a
system, what those scripts see, what comes back when one fails, and the Python packages they need.

- [Depending on the crate](#depending-on-the-crate)
- [Running a script](#running-a-script)
- [What a script sees](#what-a-script-sees)
- [Limits and stopping](#limits-and-stopping)
- [Errors](#errors)
- [Scripts from a repository](#scripts-from-a-repository)
- [Python virtual environments](#python-virtual-environments)
- [A runner of your own](#a-runner-of-your-own)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
connectors-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.7.0" }
```

It runs on Unix only, and starts whatever the scripts are written in: that has to be installed. Building
virtual environments needs `python3` with its `venv` module (a package of its own on Debian and Ubuntu).

---

## Running a script

A service describes one run with `Script`, and gets the bytes it printed.

```rust
use connectors_rs::Script;

let output = Script::new("python3")
    .arg("/srv/scripts/inventory.py")
    .json("SOURCE_CONFIG", &settings)
    .credentials(&credentials)
    .timeout(Duration::from_secs(60))
    .run()
    .await?;
let answer: Answer = serde_json::from_slice(&output.stdout)?;
```

| Method | What it sets |
|---|---|
| `new(program)` | What is started: the script itself, or its interpreter |
| `arg`, `args` | The arguments, which no shell reads |
| `directory` | Where it runs; left out, where the service does |
| `venv` | The folder of a Python virtual environment, put first on `PATH` |
| `variable`, `json` | One more environment variable, as text or as JSON |
| `credentials` | A map of field names to values, each as `CREDENTIAL_<FIELD>` |
| `input` | What it can read from its standard input; left out, that is `/dev/null` |
| `timeout` | How long it may take (300 seconds); `Duration::MAX` for no limit |
| `max_output` | How many bytes it may print (64 MiB); `usize::MAX` for no limit |
| `whole_stderr` | Keeps all it writes to its standard error, and not only the end |

What the answer means is the service's business: the crate does not read it. Settings that can grow go
through `input`, since Linux takes no variable longer than 128 KiB.

---

## What a script sees

The environment is empty except for what the service sets and a short list of its own variables.

| Variables | Why |
|---|---|
| `PATH`, `HOME`, `TMPDIR` | To find programs, their settings, and a place for temporary files |
| `LANG`, `LC_ALL`, `TZ` | Language and time zone |
| `PYTHONPATH` | Libraries that several scripts share |
| `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY`, also in lowercase | To reach a system through a proxy |
| `SSL_CERT_FILE`, `SSL_CERT_DIR`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE` | A private CA |

The API keys of the service and the credentials of other scripts are not in it. This is no sandbox: a
script runs as the same user as the service and can read the files that user can.

---

## Limits and stopping

A script that takes too long or prints too much is stopped, together with everything it started.

- **Each script has a process group of its own**, and the whole group gets `SIGKILL`
- **Dropping the future of `run` stops it too**, so a service that shuts down leaves nothing behind, and
  one that has a timeout around several steps can set `Duration::MAX` here
- **Input, output and errors move at the same time**, so a long text never blocks a script
- **A file that is still being written** (`text file busy`) is tried again for a moment

---

## Errors

`run` fails with a `ScriptError`: what happened, and the end of what the script wrote to its standard error.

| `Failure` | When |
|---|---|
| `Start { program, why }` | It never ran: no such program, or no permission |
| `Exit(code)` | It ended with another code than 0; `None` when a signal ended it |
| `Timeout(limit)` | It was stopped after its time |
| `TooLong(limit)` | It was stopped after printing too much |

The text of the error ends with the last line of the standard error, where Python writes what went wrong.
At most 4 KiB of it are kept, without the line break at its end. A service that shows the whole text asks
for it with `whole_stderr`: then nothing is cut off, and nothing limits how much memory it takes.

The values of the credentials are replaced by `***` in it, also line by line for a key. Values shorter
than four characters, and those the script encoded first, are not found. `redact_values` does the same for
any other text. A field that is no secret, such as a user name, is hidden as well: one that should stay
readable is given with `variable` instead.

---

## Scripts from a repository

`find` turns the path someone wrote in a configuration into a file inside a checkout, or says why it can't.

```rust
let script = connectors_rs::find(&checkout, "centreon/centreon.py")?;
```

A path that leaves the repository is refused, also through a link, and so is one that names no file. Give
the script its own copy of the commit when the checkout can be pulled while it runs.

---

## Python virtual environments

A project whose scripts need packages has a `requirements.txt`, and `VenvPort` keeps an environment for it.

```rust
use std::sync::Arc;
use connectors_rs::{PyVenv, VenvOutcome, VenvPort, venv};

let venvs: Arc<dyn VenvPort> = Arc::new(PyVenv::new());
// After every pull of the project
if venvs.ensure(&projects_dir, "inventory").await? == VenvOutcome::Installed {
    tracing::info!("packages installed");
}
// The folder that goes first on PATH, once there is one
let bin: Option<String> = venv::bin_dir(&projects_dir, "inventory");
```

The checkout is `<projects_dir>/<project>` and its environment `<projects_dir>/.venvs/<project>`: outside the
checkout, since a pull that resets it would wipe the environment too. `Script::venv` takes that folder, the
parent of what `bin_dir` answers.

| `VenvOutcome` | When |
|---|---|
| `Installed` | The packages were installed, in a new environment or in the one there was |
| `Unchanged` | `requirements.txt` is as it was at the last install, so nothing ran |
| `NoRequirements` | The checkout has no `requirements.txt`, so there is nothing to build |

- **An install that failed is tried again** the next time, and its `VenvError` has what pip wrote
- **It has no time limit of its own**: put a timeout around `ensure`, which stops pip when it is dropped
- **pip runs with the whole environment of the service**, unlike a script, so `PIP_INDEX_URL` works
- **A package that is no longer listed stays installed**: pip adds and changes, and removes nothing

In tests, `MockVenv` builds nothing. `MockVenv::new()` answers `Installed`, `MockVenv::failing(message)` an
error, and `calls()` says how often it was asked.

---

## A runner of your own

A service that follows a script in another way, for example with both outputs in one text, uses the parts.

```rust
use connectors_rs::{environment, spawn};

let mut command = environment::clean(Path::new("/srv/scripts/deploy.sh"));
environment::activate(&mut command, &venv);
let child = spawn(command.stdout(Stdio::piped())).await?;
```

| Function | What it does |
|---|---|
| `environment::clean(program)` | A command that sees only what a script sees, without the service's own |
| `environment::activate(command, venv)` | Puts a virtual environment first on its `PATH` |
| `spawn(command)` | Starts it, and tries again for a moment while the file is being written |

Limits, stopping and hiding credentials are then the service's own work.
