use std::collections::BTreeMap;

use http_rs::spec::Tls;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

// A runner: an automation controller that runs jobs, as the configuration of a
// service names it.
//
//   runners:
//     - name: ascender-prod
//       type: ascender
//       url: https://ascender.example.com
//       credential: cred-ascender
//
// The name is the key of the item, so it is not a field here: every function
// that needs it takes it as `id`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runner {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(rename = "type")]
    pub runner_type: RunnerType,
    // The controller's address, without /api.
    pub url: String,
    // A `token`, or a `username` and `password`.
    pub credential: String,
    #[serde(default)]
    pub tls: Option<Tls>,
}

// AWX has the same API, so it is the same type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerType {
    Ascender,
}

// serde takes a default from a function, not from a value.
fn yes() -> bool {
    true
}

impl Runner {
    // Everything wrong with this item on its own.
    pub fn errors(&self, id: &str) -> Vec<String> {
        let mut errors = Vec::new();
        match url::Url::parse(&self.url) {
            Ok(url) if !matches!(url.scheme(), "http" | "https") => errors.push(format!(
                "Runner '{id}': url must be an http:// or https:// address"
            )),
            Ok(url) if !url.username().is_empty() || url.password().is_some() => errors.push(
                format!("Runner '{id}': url holds a login: put it in the credential"),
            ),
            Ok(url) if url.query().is_some() || url.fragment().is_some() => errors.push(format!(
                "Runner '{id}': url is the controller's address, with no ? or #"
            )),
            Ok(_) => {}
            Err(e) => errors.push(format!("Runner '{id}': url: {e}")),
        }
        if let Some(tls) = &self.tls
            && tls.insecure_skip_verify
            && tls.ca_file.is_some()
        {
            errors.push(format!(
                "Runner '{id}': tls sets both ca_file and insecure_skip_verify: keep ca_file"
            ));
        }
        errors
    }

    // Every credential it reads: its own and the client certificate's.
    pub fn credentials(&self) -> Vec<&String> {
        std::iter::once(&self.credential)
            .chain(self.tls.iter().filter_map(|t| t.client_credential.as_ref()))
            .collect()
    }

    // The address with no slash at its end, to write paths after.
    pub fn base_url(&self) -> &str {
        self.url.trim_end_matches('/')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runner(yaml: &str) -> Runner {
        serde_saphyr::from_str(&format!("{{type: ascender, credential: cred-a, {yaml}}}")).unwrap()
    }

    #[test]
    fn the_address_is_a_plain_web_address() {
        let good = runner("url: 'https://ascender.example.com/'");
        assert!(good.enabled, "unless it says otherwise");
        assert!(good.errors("a").is_empty());
        assert_eq!(good.base_url(), "https://ascender.example.com");
        for (bad, why) in [
            ("ascender.example.com", "url: relative URL"),
            ("ftp://ascender.example.com", "http:// or https://"),
            ("https://user:pass@ascender.example.com", "holds a login"),
            ("https://ascender.example.com/?x=1", "no ? or #"),
        ] {
            let errors = runner(&format!("url: '{bad}'")).errors("a");
            assert_eq!(errors.len(), 1, "{bad}");
            assert!(errors[0].starts_with("Runner 'a': "), "{errors:?}");
            assert!(errors[0].contains(why), "{errors:?}");
        }
    }

    #[test]
    fn its_tls_brings_a_check_and_a_credential() {
        let r = runner(
            "url: 'https://a', tls: {ca_file: /ca.pem, insecure_skip_verify: true, client_credential: cred-b}",
        );
        assert_eq!(
            r.errors("a"),
            ["Runner 'a': tls sets both ca_file and insecure_skip_verify: keep ca_file"]
        );
        assert_eq!(r.credentials(), ["cred-a", "cred-b"]);
        assert_eq!(runner("url: 'https://a'").credentials(), ["cred-a"]);
    }

    #[test]
    fn a_typo_fails() {
        let typo = "{type: ascender, credential: c, url: 'https://a', enable: false}";
        assert!(serde_saphyr::from_str::<Runner>(typo).is_err());
    }
}
