use super::Permission;
use super::auth::ResolvedApiKey;
use crate::ldap::LdapConfig;

// From the API keys a service declares in its configuration to the keys the
// middleware checks.
//
// The definition of a key (its YAML fields, and what a restricted one lists)
// is the service's own. Reading the secrets is not, and neither is refusing a
// configuration that would leave the API less protected than it looks.

// One key as the configuration declares it, before its secret is read.
pub struct DeclaredApiKey<'a, P> {
    // Its `name` in the api_keys item, and its label: see ResolvedApiKey.
    pub id: &'a str,
    pub name: &'a str,
    // The environment variable with the secret. None when the definition names
    // none, which is refused here even if the service's validation missed it.
    pub env_var: Option<&'a str>,
    pub permissions: P,
}

// Turn the declared keys into runtime keys by reading each one's env var. A
// declared-but-missing env var is a hard error: the alternative (skip the key
// with a warn) means a typo silently locks a consumer out, or, when it was the
// only key, opens the API.
//
// `admin_key_var` is the service's own variable for one extra admin key, named
// "default". Unset or empty, there is none.
//
// Here rather than in a service's main, because a configuration reload has to
// do exactly this again, against the file it just accepted, and a second copy
// of the rules is a second set of rules.
pub fn resolve_api_keys<'a, P: Permission>(
    declared: impl IntoIterator<Item = DeclaredApiKey<'a, P>>,
    admin_key_var: &str,
) -> Result<Vec<ResolvedApiKey<P>>, String> {
    resolve_with(declared.into_iter().collect(), admin_key_var, |var| {
        std::env::var(var).ok()
    })
}

