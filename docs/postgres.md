# PostgreSQL

How a service uses the `postgres-rs` crate: the database section of its configuration, a connection that is
checked before anything uses it, and a lock so that only one instance of the service works at a time.

- [Depending on the crate](#depending-on-the-crate)
- [The database section](#the-database-section)
- [Connecting](#connecting)
- [When there is no database](#when-there-is-no-database)
- [A single instance](#a-single-instance)
- [What the lock needs](#what-the-lock-needs)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, never a branch.

```toml
postgres-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.8.0" }
sqlx = { version = "0.9", default-features = false, features = ["macros", "migrate", "postgres", "runtime-tokio"] }
```

It names `sqlx` too, for its own queries and migrations, in the same version as this crate: the pool and the
migrations go from one to the other. TLS comes with this crate, with rustls and the certificates of the system.

---

## The database section

`DatabaseConfig` is the `database` section of a configuration, strict like the rest: a typo fails the load.

```yaml
database:
  host: db.example.com
  name: my_service
  credential: cred-db
```

| Key | Default | What it is |
|---|---|---|
| `host`, `name` | required | Where the server is, and the database in it |
| `port` | `5432` | The port of the server |
| `credential` | required | A credential with `username` and `password` |
| `tls` | `verify-full` | `verify-full`, `verify-ca`, `require` (encrypted, by whoever answers) or `disable` |
| `ca_file` | none | A PEM bundle of the CA that signed the certificate, trusted beside the system's |
| `max_connections` | `10` | The size of the pool |
| `wait_seconds` | `30` | How long the start waits for a database that is starting too |

`errors()` gives everything that is wrong with the section: an empty `host` or `name`, no connections at all, and a
`ca_file` with a `tls` that does not look at the certificate. That the credential exists is for the service to check.

---

## Connecting

`options` puts the section and the credential together, and `connect` gives a pool that is ready to use.

```rust
use postgres_rs::{OLDEST_SUPPORTED, connect, options};

static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

let credential = secrets.resolve(&config.credential).await?;
let options = options(&config, &credential, "my-service")?;
let pool = connect(&config, options, OLDEST_SUPPORTED, &MIGRATIONS).await?;
```

| Step of `connect` | What it does |
|---|---|
| Wait | Tries once a second, for `wait_seconds`, while the database is away or starting |
| Version | Refuses a PostgreSQL older than the major version that the service gives |
| Migrations | Runs the ones that are missing. Two instances that start together don't both run them |
| Pool | Opens it. A query that gets no connection in 10 seconds fails instead of piling up |

The third argument of `options` is the name that the administrator of the database sees for these connections, in
`pg_stat_activity`. Nothing is read from `~/.pgpass`: what the configuration does not say stays unsaid.

`OLDEST_SUPPORTED` is the oldest major version that still gets corrections. A service that needs a newer one writes its
number there. Do not print the options, because the `Debug` of `sqlx` shows the password that is in them.

---

## When there is no database

Every function answers a `DatabaseError`, whose text can go to a log: the password is never in it.

| `DatabaseError` | When |
|---|---|
| `NoField` | The credential has no `username` or no `password` |
| `Database` | PostgreSQL said no, or could not be reached. It holds the error of `sqlx` |
| `NoAnswer` | Something accepted the connection and did not answer in 5 seconds |
| `TooOld` | The server is older than the service needs |
| `Migrations` | A migration failed, or one that was already run has changed |

A wrong password, a database that does not exist and a certificate that is not trusted are told at once, without
waiting for `wait_seconds`: they would be the same a second later.

---

## A single instance

An `Instance` holds a lock in the database, so that of several instances of a service only one works.

```rust
use postgres_rs::{Held, Instance};

let instance = Instance::new(pool.clone(), 0x6d79_7365_7276);
loop {
    if instance.hold().await? != Held::Kept {
        recover_unfinished_work().await;
    }
    work().await;
}
```

| `Held` | What it means |
|---|---|
| `Taken` | The lock was taken now, for the first time |
| `Kept` | It was held since the last call, so nobody else worked in between |
| `TakenAgain` | It was lost and taken again now: another instance may have worked in between |

`hold` waits as long as another instance has the lock. Call it before each round of work, since a lost lock is noticed
only there. It can be given up at any moment, with a timeout or at a shutdown, and the next call goes on from there.

The number is the service's: any that it always uses, and that nothing else uses on that database. The lock ends when
the `Instance` is dropped, when the process dies, or about a minute after its machine disappears from the network.

---

## What the lock needs

The lock belongs to one connection, which is taken out of the pool and lasts as long as the lock does.

- **One connection more** than `max_connections` for each instance, also for the one that waits
- **A direct connection**, or a pooler in session mode: in transaction mode, the lock would stay with another client
- **`keep_alive`** is what makes PostgreSQL notice a dead machine. A service that holds a lock of its own can use it too

A round of work that takes long can outlive the lock. Where that would do harm, the work itself has to check, for
example with a condition in the `UPDATE` that finishes it.
