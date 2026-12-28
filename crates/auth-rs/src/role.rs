use serde::{Deserialize, Serialize};

// What an API key, or an access rule of the directory, is allowed: everything,
// or only what it lists. What a restricted one lists is the service's own, so
// only the role is here.
//
// `rename_all = "lowercase"` lets the YAML say `role: admin` instead of
// `role: Admin`: config files shouldn't care about Rust naming style.
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ApiKeyRole {
    Admin,
    // Restricted is the default: forgetting `role:` must never silently
    // hand out admin. #[default] marks which variant Default::default() picks.
    #[default]
    Restricted,
}

impl ApiKeyRole {
    // The role as the YAML writes it, for an answer that shows it.
    pub fn name(self) -> &'static str {
        match self {
            ApiKeyRole::Admin => "admin",
            ApiKeyRole::Restricted => "restricted",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Key {
        #[serde(default)]
        role: ApiKeyRole,
    }

    fn role(yaml: &str) -> Result<ApiKeyRole, String> {
        serde_saphyr::from_str::<Key>(yaml)
            .map(|key| key.role)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn a_role_nobody_wrote_is_restricted() {
        assert_eq!(role("{}"), Ok(ApiKeyRole::Restricted));
        assert_eq!(ApiKeyRole::default(), ApiKeyRole::Restricted);
    }

    #[test]
    fn a_role_is_shown_as_the_yaml_writes_it() {
        for name in ["admin", "restricted"] {
            assert_eq!(role(&format!("role: {name}")).unwrap().name(), name);
        }
    }

    // A typo must fail the load, never fall back to a role.
    #[test]
    fn an_unknown_role_is_refused() {
        for name in ["Admin", "root", "''"] {
            assert!(role(&format!("role: {name}")).is_err(), "{name}");
        }
    }
}
