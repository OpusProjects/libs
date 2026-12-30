# SSH

How a service uses the `ssh-rs` crate: signing in to other hosts with their keys checked, running commands
and scripts there, limiting their time, and stopping them.

- [Depending on the crate](#depending-on-the-crate)
- [Signing in](#signing-in)
- [Host keys](#host-keys)
- [Jump hosts and several addresses](#jump-hosts-and-several-addresses)
- [One command](#one-command)
- [A streamed script](#a-streamed-script)
- [Jobs](#jobs)
- [How a job ends](#how-a-job-ends)
- [Stopping a job](#stopping-a-job)
- [What a host needs](#what-a-host-needs)
- [Windows](#windows)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
ssh-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.8.0" }
```

It speaks SSH itself, with `russh`: no `ssh` program is needed, neither for the service nor for its image.

---

## Signing in

An `Endpoint` says where the host is, who signs in, and how its key is checked.

```rust
use ssh_rs::{Endpoint, HostKeys, KnownHosts, Login, Secret, Session, read_key};

let endpoint = Endpoint {
    address: "web01.example.com".into(),
    port: 22,
    login: Login { user: "ops".into(), secret: Secret::Key(read_key(&key, None)?) },
    host_keys: HostKeys::Known(Arc::new(KnownHosts::parse(&known_hosts))),
    legacy_algorithms: false,
    keepalive: Some(Duration::from_secs(15)),
};
let session = Session::connect(&endpoint, None).await?;
```

- **A key or a password**: `read_key` reads OpenSSH and PEM keys, with their passphrase if they have one
- **`connect` has no time limit**: put `tokio::time::timeout` around it. Dropping it gives up
- **`keepalive`** notices a connection that was cut without a word, after three questions without an answer
- **`legacy_algorithms`** also offers SHA-1, always last, for servers of the OpenSSH 5 era

| `ConnectError` | When |
|---|---|
| `Unreachable` | Nothing answered there, or it was no SSH server |
| `HostKey` | The key is not the recorded one, or none is recorded. Nothing was signed or sent |
| `Login` | The host answered and did not let us in |

---

## Host keys

There is no default: whoever connects chooses to check the host or to trust anybody.

`HostKeys::Known` checks against a `known_hosts` file, as `ssh-keyscan` writes it. Plain names, `[host]:port` for
ports other than 22, and hashed names are read. Lines marked `@cert-authority` or `@revoked` are not, so a host that
is only there is refused, and so is a host that offers a certificate.

`HostKeys::AcceptAny` trusts whoever answers. It is for a service that has always done so and warns about it, not for
one that sends a password or runs something that matters.

---

## Jump hosts and several addresses

A host behind another is reached through it, and a host with several addresses is tried at each.

```rust
let session = Session::connect(&endpoint, Some(&jump)).await?;
let session = Session::connect_first(&endpoint, &addresses, None, Duration::from_secs(10)).await?;
```

The jump host is an `Endpoint` like any other, with its own login and its own key check. The errors that are its own
start with `Jump host:`.

`connect_first` goes on to the next address only when nothing answered at one. A refused key or login is the answer of
the host. The commands come after it, so no address is ever tried once something was sent to run.

---

## One command

`start` sends a command line, which the login shell of the account reads, and hands back what it prints.

```rust
let running = session.start("uname -r", None).await?;
let finished = running.finish(64 * 1024).await;
```

`finish` keeps the last bytes of each output. `next` gives the pieces one by one instead, the last one being its end:

| `End` | Meaning |
|---|---|
| `Code(n)` | It ended with this code |
| `Signal(name)` | A signal ended it |
| `Refused` | The host runs no commands for this account. Nothing ran |
| `NoStatus` | It ended and the host didn't say how, as some old servers do |
| `Lost` | The connection was lost. **It may still be running** |

An error of `start` itself (`NotSent`) means that nothing ran.

---

## A streamed script

`stream_command` gives the command line that runs a script sent over the input, so nothing is copied to the host first.

```rust
let line = stream_command("my-service", &script, &args)?;
let running = session.start(&line, Some(script)).await?;
```

The host writes it to a private temporary file, checks that all of it arrived, runs it with the program its `#!` line
names, and removes it. Nothing limits its time: a session that is closed leaves it running. Use a job for that.

---

## Jobs

A job is a script with a time limit that holds on the host itself, and that can be stopped from anywhere.

```rust
use ssh_rs::{Job, JobId, Platform};

let job = Job {
    id: JobId::random(),
    platform: Platform::Unix,
    script,
    args: vec!["--all".into()],
    variables: BTreeMap::from([("TOKEN".into(), token)]),
    sudo: Some("root".into()),
    limit: Duration::from_secs(300),
    grace: Duration::from_secs(10),
};
let end = session.run_job(&job, |stream, data| keep(stream, data)).await?;
```

- **`id`** names one run and is never used again. Store it before the job starts, to be able to stop it later
- **`args`** are seen by anybody who lists the processes of the host. No secrets there
- **`variables`** travel over the input of the session, in no command line. That is the place for a secret
- **`sudo`** runs all of it as another user with `sudo -n`, which must ask for no password
- **`limit`** and **`grace`**: when the time is up everything the script started is told to end, and killed after the grace
- **`errors`** says what is wrong with a job before any host is reached

What the script prints is given out as it comes. Hiding secrets in it is the job of the service.

---

## How a job ends

`run_job` says for certain whether the script started, or says that it can't tell.

| Answer | Meaning |
|---|---|
| `Err(NotSent)` | Nothing ran: the job can't work, or the session was already gone |
| `JobEnd::NotStarted(why)` | Nothing ran: no `timeout` on the host, `sudo` asked for a password… |
| `JobEnd::Code { code, timed_out, stopped }` | It ran and ended, and whether its time was up or somebody stopped it |
| `JobEnd::Unknown(why)` | The connection was lost or the host stopped answering. **It may still be running** |

After `Unknown`, starting it again could run it twice. It is over, at the latest, once its limit and its grace have
gone by, since the limit holds on the host with or without the session.

Something that the script leaves in the background after a normal end is not touched: a script may start a service.

---

## Stopping a job

`stop_job` works from any session to the same host, also after the service that started the job was restarted.

```rust
let stopped = session.stop_job(&id, Platform::Unix, Some("root"), grace).await?;
```

It asks the job to end, kills it after the grace, and answers `true`. `false` means that there is no such job there
now. It needs the same user and the same `sudo` as the job. The `run_job` that waits for it gets `stopped: true`.

---

## What a host needs

Any system with a POSIX `sh` and a `timeout` command that has `-k`, checked before the script starts.

| System | Works |
|---|---|
| Linux with GNU coreutils | Yes. Tried on Debian 13 and AlmaLinux 9 |
| Alpine and other BusyBox systems | Yes. Tried on Alpine 3 |
| macOS, BSD | With GNU `timeout` installed under that name |
| AIX and others without `timeout` | No: the job is refused with the reason, since nothing could stop it |

While it runs, the job has a private folder `ssh-job.<id>` in `$TMPDIR` or `/tmp`. It is removed at the end.

---

## Windows

A host with the OpenSSH server and PowerShell 5.1 or newer runs the same jobs, with `Platform::Windows`.

- **The script is always PowerShell**, and it gets its arguments as `$args` or by its own `param`
- **There is no `sudo`**: it runs as the account that signs in
- **There is no gentle way to end it**: when its time is up, or somebody stops it, it is killed with what it started

It was tried with PowerShell 7 on Linux, and not yet on a real Windows host.
