# Secrets

The `secrets-rs` crate: how a service turns a credential item into the values a script or a
login needs. The principle every service follows: **configuration never holds a secret**.

A credential describes *where* each value lives, and the infrastructure (env vars, mounted files,
Vault) delivers it. The YAML fields a person writes are documented in each service's own docs
(`docs/secrets.md`); this page is the crate behind them.

- [Modules](#modules)
- [The credential item](#the-credential-item)
- [Checking a credential](#checking-a-credential)
- [Building the chain](#building-the-chain)
- [Resolution and caching](#resolution-and-caching)
- [Several credentials for a script](#several-credentials-for-a-script)
- [Reloading](#reloading)
- [Testing with the mock](#testing-with-the-mock)

---

## Modules

The crate is a port, its adapters, and the one function that wires them together.

| Module | What it holds |
|---|---|
| `credential` | `Credential` and `CredentialType`, as the YAML declares them, with their checks; `delivery_id`, `variable_part`, `ids_where` |
| `port` | `SecretsPort` (resolve a credential id to its values), `SecretsSwapPort`, `SecretsError` |
| `env` | `EnvSecrets`: environment variables (`env_vars`, or the deprecated `env_prefix`) and JSON files |
| `vault` | `VaultSecrets` and `VaultConfig`: KV v2 over HTTP, token or Kubernetes auth |
| `cache` | `CachedSecrets`: a TTL in front of any `SecretsPort`; errors are never cached |
| `reloadable` | `ReloadableSecrets`: a chain that a configuration reload can replace |
| `chain` | `build_chain` and `SecretsConfig`, the deprecated `secrets:` block of `config.yaml` |
| `delivery` | `check`, whether a credential resolves; `resolve_credentials`, the fields of several in one map |
| `mock` | `MockSecrets`, the test double |

The names a service uses most are re-exported at the crate root: `secrets_rs::{Credential,
CredentialType, SecretsPort, SecretsError, SecretsConfig, build_chain, check, resolve_credentials}`.

---

## The credential item

`Credential` is one entry of a service's `credentials` items, strict like every configuration struct.

The identity is not a field: it is the key of the map the credentials live in, and what references
and cache keys use. The two labels are for people, and each service fills the one it shows:

| Field | Filled by | Used by |
|---|---|---|
| `name` | a loader that wants a label: the item's `description`, or its identity | a service that shows a label |
| `description` | the YAML as written | a service that shows the text as it is |

Both default, so the YAML a person writes is the same for either service. What a
credential may combine is in [Checking a credential](#checking-a-credential).

`backend()` says where the values are read from (`vault`, `env`, `file`, or `files` for a credential
made only of `file_keys`), and `env_var_names()` lists the variables an env credential reads, spelled
exactly as the resolver reads them. `declared_fields()` lists the fields it delivers, as far as the
configuration says: a Vault path or a file read without `secret_keys` delivers what only they know.

---

## Checking a credential

Two checks return what is wrong as texts, for a service to refuse its configuration with.

| Method | What it refuses |
|---|---|
| `connection_errors(id)` | A `type: vault` without an address or with zero or two ways to log in; a login with a Vault's settings |
| `one_place_errors(id)` | A credential that names two places to read from, where one would be ignored in silence |

A `type: vault` credential has no other checks. For the rest, a service adds its own between the two:

```rust
let mut errors = credential.connection_errors(id);
if credential.credential_type == CredentialType::Vault {
    return errors;
}
// ... what only this service refuses, such as env_prefix ...
errors.extend(credential.one_place_errors(id));
```

`secrets_rs::check(secrets, id)` asks whether a credential resolves right now. It answers `None` when it
does, and otherwise what is missing. `credential::ids_where(&items, uses)` lists, sorted, the items that
use one, so a page can say what would break without it.

---

## Building the chain

A service builds one `SecretsPort` from its loaded credentials, and resolves everything through it.

```rust
let secrets: Arc<dyn SecretsPort> =
    secrets_rs::build_chain(&config.credentials, &config.secrets_config);
let values = secrets.resolve("cred-vcenter-aa1").await?; // {"username": ..., "password": ...}
```

`build_chain` routes each credential to where its values live:

1. A `type: vault` credential is a Vault connection, not a login: resolving it only checks that its
   token variable is set.
2. A credential with `vault_path` and `vault: <name>` reads from that Vault's client. Each Vault
   gets its own client, behind its own `cache_ttl_seconds` (default 60).
3. A credential with `vault_path` and no `vault:` reads from the deprecated `secrets.vault` block,
   which keeps the 60-second cache it always had.
4. Anything else reads from environment variables or its JSON file, fresh on every resolution.

While the deprecated `secrets.cache_ttl_seconds` is set, it wraps the whole chain in one cache in
place of each Vault's own, as it did before Vaults were credentials.

---

## Resolution and caching

Environment variables and files are read on every resolution; only a Vault's answers are cached.

Env vars cannot change under a running process, and a file is a cheap local read that should pick a
rotation up at once, so neither is worth caching. A Vault is a network round trip on every sync of
every source, so its values are reused for `cache_ttl_seconds` — which is also the rotation latency.
`0` reads Vault on every resolution.

A failed resolution is never cached: the next one asks again. The error names the credential and
what was missing (`Env var 'D42_PASSWORD' not set`), and a service reports it where the run that
needed it failed.

---

## Several credentials for a script

`resolve_credentials` resolves a list of ids and joins their fields in one map, for a script given them all.

```rust
let fields = secrets_rs::resolve_credentials(secrets, &ids).await?;
// cred-vcenter-aa1's username: fields["vcenter_aa1_username"], and fields["username"] if it is the only one
```

- **Every field is there as `<id>_<field>`**, with the id as `delivery_id` writes it
- **The bare `<field>` is there only when one credential has it**, so none wins in silence
- **A field already named after its credential** is not prefixed twice
- **Two values for one variable** are an error that names both
- **A credential that fails** is an error that names it, and nothing is returned

---

## Reloading

A configuration reload replaces the chain under a running process, without a restart.

`ReloadableSecrets` implements both ports: everything in the service resolves through it as a
`SecretsPort`, and exactly one thing, the reload, holds it as a `SecretsSwapPort` to `replace` the
chain with one built from the new configuration. Resolutions already running finish on the old one.

---

## Testing with the mock

`MockSecrets` answers from a map, so a service's tests need no environment variables or Vault.

```rust
let secrets = secrets_rs::mock::MockSecrets::new()
    .with("cred-ldap", [("username", "CN=svc"), ("password", "secret")]);
```

An id it was not given fails like a missing credential does, which is how a test checks the error a
service shows.
