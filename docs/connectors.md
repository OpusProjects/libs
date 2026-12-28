# Connectors

How a service uses the `connectors-rs` crate: running the scripts people write to connect it to a
system, what those scripts see, and what comes back when one fails.

- [Depending on the crate](#depending-on-the-crate)
- [Running a script](#running-a-script)
- [What a script sees](#what-a-script-sees)
- [Limits and stopping](#limits-and-stopping)
- [Errors](#errors)
- [Scripts from a repository](#scripts-from-a-repository)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
connectors-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.7.0" }
```

It runs on Unix only, and starts whatever the scripts are written in: that has to be installed.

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
| `input` | What it can read from its standard input |
| `timeout` | How long it may take (300 seconds) |
| `max_output` | How many bytes it may print (64 MiB) |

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
- **Dropping the future of `run` stops it too**, so a service that shuts down leaves nothing behind
- **Input, output and errors move at the same time**, so a long text never blocks a script
- **A file that is still being written** (`text file busy`) is tried again for a moment

---

## Errors

`run` fails with a `ScriptError`: what happened, and the end of what the script wrote to its standard error.

| `Failure` | When |
|---|---|
| `Start(why)` | It never ran: no such program, or no permission |
| `Exit(code)` | It ended with another code than 0; `None` when a signal ended it |
| `Timeout(limit)` | It was stopped after its time |
| `TooLong(limit)` | It was stopped after printing too much |

The text of the error ends with the last line of the standard error, where Python writes what went wrong.
At most 4 KiB of it are kept.

The values of the credentials are replaced by `***` in it, also line by line for a key. Values shorter
than four characters, and those the script encoded first, are not found. `redact_values` does the same for
any other text.

---

## Scripts from a repository

`find` turns the path someone wrote in a configuration into a file inside a checkout, or says why it can't.

```rust
let script = connectors_rs::find(&checkout, "centreon/centreon.py")?;
```

A path that leaves the repository is refused, also through a link, and so is one that names no file. Give
the script its own copy of the commit when the checkout can be pulled while it runs.
