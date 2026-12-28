use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CredentialType {
    UsernamePassword,
    Token,
    SshKey,
    // Not a login a script uses: the connection to a Vault that other
    // credentials read from (they name it with `vault:`), as AWX models a
    // HashiCorp Vault lookup as a credential of its own.
    Vault,
}

// Reference to a credential — comes from configuration YAML.
// Does not store secrets, only knows WHERE to read them from the environment.
// The infrastructure (ESO, docker secrets, .env) is responsible for injecting them.
// Unknown keys are config typos: fail startup naming the key instead of
// silently applying a default (the policy is explained once, in config.rs).
#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    // The identity is not a field: it is the key of the map the credentials
    // live in — what references, URLs and cache keys use. These two are for
    // people, and each service fills the one it shows: `name`, a display label
    // its loader derives (the item's `description`, falling back to its
    // identity), or `description`, the text as written. Both default, so the
    // YAML a person writes is the same either way.
    #[serde(default)]
    pub name: String,

    #[serde(default)]
    pub description: Option<String>,

    #[serde(rename = "type")]
    pub credential_type: CredentialType,

    // KV v2 path (under the Vault's `mount`) to read this credential from.
    // When set, `secret_keys` maps our names to fields of that secret (empty
    // = every field verbatim) and env_vars/env_prefix/secret_file are not
    // consulted. `vault` names the `type: vault` credential to read it from
    // (absent = the deprecated `secrets.vault:` block in config.yaml) —
    // validated at startup, so a vault_path without a Vault fails the deploy
    // rather than the first sync.
    #[serde(default)]
    pub vault_path: Option<String>,

    #[serde(default)]
    pub vault: Option<String>,

    // A `type: vault` credential's own settings: where the Vault is and how
    // to log in to it (a token in env_vars.token, or Kubernetes auth). Refused
    // on any other type.
    #[serde(default)]
    pub address: Option<String>,

    // The KV v2 mount the vault_path values live under (default "secret")
    #[serde(default)]
    pub mount: Option<String>,

    // Kubernetes auth: the pod's service-account JWT (at jwt_path) is
    // exchanged for a client token under this role, instead of env_vars.token.
    #[serde(default)]
    pub kubernetes_role: Option<String>,

    #[serde(default)]
    pub jwt_path: Option<String>,

    // Bound on every request to this Vault (default 10)
    #[serde(default)]
    pub timeout_seconds: Option<u64>,

    // How long a value read from this Vault is reused (default 60; 0 = read
    // on every resolution) — also how long a rotation takes to be seen. Only
    // a Vault has one: env vars cannot change under a running process, and a
    // file is a cheap local read that should pick a rotation up at once.
    #[serde(default)]
    pub cache_ttl_seconds: Option<u64>,

    // Our field name → the full name of the environment variable holding it.
    // ex: {"username": "SECTION9_USERNAME"} → reads SECTION9_USERNAME and
    // delivers it as `username`. The full name rather than a prefix, so a
    // search for the variable finds the credential that reads it.
    #[serde(default)]
    pub env_vars: HashMap<String, String>,

    // DEPRECATED, still read: the older env form, a prefix joined to each
    // secret_keys value — "SECTION9" + {"username": "USERNAME"} reads
    // SECTION9_USERNAME. `deprecation` says what env_vars to write instead.
    pub env_prefix: Option<String>,

    // Path to a JSON file with secrets — ex: "/run/secrets/section9-api.json"
    pub secret_file: Option<String>,

    // Mapping: our name → field name in the store: the Vault secret, the JSON
    // file, or (deprecated) the suffix after env_prefix.
    // ex: {"username": "USERNAME", "password": "PASSWORD"}
    #[serde(default)]
    pub secret_keys: HashMap<String, String>,

    // Paths to files that the script consumes directly (SSH keys, certificates, etc.)
    // ex: {"ssh_key": "/run/secrets/id_rsa"} → CREDENTIAL_SSH_KEY_PATH=/run/secrets/id_rsa
    #[serde(default)]
    pub file_keys: HashMap<String, String>,
}

impl CredentialType {
    // As written after `type:` in credentials.yaml.
    pub fn name(&self) -> &'static str {
        match self {
            CredentialType::UsernamePassword => "username_password",
            CredentialType::Token => "token",
            CredentialType::SshKey => "ssh_key",
            CredentialType::Vault => "vault",
        }
    }
}