// The rules, with the environment passed in: a test can't change the real one
// without racing the other tests.
fn resolve_with<P: Permission>(
    mut declared: Vec<DeclaredApiKey<'_, P>>,
    admin_key_var: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Vec<ResolvedApiKey<P>>, String> {
    // Sorted so the order is deterministic in tests and logs
    declared.sort_by(|a, b| a.id.cmp(b.id));

    let mut keys = Vec::new();
    for key in declared {
        let id = key.id;
        let var = key
            .env_var
            .ok_or_else(|| format!("API key '{id}' names no env var for its secret"))?;
        let secret = env(var).ok_or_else(|| {
            format!("API key '{id}' expects the secret in env var '{var}', which is not set")
        })?;
        if secret.is_empty() {
            return Err(format!("API key '{id}': env var '{var}' is set but empty"));
        }
        keys.push(ResolvedApiKey {
            id: id.to_string(),
            name: key.name.to_string(),
            secret,
            permissions: key.permissions,
        });
    }

    if let Some(secret) = env(admin_key_var).filter(|secret| !secret.is_empty()) {
        keys.push(ResolvedApiKey {
            id: "default".to_string(),
            name: "default".to_string(),
            secret,
            permissions: P::admin(),
        });
    }

    Ok(keys)
}

// LDAP login without a single API key is refused outright. With no keys the
// middleware runs the API OPEN (every caller admin) and never consults a
// session, so an "LDAP-only" instance would show a sign-in page that anyone
// could walk past. A service checks it where its keys are resolved: at start-up
// (the process will not run) and before a reload is committed (it is refused).
pub fn ldap_requires_keys<R, P>(
    ldap: Option<&LdapConfig<R>>,
    keys: &[ResolvedApiKey<P>],
) -> Result<(), String> {
    if ldap.is_some() && keys.is_empty() {
        return Err(
            "server.ui.ldap is configured but no API key is: without one \
                    the API runs with no authentication at all, and the LDAP sign-in \
                    would protect nothing. Declare at least one key in api_keys.yaml \
                    (an admin key also stays the way in when the directory is down)"
                .to_string(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    enum Perm {
        Admin,
        Only(&'static str),
    }

    impl Permission for Perm {
        fn admin() -> Self {
            Perm::Admin
        }
    }

    const ADMIN_VAR: &str = "SERVICE_KEY";

    fn declared<'a>(id: &'a str, env_var: Option<&'a str>) -> DeclaredApiKey<'a, Perm> {
        DeclaredApiKey {
            id,
            name: "A label",
            env_var,
            permissions: Perm::Only("a"),
        }
    }

    // The keys as (id, name, secret, permissions): a ResolvedApiKey has no
    // Debug on purpose, since it would print the secret.
    type Row = (String, String, String, Perm);

    fn resolve(
        keys: Vec<DeclaredApiKey<'_, Perm>>,
        vars: &[(&str, &str)],
    ) -> Result<Vec<Row>, String> {
        let env = |name: &str| {
            let found = vars.iter().find(|(var, _)| *var == name);
            found.map(|(_, value)| value.to_string())
        };
        let keys = resolve_with(keys, ADMIN_VAR, env)?;
        Ok(keys
            .into_iter()
            .map(|k| (k.id, k.name, k.secret, k.permissions))
            .collect())
    }

    fn row(id: &str, name: &str, secret: &str, permissions: Perm) -> Row {
        (id.into(), name.into(), secret.into(), permissions)
    }

    #[test]
    fn each_key_gets_its_secret_in_the_order_of_the_ids() {
        let keys = vec![declared("key-b", Some("B")), declared("key-a", Some("A"))];
        assert_eq!(
            resolve(keys, &[("A", "secret-a"), ("B", "secret-b")]),
            Ok(vec![
                row("key-a", "A label", "secret-a", Perm::Only("a")),
                row("key-b", "A label", "secret-b", Perm::Only("a")),
            ])
        );
    }

    #[test]
    fn a_key_without_its_secret_fails_them_all_and_says_why() {
        let error = |var: Option<&str>| {
            let keys = vec![declared("key-a", Some("A")), declared("key-b", var)];
            resolve(keys, &[("A", "secret-a"), ("EMPTY", "")]).unwrap_err()
        };
        assert_eq!(
            error(Some("MISSING")),
            "API key 'key-b' expects the secret in env var 'MISSING', which is not set"
        );
        assert_eq!(
            error(Some("EMPTY")),
            "API key 'key-b': env var 'EMPTY' is set but empty"
        );
        assert_eq!(
            error(None),
            "API key 'key-b' names no env var for its secret"
        );
    }

    #[test]
    fn the_services_own_variable_adds_an_admin_key_last() {
        let keys = vec![declared("key-a", Some("A"))];
        assert_eq!(
            resolve(keys, &[("A", "secret-a"), (ADMIN_VAR, "secret-0")]),
            Ok(vec![
                row("key-a", "A label", "secret-a", Perm::Only("a")),
                row("default", "default", "secret-0", Perm::Admin),
            ])
        );
    }

    // An empty secret would be a key that an empty header matches.
    #[test]
    fn an_empty_admin_variable_adds_no_key() {
        assert_eq!(resolve(vec![], &[(ADMIN_VAR, "")]), Ok(vec![]));
        assert_eq!(resolve(vec![], &[]), Ok(vec![]));
    }

    // Cargo sets CARGO_PKG_NAME for every test it runs, so the real
    // environment can be read without changing it.
    #[test]
    fn the_secrets_come_from_the_environment() {
        let keys = vec![declared("key-a", Some("CARGO_PKG_NAME"))];
        let keys = resolve_api_keys(keys, "AUTH_RS_TEST_NOT_SET").ok().unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].secret, "auth-rs");
    }

    // An LDAP-only instance would run open (no key = no authentication), so
    // the combination is refused; one key is enough to close it.
    #[test]
    fn ldap_without_any_api_key_is_refused() {
        let ldap: LdapConfig<String> = serde_saphyr::from_str(
            "url: ldaps://x\nbind_credential: cred-ldap\nsearch_base: DC=x\n",
        )
        .unwrap();
        let key = ResolvedApiKey {
            id: "admin".to_string(),
            name: "admin".to_string(),
            secret: "s".to_string(),
            permissions: Perm::Admin,
        };

        assert_eq!(
            ldap_requires_keys::<_, Perm>(Some(&ldap), &[]).unwrap_err(),
            "server.ui.ldap is configured but no API key is: without one the API runs with no \
             authentication at all, and the LDAP sign-in would protect nothing. Declare at least \
             one key in api_keys.yaml (an admin key also stays the way in when the directory is \
             down)"
        );
        assert_eq!(ldap_requires_keys(Some(&ldap), &[key]), Ok(()));
        assert_eq!(ldap_requires_keys::<String, Perm>(None, &[]), Ok(()));
    }
}
