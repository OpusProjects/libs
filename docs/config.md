# Config

How a service uses the `config-rs` crate: reading its configuration folder strictly, reporting what a
reload changed, and serving the folder over HTTP.

- [Depending on the crate](#depending-on-the-crate)
- [The folder](#the-folder)
- [Loading it](#loading-it)
- [Reading YAML](#reading-yaml)
- [The store](#the-store)
- [What a reload changed](#what-a-reload-changed)
- [API keys across a reload](#api-keys-across-a-reload)
- [The configuration API](#the-configuration-api)
- [Mounting the routes](#mounting-the-routes)

---

## Depending on the crate

A service names a release tag of this repository in its `Cargo.toml`, with the same tag for every crate.

```toml
config-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
web-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
auth-rs = { git = "https://github.com/OpusProjects/libs", tag = "v0.5.0" }
```

The errors and audit events of its routes are `web-rs` types and the caller and the API keys are
`auth-rs` types, so every line names the same tag. The service also needs `axum` and `utoipa`
itself, for the handlers the crate writes into it.

---

## The folder

A configuration is a folder of YAML files: `config.yaml` with the server's settings, and item files.

```yaml
# team-a/git.yaml: any path, any name
credentials:
  - name: cred-git
    type: token
```

- **`config.yaml`** is the one file that must be there. Its shape is the service's own struct.
- **Every other `.yaml` or `.yml` file**, at any depth, holds items under a typed top-level key. The
  key says what an item is; the folders are for people.
- **`name`** is an item's identity: what other items reference and what the API answers with.
- **Hidden entries** are skipped, and symlinks are followed up to a depth cap, since a mounted
  ConfigMap is nothing but links.

`config_files` lists a folder by these rules, and `is_config_path` is the rule a file name must meet
to be written at all, so a file the API cannot name cannot be part of the configuration either.

---

## Loading it

A service's loader is one function, used by startup, by `--check-config`, by the API and by a reload.

```rust
pub const SECTIONS: [&str; 2] = ["credentials", "webhooks"];

pub fn load(dir: &Path) -> Result<AppConfig, ConfigErrors> {
    let server: ServerFile = read_config_yaml(dir)?;

    let mut items = Items::read(dir, &SECTIONS, "my-service")?;
    let credentials = items.take("credentials", "credential");
    let webhooks = items.take("webhooks", "webhook");
    items.finish()?;

    let config = AppConfig { server, credentials, webhooks };
    ConfigErrors::check(config.validate_errors())?;
    Ok(config)
}
```

`take` answers a `HashMap` by name of the type the service asks for. Every problem is collected and
`finish` returns them together: an unknown section, an item with no name, a name defined twice, a
key the type does not know. Each one names its file. What the items mean to each other is checked
afterwards by the service, and only when every item could be read.

A service whose items need more than that (another rule for names, a field filled in on the way)
reads the files with `read_item_files` and keeps its own code for the items.

Errors never show the lines around a problem, but the message for a value of the wrong kind can
quote that value. A secret belongs in what a credential points to, never in this folder.

---

## Reading YAML

The `yaml` module reads a document in two ways, depending on whether its shape is known.

| Function | What it gives |
|---|---|
| `read_typed(path)` | A file as the service's own type; only `true` and `false` are booleans |
| `to_json(doc, service)` | A document of unknown shape, as a tree of JSON values |
| `to_text_json(doc, service)` | The same tree with numbers and booleans as the text they were written as |

The trees follow the YAML 1.2 core schema: `0644` and `08001` stay text, `yes` and `on` are words, and
keys are always text. A duplicate key, a second document, an alias that expands without end and a
nesting deeper than 128 levels are errors. So is an encrypted `!vault` value, and `service` is the
name that error gives: "`<service>` cannot decrypt it".

---

## The store

`FsConfigStore::new(dir, load)` is the folder as something a running process can change safely.

It implements the `ConfigStore` trait, which is generic over what a folder loads into:

| Method | What it does |
|---|---|
| `stat_all()`, `read(name)` | The files with their size, sha256 and modification time, or one with its text |
| `load(change)` | The folder as it would be with a change applied, loaded from a staged copy |
| `commit(change)` | Applies the change: each file through a temporary file and a rename |
| `location()` | Where the folder is, for the person reading an answer |

A `ConfigChange` names whole files to write or delete, and `prune` removes what it does not name. A
file whose bytes are unchanged is not rewritten, so its modification time stays meaningful.

---

## What a reload changed

The `reload` module names what differs between two configurations, the same way in every service.

```rust
let credentials = SectionDelta::between(&previous.credentials, &next.credentials);

let applied = changed_keys([
    ("credentials", !credentials.is_empty()),
    ("server.url", previous.url != next.url),
]);
let restart_required = changed_keys([("server.port", live.port != next.port)]);
```

- **`SectionDelta`** holds the names of the items added, removed and changed, sorted. It serializes as
  the API answers it, and the OpenAPI document knows it as `DeltaInfo`.
- **`changed_keys`** keeps the names of the settings that differ, in the order given. A service uses it
  for what the reload applied and for what waits for a restart.
- **`Pending`** is both answers in short, for a configuration that is written but not running yet.

Which settings a reload can adopt depends on where each one is read, so the lists are the service's.

---

## API keys across a reload

A reload is how a key is added or revoked, and the `keys` module does both halves of it.

| Function | When | What it does |
|---|---|---|
| `keys_to_apply(resolved, rule, running)` | Before the commit | Refuses with a `409`, or returns the keys |
| `swap_keys(running, sessions, keys)` | After it | Puts them in force and ends the sessions of keys that left |

`keys_to_apply` refuses when a key could not be resolved, when the service's own `rule` says no, and
when the new configuration has no keys but the running one does: that would open the API to anyone
who can reach it.

---

## The configuration API

The `api` module makes the folder readable and writable over HTTP, admin-only.

| Route | What the function behind it does |
|---|---|
| `GET /api/v1/config` | `get_config`: every file with its hash, the directory ETag, whether it loads and whether it is running |
| `GET /api/v1/config/{file}` | `get_config_file`: the file verbatim, its sha256 as the ETag, `304` on `If-None-Match` |
| `PUT /api/v1/config/{file}` | `put_config_file`: one file, written whole |
| `DELETE /api/v1/config/{file}` | `delete_config_file`: one file removed, never `config.yaml` |
| `PUT /api/v1/config` | `put_config`: the whole directory as `{"files": {...}, "prune": bool}` |
| `POST /api/v1/config/validate` | `validate_config`: the verdict on a directory, nothing written |
| `POST /api/v1/config/reload` | `reload_config`: what is on disk becomes the running configuration |

Every write runs the same steps in the same order:
1. Load the directory as it would be after the change, in a staged copy beside it.
2. If the service is asked to reload, check what the reload needs.
3. Commit, file by file, each through a temporary file and a rename.
4. Reload, when asked.

A change that does not load is a `400` with every error at once. A write against an ETag that moved
since it was read is a `412`. The API is off unless `config_api.enabled` is set in `config.yaml`, the
section `ConfigApiConfig` reads, and a disabled one answers `403`.

What the service brings is a `ConfigHost`, saying:

- which store it uses, if any, and who is an admin;
- what the configuration counts (`summarize`);
- whether a configuration differs from the running one (`pending`);
- what a reload needs and does: `prepare` runs before the commit and may refuse with a `409`,
  `apply` runs after it;
- how to count writes and reloads in its own metrics.

---

## Mounting the routes

`config_handlers!` writes the seven handlers, with their OpenAPI annotations, into the service's module.

```rust
struct Host {
    state: Arc<AppState>,
    keys: ApiKeys,
}

impl ConfigHost<Permissions> for Host { ... }

config_rs::config_handlers! {
    state: Arc<AppState>,
    auth: AuthContext,
    keys: ApiKeys,
    host: Host,
    summary: ConfigSummary,
    report: ReloadInfo,
    file: "Path inside the configuration directory, e.g. git/infra.yaml (slashes allowed)",
}
```

It is a macro because the OpenAPI document must name the service's own summary and report. `host` is
a struct with exactly the fields `state` and `keys`, and `file` is the text the document shows for the
path, with an example of the service's own. The service then names the handlers in its router and in
its document, like any other. They read who is calling and the API keys from request extensions, so
the routes are mounted behind the service's key middleware.
