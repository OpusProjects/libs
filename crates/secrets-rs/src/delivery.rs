use std::collections::HashMap;

use crate::credential::{delivery_id, variable_part};
use crate::port::{SecretsError, SecretsPort};

// Whether a credential's secrets resolve right now, asked as whatever uses it
// asks (through the same resolver chain and its cache), so a yes here means a
// use of it will get them. None when they do, and otherwise the resolver's own
// message, which names what is missing (the variable, the file, the Vault path)
// and never a value. The values themselves are dropped here.
pub async fn check(secrets: &dyn SecretsPort, credential_id: &str) -> Option<String> {
    secrets
        .resolve(credential_id)
        .await
        .err()
        .map(|e| e.message)
}

// Resolves several credentials and joins their fields in one map, for a script
// that is given all of them. Each field has two names:
// - `<id>_<field>` always (see `delivery_id`): the username of cred-vcenter-aa1
//   is `vcenter_aa1_username`, so a script with one credential per site can tell
//   them apart.
// - `<field>` only when no other of these credentials has that field. One of
//   them would win in silence, so a shared field is only reachable under the id
//   of its credential. With a single credential every bare name is there.
//
// A credential that fails stops here and is named. Going on without it would
// fail later with a confusing error, or worse, seem to work without the sign-in
// that was expected.
pub async fn resolve_credentials(
    secrets: &dyn SecretsPort,
    credential_ids: &[String],
) -> Result<HashMap<String, String>, SecretsError> {
    let mut resolved = Vec::with_capacity(credential_ids.len());
    let mut seen = std::collections::HashSet::new();
    // A credential listed twice is one credential: counted twice, its every
    // field would look shared and lose its bare name.
    for credential_id in credential_ids.iter().filter(|id| seen.insert(id.as_str())) {
        match secrets.resolve(credential_id).await {
            Ok(fields) => resolved.push((credential_id, fields)),
            Err(e) => {
                return Err(SecretsError {
                    message: format!("credential '{}': {}", credential_id, e.message),
                });
            }
        }
    }

    // How many of these credentials have each field, compared as the
    // variable name it becomes (`TOKEN` and `token` are one CREDENTIAL_TOKEN).
    let mut holders: HashMap<String, usize> = HashMap::new();
    for (_, fields) in &resolved {
        for field in fields.keys() {
            *holders.entry(variable_part(field)).or_default() += 1;
        }
    }

    // Every name delivered, keyed by the variable it becomes, with where it
    // came from: two different values never land on one variable. That is
    // an error naming both, not a silent last-one-wins.
    let mut all_credentials = HashMap::new();
    let mut origin: HashMap<String, (String, String)> = HashMap::new();
    let mut deliver = |name: String, value: &String, credential_id: &str, field: &str| {
        let variable = variable_part(&name);
        match origin.get(&variable) {
            Some((other, other_field)) if other != credential_id || other_field != field => {
                return Err(SecretsError {
                    message: format!(
                        "credentials '{other}' (field '{other_field}') and '{credential_id}' \
                         (field '{field}') would both reach the connector as CREDENTIAL_{} — \
                         rename one of the fields",
                        variable.to_uppercase()
                    ),
                });
            }
            _ => {}
        }
        origin.insert(variable, (credential_id.to_string(), field.to_string()));
        all_credentials.insert(name, value.clone());
        Ok(())
    };
    for (credential_id, fields) in &resolved {
        let prefix = format!("{}_", delivery_id(credential_id));
        for (field, value) in fields {
            let variable = variable_part(field);
            let unshared = holders[&variable] == 1;
            // A field already named after its credential (`vcenter_url` on
            // cred-vcenter, written that way by hand) is not prefixed twice: a
            // script that finds its sites by scanning CREDENTIAL_VCENTER_*_URL
            // would find a second one that does not exist. Compared in variable
            // form, so `VCENTER_URL` counts too. Only an unshared field with
            // something after the prefix: `ssh_key_path` on cred-ssh, shared
            // with another credential, is a field like any other.
            let hand_made =
                unshared && variable.len() > prefix.len() && variable.starts_with(&prefix);
            if hand_made {
                deliver(field.clone(), value, credential_id, field)?;
                continue;
            }
            deliver(format!("{prefix}{field}"), value, credential_id, field)?;
            if unshared {
                deliver(field.clone(), value, credential_id, field)?;
            }
        }
    }
    Ok(all_credentials)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockSecrets;

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[tokio::test]
    async fn each_field_is_also_delivered_under_its_credential() {
        let secrets = MockSecrets::new()
            .with(
                "cred-vcenter-aa1",
                [("username", "a"), ("url", "https://aa1")],
            )
            .with(
                "cred-vcenter-dc4",
                [("username", "d"), ("url", "https://dc4")],
            );
        let resolved =
            resolve_credentials(&secrets, &ids(&["cred-vcenter-aa1", "cred-vcenter-dc4"]))
                .await
                .unwrap();

        assert_eq!(resolved["vcenter_aa1_username"], "a");
        assert_eq!(resolved["vcenter_dc4_url"], "https://dc4");
        // Shared by both: only under each id, never one of them at random.
        assert!(!resolved.contains_key("username"));
        assert!(!resolved.contains_key("url"));
    }

    // The fields written by hand already carry the name of their credential.
    #[tokio::test]
    async fn a_field_already_named_after_its_credential_is_not_prefixed_twice() {
        let secrets = MockSecrets::new()
            .with("cred-avamar-aa1", [("avamar_aa1_url", "https://aa1")])
            .with("cred-avamar-dc4", [("avamar_dc4_url", "https://dc4")]);
        let resolved = resolve_credentials(&secrets, &ids(&["cred-avamar-aa1", "cred-avamar-dc4"]))
            .await
            .unwrap();

        let mut names: Vec<&String> = resolved.keys().collect();
        names.sort();
        assert_eq!(names, ["avamar_aa1_url", "avamar_dc4_url"]);
    }

    #[tokio::test]
    async fn a_field_no_other_credential_has_keeps_its_bare_name() {
        let secrets = MockSecrets::new()
            .with("cred-d42", [("username", "u"), ("password", "p")])
            .with("cred-fleet", [("ssh_key_path", "/k")]);
        let resolved = resolve_credentials(&secrets, &ids(&["cred-d42", "cred-fleet"]))
            .await
            .unwrap();

        assert_eq!(resolved["username"], "u");
        assert_eq!(resolved["ssh_key_path"], "/k");
        assert_eq!(resolved["d42_password"], "p");
        assert_eq!(resolved["fleet_ssh_key_path"], "/k");
    }

    // However the hand-made field is written, it is not prefixed again.
    #[tokio::test]
    async fn the_no_double_prefix_rule_ignores_case() {
        let secrets =
            MockSecrets::new().with("cred-avamar-aa1", [("AVAMAR_AA1_URL", "https://aa1")]);
        let resolved = resolve_credentials(&secrets, &ids(&["cred-avamar-aa1"]))
            .await
            .unwrap();
        let names: Vec<&String> = resolved.keys().collect();
        assert_eq!(names, ["AVAMAR_AA1_URL"]);
    }

    // A shared field is a field like any other, even when its name happens
    // to start with the credential's id: never handed out bare.
    #[tokio::test]
    async fn a_shared_field_starting_with_its_id_is_still_prefixed() {
        let secrets = MockSecrets::new()
            .with("cred-ssh", [("ssh_key_path", "/a")])
            .with("cred-ssh-dc4", [("ssh_key_path", "/b")]);
        let resolved = resolve_credentials(&secrets, &ids(&["cred-ssh", "cred-ssh-dc4"]))
            .await
            .unwrap();
        assert!(!resolved.contains_key("ssh_key_path"));
        assert_eq!(resolved["ssh_ssh_key_path"], "/a");
        assert_eq!(resolved["ssh_dc4_ssh_key_path"], "/b");
    }

    // Two values that would reach one variable fail the resolution, naming
    // both, instead of one silently winning.
    #[tokio::test]
    async fn two_values_on_one_variable_are_an_error() {
        let secrets = MockSecrets::new()
            .with("cred-avamar", [("aa1_url", "old")])
            .with("cred-avamar-aa1", [("url", "new")]);
        let err = resolve_credentials(&secrets, &ids(&["cred-avamar", "cred-avamar-aa1"]))
            .await
            .unwrap_err();
        assert!(
            err.message.contains("CREDENTIAL_AVAMAR_AA1_URL"),
            "{}",
            err.message
        );

        let secrets = MockSecrets::new()
            .with("cred-a", [("TOKEN", "1")])
            .with("cred-b", [("token", "2")]);
        let resolved = resolve_credentials(&secrets, &ids(&["cred-a", "cred-b"]))
            .await
            .unwrap();
        assert!(!resolved.contains_key("token") && !resolved.contains_key("TOKEN"));
    }

    #[tokio::test]
    async fn a_credential_listed_twice_keeps_its_bare_names() {
        let secrets = MockSecrets::new().with("cred-gh", [("token", "t")]);
        let resolved = resolve_credentials(&secrets, &ids(&["cred-gh", "cred-gh"]))
            .await
            .unwrap();
        assert_eq!(resolved["token"], "t");
    }

    #[tokio::test]
    async fn no_credential_ids_resolve_to_an_empty_map() {
        let secrets = MockSecrets::new();
        let resolved = resolve_credentials(&secrets, &[])
            .await
            .expect("empty is fine");
        assert!(resolved.is_empty());
    }

    // A credential that fails stops the resolution and is named, instead of
    // a script starting with part of its credentials.
    #[tokio::test]
    async fn a_failing_credential_halts_and_names_itself() {
        let secrets = MockSecrets::new();
        let err = resolve_credentials(&secrets, &["cred-ghost".to_string()])
            .await
            .expect_err("mock knows no credentials");
        assert!(
            err.message.contains("cred-ghost"),
            "error was: {}",
            err.message
        );
    }

    #[tokio::test]
    async fn a_check_says_what_is_missing_and_never_a_value() {
        let secrets = MockSecrets::new().with("cred-gh", [("token", "s3cret")]);
        assert_eq!(check(&secrets, "cred-gh").await, None);
        let missing = check(&secrets, "cred-ghost").await.unwrap();
        assert!(missing.contains("cred-ghost"), "{missing}");
    }
}
