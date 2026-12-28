// The list of credentials as a service answers it: what a person needs to see,
// and never a value.
use std::collections::HashMap;

use secrets_rs::Credential;
use secrets_rs::mock::MockSecrets;
use serde::Serialize;
use utoipa::{OpenApi, ToSchema};
use web_rs::credentials::{CredentialDetails, list};

// A service's own type: its name for a credential, and what uses it.
#[derive(Serialize, ToSchema)]
struct CredentialInfo {
    name: String,
    #[serde(flatten)]
    #[schema(inline)]
    details: CredentialDetails,
    used_by: Vec<String>,
}

fn credentials() -> HashMap<String, Credential> {
    serde_saphyr::from_str(
        "cred-vault:
  type: vault
  address: https://vault.example.com
  env_vars: {token: VAULT_TOKEN}
cred-k8s:
  type: vault
  address: https://k8s.example.com
  mount: kv
  kubernetes_role: reader
  timeout_seconds: 3
  cache_ttl_seconds: 5
cred-env:
  type: username_password
  env_vars: {username: APP_USER, password: APP_PASSWORD}
  file_keys: {ssh_key: /run/id, cert: /run/cert}
cred-read:
  type: token
  vault: cred-vault
  vault_path: apps/x
  secret_keys: {token: TOKEN, id: ID}
",
    )
    .unwrap()
}

#[tokio::test]
async fn each_credential_says_where_it_reads_and_never_a_value() {
    let credentials = credentials();
    let secrets = MockSecrets::new()
        .with("cred-env", [("username", "s3cret"), ("password", "s3cret")])
        .with("cred-read", [("token", "s3cret")]);
    let listed: Vec<CredentialInfo> = list(&credentials, &secrets, None)
        .await
        .into_iter()
        .map(|(id, _, details)| CredentialInfo {
            name: id.clone(),
            details,
            used_by: Vec::new(),
        })
        .collect();

    let json = serde_json::to_value(&listed).unwrap();
    assert!(!json.to_string().contains("s3cret"), "{json}");
    assert_eq!(
        json[0],
        serde_json::json!({
            "name": "cred-env",
            "type": "username_password",
            "backend": "env",
            "vault_path": null,
            "vault": null,
            "vault_connection": null,
            "env_vars": ["APP_PASSWORD", "APP_USER"],
            "secret_file": null,
            "secret_keys": ["password", "username"],
            "file_keys": [
                {"name": "cert", "path": "/run/cert"},
                {"name": "ssh_key", "path": "/run/id"},
            ],
            "resolves": true,
            "error": null,
            "used_by": [],
        })
    );

    assert_eq!(json[1]["name"], "cred-k8s");
    assert_eq!(json[1]["resolves"], false);
    assert!(json[1]["error"].as_str().unwrap().contains("cred-k8s"));
    assert_eq!(
        json[1]["vault_connection"],
        serde_json::json!({
            "address": "https://k8s.example.com",
            "mount": "kv",
            "auth": "kubernetes",
            "kubernetes_role": "reader",
            "token_env": null,
            "timeout_seconds": 3,
            "cache_ttl_seconds": 5,
        })
    );

    assert_eq!(json[2]["name"], "cred-read");
    assert_eq!(json[2]["backend"], "vault");
    assert_eq!(json[2]["secret_keys"], serde_json::json!(["id", "token"]));

    // A Vault delivers nothing to a script, so it names no fields.
    assert_eq!(json[3]["secret_keys"], serde_json::json!([]));
    assert_eq!(
        json[3]["vault_connection"],
        serde_json::json!({
            "address": "https://vault.example.com",
            "mount": "secret",
            "auth": "token",
            "kubernetes_role": null,
            "token_env": "VAULT_TOKEN",
            "timeout_seconds": 10,
            "cache_ttl_seconds": 60,
        })
    );
}

// The deprecated cache of the whole service replaces the one of each Vault.
#[tokio::test]
async fn the_cache_shown_is_the_one_in_effect() {
    let credentials = credentials();
    let listed = list(&credentials, &MockSecrets::new(), Some(0)).await;
    for (id, _, details) in listed {
        if let Some(vault) = details.vault_connection {
            assert_eq!(vault.cache_ttl_seconds, 0, "{id}");
        }
    }
}

// The document of a service finds every type of the list by itself.
#[test]
fn the_document_of_a_service_has_the_schemas() {
    #[derive(OpenApi)]
    #[openapi(components(schemas(CredentialInfo)))]
    struct ApiDoc;

    let document = serde_json::to_value(ApiDoc::openapi()).unwrap();
    let schemas = &document["components"]["schemas"];
    for name in ["CredentialInfo", "VaultConnectionInfo", "FileKeyInfo"] {
        assert!(schemas[name].is_object(), "{name} is not in {schemas}");
    }
}
