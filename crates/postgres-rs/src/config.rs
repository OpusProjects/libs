use serde::Deserialize;

// Where the database is: the `database` section of a service's configuration.
//
//   database:
//     host: db.example.com
//     name: my_service
//     credential: cred-db
//
// It holds no secret, only the name of the credential, so it can be shown.
#[derive(Deserialize, Clone, PartialEq, Debug)]
#[serde(deny_unknown_fields)]
pub struct DatabaseConfig {
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub name: String,
    // A credential with `username` and `password`.
    pub credential: String,
    // How the connection is protected. The safe one is the default: a database
    // beside the service, on a network of its own, says `disable`.
    #[serde(default)]
    pub tls: DatabaseTls,
    // A PEM bundle of the CA that signed the database's certificate, trusted
    // beside the system's.
    #[serde(default)]
    pub ca_file: Option<String>,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    // How long the start waits for a database that is starting too.
    #[serde(default = "default_wait_seconds")]
    pub wait_seconds: u64,
}

// The names are PostgreSQL's own, as in `sslmode`.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DatabaseTls {
    // Encrypted, by a server whose certificate is trusted and names this host.
    #[default]
    VerifyFull,
    // The same, whatever host the certificate names.
    VerifyCa,
    // Encrypted, by whoever answers.
    Require,
    // Not encrypted.
    Disable,
}

impl DatabaseTls {
    // Whether the certificate of the server is looked at.
    fn verifies(self) -> bool {
        matches!(self, DatabaseTls::VerifyFull | DatabaseTls::VerifyCa)
    }
}

// serde takes a default from a function, not from a value.
fn default_port() -> u16 {
    5432
}

fn default_max_connections() -> u32 {
    10
}

fn default_wait_seconds() -> u64 {
    30
}

impl DatabaseConfig {
    // Everything wrong with the section on its own. That its credential exists
    // is for the service to check, which knows them all.
    pub fn errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (key, value) in [("host", &self.host), ("name", &self.name)] {
            if value.trim().is_empty() {
                errors.push(format!("database.{key} is empty"));
            }
        }
        if self.max_connections == 0 {
            errors.push("database.max_connections must be at least 1".to_string());
        }
        // Whoever writes a ca_file believes that the certificate is checked.
        if self.ca_file.is_some() && !self.tls.verifies() {
            errors.push(
                "database.ca_file is only used with tls: verify-full or verify-ca".to_string(),
            );
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(yaml: &str) -> DatabaseConfig {
        serde_saphyr::from_str(yaml).unwrap()
    }

    #[test]
    fn a_short_section_gets_the_safe_defaults() {
        let config = section("{host: db, name: x, credential: cred-db}");
        assert_eq!(config.port, 5432);
        assert_eq!(config.tls, DatabaseTls::VerifyFull);
        assert_eq!(config.ca_file, None);
        assert_eq!((config.max_connections, config.wait_seconds), (10, 30));
        assert!(config.errors().is_empty());
    }

    #[test]
    fn a_typo_fails_and_every_problem_is_told() {
        let typo = "{host: db, name: x, credential: c, max_conections: 5}";
        assert!(serde_saphyr::from_str::<DatabaseConfig>(typo).is_err());

        let config = section(
            "{host: '', name: ' ', credential: c, max_connections: 0, tls: require, ca_file: /ca.pem}",
        );
        assert_eq!(
            config.errors(),
            [
                "database.host is empty",
                "database.name is empty",
                "database.max_connections must be at least 1",
                "database.ca_file is only used with tls: verify-full or verify-ca",
            ]
        );
        let config =
            section("{host: db, name: x, credential: c, tls: verify-ca, ca_file: /ca.pem}");
        assert!(config.errors().is_empty());
    }
}