impl Credential {
    // Where the secret values are read from, in the order the resolver
    // chain decides it: a Vault path wins over everything, then env vars,
    // then a JSON file. "files" is a credential made only of file_keys
    // (paths handed to the script, an SSH key, a certificate).
    pub fn backend(&self) -> &'static str {
        if self.vault_path.is_some() || self.credential_type == CredentialType::Vault {
            "vault"
        } else if !self.env_vars.is_empty() || self.env_prefix.is_some() {
            "env"
        } else if self.secret_file.is_some() {
            "file"
        } else {
            "files"
        }
    }

    // The environment variables an env-backed credential reads, sorted and
    // spelled exactly as the env resolver reads them. Empty for any other
    // backend.
    pub fn env_var_names(&self) -> Vec<String> {
        if self.vault_path.is_some() {
            return Vec::new();
        }
        let mut vars: Vec<String> = if !self.env_vars.is_empty() {
            self.env_vars.values().cloned().collect()
        } else if let Some(prefix) = &self.env_prefix {
            self.secret_keys
                .values()
                .map(|suffix| format!("{}_{}", prefix, suffix))
                .collect()
        } else {
            return Vec::new();
        };
        vars.sort();
        vars
    }

    // The fields this credential delivers, as far as its configuration says:
    // the env_vars keys, or the secret_keys keys (of the deprecated env_prefix,
    // a file or a Vault secret). A file or a Vault secret read without
    // secret_keys delivers every field it holds, which only the file or the
    // Vault knows, so those are not listed. Sorted, so a message naming them is
    // stable.
    pub fn declared_fields(&self) -> Vec<String> {
        let names = if !self.env_vars.is_empty() {
            &self.env_vars
        } else {
            &self.secret_keys
        };
        let mut fields: Vec<String> = names.keys().cloned().collect();
        fields.sort();
        fields
    }

    // What is wrong with the connection to a Vault. A Vault needs an address and
    // exactly one way to log in, and nothing a login has. A login has none of a
    // Vault's settings. For a `type: vault` credential this is every check there
    // is, and a service adds its own for the others.
    pub fn connection_errors(&self, id: &str) -> Vec<String> {
        if self.credential_type == CredentialType::Vault {
            return vault_errors(self, id);
        }
        let mut errors = Vec::new();
        for (key, set) in [
            ("address", self.address.is_some()),
            ("mount", self.mount.is_some()),
            ("kubernetes_role", self.kubernetes_role.is_some()),
            ("jwt_path", self.jwt_path.is_some()),
            ("timeout_seconds", self.timeout_seconds.is_some()),
            ("cache_ttl_seconds", self.cache_ttl_seconds.is_some()),
        ] {
            if set {
                errors.push(format!(
                    "Credential '{id}' sets {key}, which only a `type: vault` credential uses"
                ));
            }
        }
        if let (Some(vault), None) = (&self.vault, &self.vault_path) {
            errors.push(format!(
                "Credential '{id}' names vault '{vault}' but no vault_path to read there"
            ));
        }
        errors
    }

    // A credential reads from one place. Of two, one is never read and nothing
    // says so: Vault wins over env_vars, env_vars over env_prefix, and any of
    // them over the file. Two ways of naming variables at once (env_vars and
    // env_prefix) are left to the service, which may refuse env_prefix always.
    pub fn one_place_errors(&self, id: &str) -> Vec<String> {
        let env_prefix = ("env_prefix", self.env_prefix.is_some());
        let vault_path = ("vault_path", self.vault_path.is_some());
        let secret_file = ("secret_file", self.secret_file.is_some());
        if !self.env_vars.is_empty() {
            let secret_keys = ("secret_keys", !self.secret_keys.is_empty());
            return [vault_path, secret_file, secret_keys]
                .into_iter()
                .filter(|(_, set)| *set)
                .map(|(key, _)| {
                    format!(
                        "Credential '{id}' sets {key} beside env_vars — a credential reads \
                         from one place: env_vars names each variable, so keep it or {key}, \
                         not both"
                    )
                })
                .collect();
        }
        let places: Vec<&str> = [vault_path, env_prefix, secret_file]
            .into_iter()
            .filter_map(|(key, set)| set.then_some(key))
            .collect();
        if places.len() < 2 {
            return Vec::new();
        }
        vec![format!(
            "Credential '{id}' reads from {} — a credential reads from one place: \
             keep one",
            places.join(" and ")
        )]
    }
}

