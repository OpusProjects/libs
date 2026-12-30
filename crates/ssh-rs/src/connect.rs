use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use russh::client;
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tracing::{debug, warn};

use crate::known_hosts::{HostKeyCheck, KnownHosts};

// Who signs in, and with what.
#[derive(Clone)]
pub struct Login {
    pub user: String,
    pub secret: Secret,
}

#[derive(Clone)]
pub enum Secret {
    Key(Arc<PrivateKey>),
    Password(String),
}

// By hand: a derived one would print the password into any log line that
// holds a Login.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let with = match self.secret {
            Secret::Key(_) => "a key",
            Secret::Password(_) => "a password",
        };
        write!(f, "{} with {with}", self.user)
    }
}

// A private key as its file holds it (OpenSSH or PEM), with the passphrase of
// one that is encrypted.
pub fn read_key(text: &str, passphrase: Option<&str>) -> Result<Arc<PrivateKey>, String> {
    russh::keys::decode_secret_key(text, passphrase)
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

// How the host proves who it is. There is no default: whoever connects says
// which one it wants.
#[derive(Clone)]
pub enum HostKeys {
    // Only a host whose key is in this file. Any other is refused before
    // signing in, so it never sees a signature or a password.
    Known(Arc<KnownHosts>),
    // Any key is good: whoever answers on that address is trusted.
    AcceptAny,
}

// One host to sign in to.
#[derive(Clone)]
pub struct Endpoint {
    pub address: String,
    pub port: u16,
    pub login: Login,
    pub host_keys: HostKeys,
    // Also offer the SHA-1 algorithms, always last, for the servers of the
    // OpenSSH 5 era that know no others.
    pub legacy_algorithms: bool,
    // Ask a silent host for a sign of life this often, and give it up after
    // three without an answer. None: a connection cut without a word is only
    // noticed when something is written to it.
    pub keepalive: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConnectError {
    // Nothing useful answered there: another address of the host may.
    Unreachable(String),
    // Its key is not the recorded one, or none is recorded.
    HostKey(String),
    // It answered, and did not let us in.
    Login(String),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(why) | Self::HostKey(why) | Self::Login(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for ConnectError {}

// A signed-in session. Dropping it closes the connection, and the one of the
// jump host with it.
pub struct Session {
    pub(crate) handle: client::Handle<HostCheck>,
    // Kept only to stay open: the connection to the host runs inside it.
    _jump: Option<client::Handle<HostCheck>>,
}

impl Session {
    // Signs in to a host, straight or through a jump host.
    //
    // It has no time limit of its own: dropping the future gives up, so a
    // caller puts its own around it.
    pub async fn connect(
        endpoint: &Endpoint,
        jump: Option<&Endpoint>,
    ) -> Result<Self, ConnectError> {
        let Some(jump) = jump else {
            let handle = sign_in(endpoint, dial(endpoint).await?).await?;
            return Ok(Self {
                handle,
                _jump: None,
            });
        };
        let stream = dial(jump).await.map_err(ConnectError::at_jump)?;
        let through = sign_in(jump, stream).await.map_err(ConnectError::at_jump)?;
        let channel = through
            .channel_open_direct_tcpip(
                endpoint.address.clone(),
                u32::from(endpoint.port),
                "127.0.0.1",
                0,
            )
            .await
            .map_err(|e| {
                ConnectError::Unreachable(format!(
                    "Connection to {} through {} failed: {e}",
                    endpoint.address, jump.address
                ))
            })?;
        let handle = sign_in(endpoint, channel.into_stream()).await?;
        Ok(Self {
            handle,
            _jump: Some(through),
        })
    }

    // Tries the addresses of one host in order, each for at most `limit`, and
    // signs in to the first that answers. Only an address where nothing
    // answers moves on to the next one: a refused key or sign-in is the
    // answer of the host. The commands come after this, so no address is ever
    // tried once something was sent to run.
    pub async fn connect_first(
        endpoint: &Endpoint,
        addresses: &[String],
        jump: Option<&Endpoint>,
        limit: Duration,
    ) -> Result<Self, ConnectError> {
        let mut last = ConnectError::Unreachable("the host has no address".to_string());
        for address in addresses {
            let candidate = Endpoint {
                address: address.clone(),
                ..endpoint.clone()
            };
            let tried = tokio::time::timeout(limit, Self::connect(&candidate, jump)).await;
            last = match tried {
                Ok(Err(ConnectError::Unreachable(why))) => ConnectError::Unreachable(why),
                Ok(settled) => return settled,
                Err(_) => ConnectError::Unreachable(format!(
                    "Connection to {address} timed out after {}s",
                    limit.as_secs()
                )),
            };
            debug!(address = %address, error = %last, "no answer at this address");
        }
        Err(last)
    }

    // Whether the connection is known to be gone.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

impl ConnectError {
    // The same failure, saying that it was the jump host's.
    fn at_jump(self) -> Self {
        let text = |why: String| format!("Jump host: {why}");
        match self {
            Self::Unreachable(why) => Self::Unreachable(text(why)),
            Self::HostKey(why) => Self::HostKey(text(why)),
            Self::Login(why) => Self::Login(text(why)),
        }
    }
}

async fn dial(endpoint: &Endpoint) -> Result<TcpStream, ConnectError> {
    TcpStream::connect((endpoint.address.as_str(), endpoint.port))
        .await
        .map_err(|e| {
            ConnectError::Unreachable(format!("Connection to {} failed: {e}", endpoint.address))
        })
}

// The handshake and the sign-in, over a connection that is already open.
async fn sign_in(
    endpoint: &Endpoint,
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
) -> Result<client::Handle<HostCheck>, ConnectError> {
    let address = &endpoint.address;
    let refused = Arc::new(Mutex::new(None));
    let check = HostCheck {
        keys: endpoint.host_keys.clone(),
        address: address.clone(),
        port: endpoint.port,
        refused: Arc::clone(&refused),
    };
    let config = Arc::new(client_config(endpoint));
    let mut handle = client::connect_stream(config, stream, check)
        .await
        .map_err(|e| {
            // Our own check said no: a decision about this host, not a
            // network failure that another address could mend.
            match refused
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                Some(why) => ConnectError::HostKey(why),
                None => ConnectError::Unreachable(format!("Connection to {address} failed: {e}")),
            }
        })?;
    let failed = sign_in_failed(address);
    let user = &endpoint.login.user;
    let key = match &endpoint.login.secret {
        Secret::Key(key) => key,
        Secret::Password(password) => {
            let answer = handle.authenticate_password(user, password).await;
            return if answer.map_err(&failed)?.success() {
                Ok(handle)
            } else {
                Err(ConnectError::Login(format!(
                    "Password authentication rejected by {address}"
                )))
            };
        }
    };
    // Other keys (ed25519, ecdsa) have no signature hash to agree on, and
    // skipping the question also skips its wait of up to 1 s for an answer.
    let hashes = if key.algorithm().is_rsa() {
        rsa_hashes(handle.best_supported_rsa_hash().await.map_err(&failed)?)
    } else {
        vec![None]
    };
    for hash in hashes {
        let signed = PrivateKeyWithHashAlg::new(Arc::clone(key), hash);
        let answer = handle.authenticate_publickey(user, signed).await;
        if answer.map_err(&failed)?.success() {
            return Ok(handle);
        }
        debug!(address = %address, hash = ?hash, "key rejected with this signature hash");
    }
    Err(ConnectError::Login(format!(
        "Public key authentication rejected by {address}"
    )))
}

// The connection broke while signing in.
fn sign_in_failed(address: &str) -> impl Fn(russh::Error) -> ConnectError {
    move |why| ConnectError::Login(format!("Auth to {address} failed: {why}"))
}

// The algorithms to offer. By default no SHA-1; the legacy ones go at the
// end, so that a modern server still picks a modern one.
fn client_config(endpoint: &Endpoint) -> client::Config {
    let mut config = client::Config::default();
    config.keepalive_interval = endpoint.keepalive;
    config.keepalive_max = 3;
    if endpoint.legacy_algorithms {
        let mut kex = config.preferred.kex.to_vec();
        kex.extend_from_slice(&[
            russh::kex::DH_GEX_SHA1,
            russh::kex::DH_G14_SHA1,
            russh::kex::DH_G1_SHA1,
        ]);
        config.preferred.kex = kex.into();
        let mut mac = config.preferred.mac.to_vec();
        mac.extend_from_slice(&[russh::mac::HMAC_SHA1_ETM, russh::mac::HMAC_SHA1]);
        config.preferred.mac = mac.into();
    }
    config
}

// Which RSA signature hashes to try, in order. What the server advertised is
// trusted, whether that is a modern hash or only ssh-rsa. A server that says
// nothing (before OpenSSH 7.2) mostly still takes SHA-256, and SHA-1 is the
// last resort. Always signing with SHA-1 would lock us out of every modern
// host, where the same key works with the OpenSSH client.
fn rsa_hashes(advertised: Option<Option<HashAlg>>) -> Vec<Option<HashAlg>> {
    match advertised {
        Some(hash) => vec![hash],
        None => vec![Some(HashAlg::Sha256), None],
    }
}

// Checks the key of a host during the handshake.
pub(crate) struct HostCheck {
    keys: HostKeys,
    // The key arrives without saying whose it is.
    address: String,
    port: u16,
    // Why it was refused: the handshake only fails with "unknown key".
    refused: Arc<Mutex<Option<String>>>,
}

impl HostCheck {
    fn why_not(&self, offered: &PublicKeyOrCertificate) -> Option<String> {
        let HostKeys::Known(known) = &self.keys else {
            return None;
        };
        let address = &self.address;
        // known_hosts is about plain keys. Trusting a certificate needs an
        // authority to trust, which this crate has no way to be told, so one
        // is refused whole and not half checked.
        let PublicKeyOrCertificate::PublicKey { key, .. } = offered else {
            return Some(format!(
                "Host key verification failed for {address}: it offered a certificate, and only plain keys are checked"
            ));
        };
        let offered = key.fingerprint(HashAlg::Sha256);
        match known.check(address, self.port, key) {
            HostKeyCheck::Known => None,
            HostKeyCheck::Unknown => Some(format!(
                "Host key verification failed for {address}: no recorded key (it offered {offered})"
            )),
            HostKeyCheck::Changed { expected } => Some(format!(
                "Host key verification failed for {address}: the key CHANGED, offered {offered}, recorded {}",
                expected.join(", ")
            )),
        }
    }
}

impl client::Handler for HostCheck {
    type Error = russh::Error;

    // Ok(false) ends the handshake BEFORE the sign-in: a host that is not who
    // it should be never sees a signature of our key.
    async fn check_server_key(
        &mut self,
        offered: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let Some(why) = self.why_not(offered) else {
            return Ok(true);
        };
        warn!("{why}");
        *self.refused.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(legacy_algorithms: bool) -> Endpoint {
        Endpoint {
            address: "web01.example.com".to_string(),
            port: 22,
            login: Login {
                user: "ops".to_string(),
                secret: Secret::Password("hunter22".to_string()),
            },
            host_keys: HostKeys::AcceptAny,
            legacy_algorithms,
            keepalive: Some(Duration::from_secs(15)),
        }
    }

    #[test]
    fn the_advertised_rsa_hash_is_trusted() {
        assert_eq!(
            rsa_hashes(Some(Some(HashAlg::Sha512))),
            [Some(HashAlg::Sha512)]
        );
        // An old server that only advertises ssh-rsa: SHA-1, and only that.
        assert_eq!(rsa_hashes(Some(None)), [None]);
        assert_eq!(rsa_hashes(None), [Some(HashAlg::Sha256), None]);
    }

    #[test]
    fn legacy_algorithms_are_offered_only_when_asked_and_last() {
        let modern = client_config(&endpoint(false));
        assert!(!modern.preferred.kex.contains(&russh::kex::DH_G14_SHA1));
        assert!(!modern.preferred.mac.contains(&russh::mac::HMAC_SHA1));
        let legacy = client_config(&endpoint(true));
        assert!(legacy.preferred.kex.contains(&russh::kex::DH_G14_SHA1));
        assert!(legacy.preferred.mac.contains(&russh::mac::HMAC_SHA1));
        assert_eq!(legacy.preferred.kex.first(), modern.preferred.kex.first());
        assert_eq!(legacy.preferred.mac.first(), modern.preferred.mac.first());
    }

    #[test]
    fn a_broken_sign_in_says_where() {
        let why = sign_in_failed("web01.example.com")(russh::Error::Disconnect);
        assert!(
            why.to_string()
                .starts_with("Auth to web01.example.com failed: ")
        );
    }

    #[test]
    fn a_login_never_prints_its_secret() {
        let mut login = endpoint(false).login;
        assert_eq!(format!("{login:?}"), "ops with a password");
        let pair = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[7; 32]);
        login.secret = Secret::Key(Arc::new(PrivateKey::from(pair)));
        assert_eq!(format!("{login:?}"), "ops with a key");
    }

    #[test]
    fn only_the_recorded_key_is_a_known_host() {
        // Made for this test, by an authority that no longer exists.
        let certificate = "ssh-ed25519-cert-v01@openssh.com AAAAIHNzaC1lZDI1NTE5LWNlcnQtdjAxQG9wZW5zc2guY29tAAAAIHcPTvpTlqIZlL3GrI32SVEzW6yE/zkamZ6xQyM9mvHIAAAAIFjb4I3RwxAnShsFNuZoqZsFPsOsX8z9ahtCZPfeFL9nAAAAAAAAAAAAAAACAAAABXdlYjAxAAAAFQAAABF3ZWIwMS5leGFtcGxlLmNvbQAAAAAAAAAA//////////8AAAAAAAAAAAAAAAAAAAAzAAAAC3NzaC1lZDI1NTE5AAAAII5xya/hzwco8NZUCJWnZn+Y4i5umWaMRbcmFKhqoSM0AAAAUwAAAAtzc2gtZWQyNTUxOQAAAEDXv9URHpbYWWZ29VK8YNqZbdVTHfgXSls5xw8vM8aXLccl8Nzu+1a1CxYR5fG3icyT6USjqm0HMwZlnNJKtSUL host";
        let offered = PublicKeyOrCertificate::Certificate(certificate.parse().unwrap());
        let check = |keys| HostCheck {
            keys,
            address: "web01.example.com".to_string(),
            port: 22,
            refused: Arc::default(),
        };
        let recorded = |file: &str| check(HostKeys::Known(Arc::new(KnownHosts::parse(file))));
        let why = recorded("").why_not(&offered).unwrap();
        assert!(why.contains("offered a certificate"), "{why}");
        assert_eq!(check(HostKeys::AcceptAny).why_not(&offered), None);

        let plain = |seed: u8| {
            let pair = russh::keys::ssh_key::private::Ed25519Keypair::from_seed(&[seed; 32]);
            PrivateKey::from(pair).public_key().clone()
        };
        let offered = PublicKeyOrCertificate::PublicKey {
            key: plain(1),
            hash_alg: None,
        };
        let line = |seed| format!("web01.example.com {}", plain(seed).to_openssh().unwrap());
        assert_eq!(recorded(&line(1)).why_not(&offered), None);
        let why = recorded(&line(2)).why_not(&offered).unwrap();
        assert!(why.contains("the key CHANGED"), "{why}");
        let why = recorded("").why_not(&offered).unwrap();
        assert!(why.contains("no recorded key"), "{why}");
    }
}
