use std::collections::HashMap;

use secrets_rs::{Credential, CredentialType, SecretsPort};
use serde::Serialize;
use utoipa::ToSchema;

// The credentials of a service, for the page that lists them: what each one is,
// where its secrets come from, and whether they resolve right now.
//
// NEVER a secret value. The page answers "is it there", the first question when
// something fails to sign in, and that needs no value. What it shows is what
// the configuration already says (variable names, file paths, a Vault path)
// plus a yes or no. It is for admins all the same: a map of where every secret
// lives is not for every key.
//
// How a service names a credential and what uses it are its own, so it flattens
// this into a type with both.

#[derive(Debug, Serialize, ToSchema)]
pub struct CredentialDetails {
    /// `username_password`, `token`, `ssh_key` or `vault`
    #[serde(rename = "type")]
    pub credential_type: &'static str,
    /// Where the secrets are read from: `vault`, `env`, `file`, or `files`
    /// (only the paths of files)
    pub backend: &'static str,
    pub vault_path: Option<String>,
    /// The `type: vault` credential a vault_path is read from
    pub vault: Option<String>,
    /// For a `type: vault` credential: where the Vault is, how it logs in and
    /// how long it keeps what it read
    pub vault_connection: Option<VaultConnectionInfo>,
    /// The environment variables read, for an env-backed credential
    pub env_vars: Vec<String>,
    pub secret_file: Option<String>,
    /// The names of the fields it delivers (not their values)
    pub secret_keys: Vec<String>,
    /// The files it names, handed over by their path (an SSH key, a certificate)
    pub file_keys: Vec<FileKeyInfo>,
    /// Whether the secrets resolve right now, asked as the service asks for them
    pub resolves: bool,
    /// Why not: the resolver's message, naming what is missing
    pub error: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct VaultConnectionInfo {
    pub address: String,
    /// The KV v2 mount `vault_path` values live under
    pub mount: String,
    /// `token` or `kubernetes`
    pub auth: &'static str,
    pub kubernetes_role: Option<String>,
    /// The variable holding its token, for token auth
    pub token_env: Option<String>,
    pub timeout_seconds: u64,
    /// How long a value read from this Vault is reused, as in effect
    /// (default 60). 0 = no cache
    pub cache_ttl_seconds: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FileKeyInfo {
    pub name: String,
    /// Where the file is, never what it holds
    pub path: String,
}

// Every credential with its details, sorted by id. `shared_cache_ttl` is the
// deprecated `secrets.cache_ttl_seconds` of the service: while it is set, it
// replaces the time each Vault has of its own.
pub async fn list<'a>(
    credentials: &'a HashMap<String, Credential>,
    secrets: &dyn SecretsPort,
    shared_cache_ttl: Option<u64>,
) -> Vec<(&'a String, &'a Credential, CredentialDetails)> {
    let mut ids: Vec<&String> = credentials.keys().collect();
    ids.sort();

    let mut listed = Vec::with_capacity(ids.len());
    for id in ids {
        let credential = &credentials[id];
        let error = secrets_rs::check(secrets, id).await;
        listed.push((id, credential, details(credential, error, shared_cache_ttl)));
    }
    listed
}

fn details(
    credential: &Credential,
    error: Option<String>,
    shared_cache_ttl: Option<u64>,
) -> CredentialDetails {
    // The delivered names: the fields of env_vars when that is what is read,
    // and those of secret_keys otherwise.
    let secret_keys = if credential.backend() == "env" {
        credential.declared_fields()
    } else {
        let mut fields: Vec<String> = credential.secret_keys.keys().cloned().collect();
        fields.sort();
        fields
    };
    let mut file_keys: Vec<FileKeyInfo> = credential
        .file_keys
        .iter()
        .map(|(name, path)| FileKeyInfo {
            name: name.clone(),
            path: path.clone(),
        })
        .collect();
    file_keys.sort_by(|a, b| a.name.cmp(&b.name));

    CredentialDetails {
        credential_type: credential.credential_type.name(),
        backend: credential.backend(),
        vault_path: credential.vault_path.clone(),
        vault: credential.vault.clone(),
        vault_connection: (credential.credential_type == CredentialType::Vault)
            .then(|| vault_connection(credential, shared_cache_ttl)),
        env_vars: credential.env_var_names(),
        secret_file: credential.secret_file.clone(),
        secret_keys,
        file_keys,
        resolves: error.is_none(),
        error,
    }
}

// The same defaults that secrets_rs::build_chain applies.
fn vault_connection(vault: &Credential, shared_cache_ttl: Option<u64>) -> VaultConnectionInfo {
    VaultConnectionInfo {
        address: vault.address.clone().unwrap_or_default(),
        mount: vault.mount.clone().unwrap_or_else(|| "secret".to_string()),
        auth: match vault.kubernetes_role {
            Some(_) => "kubernetes",
            None => "token",
        },
        kubernetes_role: vault.kubernetes_role.clone(),
        token_env: vault.env_vars.get("token").cloned(),
        timeout_seconds: vault.timeout_seconds.unwrap_or(10),
        cache_ttl_seconds: shared_cache_ttl.or(vault.cache_ttl_seconds).unwrap_or(60),
    }
}