fn vault_errors(credential: &Credential, id: &str) -> Vec<String> {
    let mut errors = Vec::new();
    match &credential.address {
        None => errors.push(format!(
            "Credential '{id}' is a Vault but has no address (https://vault.example.com:8200)"
        )),
        Some(a) if !(a.starts_with("https://") || a.starts_with("http://")) => errors.push(
            format!("Credential '{id}': address '{a}' must be an http:// or https:// address"),
        ),
        Some(_) => {}
    }
    for field in credential.env_vars.keys().filter(|f| *f != "token") {
        errors.push(format!(
            "Credential '{id}': env_vars.{field} is not a field of a Vault — the only \
             one is `token`, the variable holding its token"
        ));
    }
    match (
        credential.env_vars.contains_key("token"),
        credential.kubernetes_role.is_some(),
    ) {
        (true, true) => errors.push(format!(
            "Credential '{id}' logs in to Vault both with env_vars.token and \
             kubernetes_role — keep one"
        )),
        (false, false) => errors.push(format!(
            "Credential '{id}' has no way to log in to Vault: set env_vars: {{token: \
             <VAR>}} or kubernetes_role"
        )),
        _ => {}
    }
    for (key, set) in [
        ("vault_path", credential.vault_path.is_some()),
        ("vault", credential.vault.is_some()),
        ("env_prefix", credential.env_prefix.is_some()),
        ("secret_file", credential.secret_file.is_some()),
        ("secret_keys", !credential.secret_keys.is_empty()),
        ("file_keys", !credential.file_keys.is_empty()),
    ] {
        if set {
            errors.push(format!(
                "Credential '{id}' is a Vault and sets {key}, which only the \
                 credentials reading from a Vault use"
            ));
        }
    }
    if credential.timeout_seconds == Some(0) {
        errors.push(format!(
            "Credential '{id}': timeout_seconds 0 would fail every request to this \
             Vault — give it a bound in seconds (default 10)"
        ));
    }
    if credential.jwt_path.is_some() && credential.kubernetes_role.is_none() {
        errors.push(format!(
            "Credential '{id}' sets jwt_path without kubernetes_role — it is only \
             read for Kubernetes auth"
        ));
    }
    errors
}

// The ids of the items that use a credential, sorted, so a page and a diff of it
// are stable. What an item is, and how it names a credential, is the service's:
// `ids_where(&projects, |p| p.credential.as_deref() == Some(id))`.
pub fn ids_where<T>(items: &HashMap<String, T>, uses: impl Fn(&T) -> bool) -> Vec<String> {
    let mut ids: Vec<String> = items
        .iter()
        .filter(|(_, item)| uses(item))
        .map(|(id, _)| id.clone())
        .collect();
    ids.sort();
    ids
}

// A credential's name as the part of a variable name its fields are also
// delivered under (CREDENTIAL_<ID>_<FIELD>): lower case, a leading `cred-` or
// `cred_` (the naming convention every example uses) dropped, and anything
// that cannot appear in an environment variable name written as `_`.
// `cred-vcenter-aa1` → `vcenter_aa1`. Also what config validation compares,
// so two credentials of one source can never be delivered under one id.
pub fn delivery_id(credential_id: &str) -> String {
    let id = variable_part(credential_id);
    id.strip_prefix("cred_").map(str::to_string).unwrap_or(id)
}

// Any name as it reads inside a variable name: lower case, anything outside
// [a-z0-9] as `_`. A field is compared with a delivery id in this form, so
// `AVAMAR_AA1_URL` and `avamar_aa1_url` are the same field.
pub fn variable_part(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credential(yaml: &str) -> Credential {
        serde_saphyr::from_str(yaml).unwrap()
    }

    #[test]
    fn env_vars_are_spelled_as_the_resolver_reads_them() {
        let c = credential(
            "type: username_password\nenv_prefix: D42\nsecret_keys:\n  username: USER\n  password: PASS\n",
        );
        assert_eq!(c.backend(), "env");
        assert_eq!(c.env_var_names(), vec!["D42_PASS", "D42_USER"]);
    }

    #[test]
    fn env_vars_name_each_variable_in_full() {
        let c = credential(
            "type: username_password\nenv_vars:\n  username: D42_USER\n  password: D42_PASS\n",
        );
        assert_eq!(c.backend(), "env");
        assert_eq!(c.env_var_names(), vec!["D42_PASS", "D42_USER"]);
    }

    #[test]
    fn a_vault_path_wins_and_reads_no_env_vars() {
        let c = credential(
            "type: token\nvault_path: pcd/github\nenv_prefix: GH\nsecret_keys:\n  token: TOKEN\n",
        );
        assert_eq!(c.backend(), "vault");
        assert!(c.env_var_names().is_empty());
    }

    #[test]
    fn a_vault_credential_is_its_own_backend() {
        let c = credential("type: vault\naddress: https://v\nenv_vars:\n  token: T\n");
        assert_eq!(c.backend(), "vault");
        assert_eq!(c.credential_type.name(), "vault");
    }

    // Either label a service shows may be written; neither is required.
    #[test]
    fn name_and_description_are_both_optional() {
        let c = credential("type: token\nenv_vars:\n  token: T\n");
        assert_eq!(c.name, "");
        assert_eq!(c.description, None);
        let c = credential("description: GitHub\ntype: token\nenv_vars:\n  token: T\n");
        assert_eq!(c.description.as_deref(), Some("GitHub"));
    }

    #[test]
    fn a_delivery_id_drops_the_cred_prefix() {
        assert_eq!(delivery_id("cred-vcenter-aa1"), "vcenter_aa1");
        assert_eq!(delivery_id("cred_portainer"), "portainer");
        assert_eq!(variable_part("AVAMAR-AA1.url"), "avamar_aa1_url");
    }

    // Typos fail the load, naming the key, as everywhere else in the config.
    #[test]
    fn an_unknown_key_is_refused() {
        let result: Result<Credential, _> = serde_saphyr::from_str("type: token\nenv_var: {}\n");
        assert!(result.is_err());
    }

    // As written after `type:`, so a message can quote it back.
    #[test]
    fn each_type_is_named_as_the_yaml_writes_it() {
        for name in ["username_password", "token", "ssh_key", "vault"] {
            assert_eq!(
                credential(&format!("type: {name}\n"))
                    .credential_type
                    .name(),
                name
            );
        }
    }

    #[test]
    fn a_file_or_only_paths_are_their_own_backends() {
        let file = credential("type: token\nsecret_file: /run/x.json\nsecret_keys:\n  token: t\n");
        assert_eq!(file.backend(), "file");
        assert!(file.env_var_names().is_empty());
        let paths = credential("type: ssh_key\nfile_keys:\n  ssh_key: /run/id_rsa\n");
        assert_eq!(paths.backend(), "files");
    }

    #[test]
    fn declared_fields_are_what_the_configuration_names() {
        let env = credential("type: token\nenv_vars:\n  username: U\n  password: P\n");
        assert_eq!(env.declared_fields(), ["password", "username"]);
        let file = credential("type: token\nsecret_file: /f.json\nsecret_keys:\n  token: T\n");
        assert_eq!(file.declared_fields(), ["token"]);
        // Every field of the secret: only Vault knows which.
        let whole = credential("type: token\nvault: v\nvault_path: a/b\n");
        assert!(whole.declared_fields().is_empty());
    }

    #[test]
    fn a_vault_with_an_address_and_one_login_is_right() {
        for login in [
            "env_vars:\n  token: T\n",
            "kubernetes_role: r\njwt_path: /jwt\n",
        ] {
            let c = credential(&format!("type: vault\naddress: https://v\n{login}"));
            assert_eq!(c.connection_errors("v"), Vec::<String>::new());
        }
    }

    #[test]
    fn a_vault_without_an_address_or_a_login_is_refused() {
        assert_eq!(
            credential("type: vault\n").connection_errors("v"),
            [
                "Credential 'v' is a Vault but has no address (https://vault.example.com:8200)",
                "Credential 'v' has no way to log in to Vault: set env_vars: {token: <VAR>} or \
                 kubernetes_role",
            ]
        );
    }

    #[test]
    fn everything_wrong_with_a_vault_is_said_at_once() {
        let c = credential(
            "type: vault\naddress: vault:8200\nkubernetes_role: r\ntimeout_seconds: 0\n\
             env_vars:\n  token: T\n  user: U\nvault_path: a/b\nvault: w\nenv_prefix: P\n\
             secret_file: /f\nsecret_keys:\n  a: A\nfile_keys:\n  k: /k\n",
        );
        let beside = |key: &str| {
            format!(
                "Credential 'v' is a Vault and sets {key}, which only the credentials reading \
                 from a Vault use"
            )
        };
        assert_eq!(
            c.connection_errors("v"),
            [
                "Credential 'v': address 'vault:8200' must be an http:// or https:// address"
                    .to_string(),
                "Credential 'v': env_vars.user is not a field of a Vault — the only one is \
                 `token`, the variable holding its token"
                    .to_string(),
                "Credential 'v' logs in to Vault both with env_vars.token and kubernetes_role — \
                 keep one"
                    .to_string(),
                beside("vault_path"),
                beside("vault"),
                beside("env_prefix"),
                beside("secret_file"),
                beside("secret_keys"),
                beside("file_keys"),
                "Credential 'v': timeout_seconds 0 would fail every request to this Vault — \
                 give it a bound in seconds (default 10)"
                    .to_string(),
            ]
        );
    }

    #[test]
    fn a_jwt_path_needs_kubernetes_auth() {
        let c = credential("type: vault\naddress: http://v\njwt_path: /j\nenv_vars:\n  token: T\n");
        assert_eq!(
            c.connection_errors("v"),
            [
                "Credential 'v' sets jwt_path without kubernetes_role — it is only read for \
              Kubernetes auth"
            ]
        );
    }

    #[test]
    fn a_login_has_none_of_the_settings_of_a_vault() {
        let c = credential(
            "type: token\naddress: https://v\nmount: m\nkubernetes_role: r\njwt_path: /j\n\
             timeout_seconds: 1\ncache_ttl_seconds: 1\nvault: w\n",
        );
        let errors = c.connection_errors("c");
        assert_eq!(errors.len(), 7, "{errors:?}");
        assert_eq!(
            errors[0],
            "Credential 'c' sets address, which only a `type: vault` credential uses"
        );
        assert_eq!(
            errors[6],
            "Credential 'c' names vault 'w' but no vault_path to read there"
        );
    }

    #[test]
    fn a_login_that_reads_from_one_place_is_right() {
        for place in ["env_vars:\n  token: T\n", "vault: v\nvault_path: a/b\n"] {
            let c = credential(&format!("type: token\n{place}"));
            assert!(c.connection_errors("c").is_empty());
            assert!(c.one_place_errors("c").is_empty());
        }
    }

    #[test]
    fn another_place_beside_env_vars_is_refused() {
        let c = credential(
            "type: token\nenv_vars:\n  token: T\nvault_path: a/b\nsecret_file: /f.json\n\
             secret_keys:\n  token: K\n",
        );
        let beside = |key: &str| {
            format!(
                "Credential 'c' sets {key} beside env_vars — a credential reads from one place: \
                 env_vars names each variable, so keep it or {key}, not both"
            )
        };
        assert_eq!(
            c.one_place_errors("c"),
            [
                beside("vault_path"),
                beside("secret_file"),
                beside("secret_keys")
            ]
        );
    }

    #[test]
    fn the_older_forms_read_from_one_place_too() {
        let c = credential(
            "type: token\nvault_path: a/b\nenv_prefix: GH\nsecret_file: /f.json\n\
             secret_keys:\n  token: TOKEN\n",
        );
        assert_eq!(
            c.one_place_errors("c"),
            [
                "Credential 'c' reads from vault_path and env_prefix and secret_file — a \
              credential reads from one place: keep one"
            ]
        );
        let one = credential("type: token\nvault: v\nvault_path: a/b\n");
        assert!(one.one_place_errors("c").is_empty());
    }

    #[test]
    fn the_items_that_use_a_credential_are_sorted() {
        let items = HashMap::from([
            ("b".to_string(), Some("cred")),
            ("a".to_string(), Some("cred")),
            ("c".to_string(), None),
        ]);
        assert_eq!(ids_where(&items, |used| *used == Some("cred")), ["a", "b"]);
    }
}
