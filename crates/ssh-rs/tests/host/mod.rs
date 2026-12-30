// Each test binary uses a part of this.
#![allow(dead_code)]

// A host to connect to, inside the tests: an SSH server on 127.0.0.1 that
// really runs the command lines it is sent, with /bin/sh. The crate that gives
// the client gives the server too, so the suite needs no sshd.

use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use russh::server::{self, Auth, ChannelOpenHandle, Handle, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, ChannelMsg, Disconnect, Sig};
use ssh_rs::{Endpoint, HostKeys, KnownHosts, Login, Secret, read_key};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

// Throwaway keys made for these tests, used nowhere else.
pub const SERVER_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACDhXpyWLi2wWMSPEx5M1GOaUCRN6ocbHCZqLPBsK8DBfgAAAJALsGiWC7Bo
lgAAAAtzc2gtZWQyNTUxOQAAACDhXpyWLi2wWMSPEx5M1GOaUCRN6ocbHCZqLPBsK8DBfg
AAAEBecxz3ZIEBWwCpvY3eQmpr+uBqXd7SvppNFYxl1dh3AeFenJYuLbBYxI8THkzUY5pQ
JE3qhxscJmos8GwrwMF+AAAACHNlcnZlci1hAQIDBAU=
-----END OPENSSH PRIVATE KEY-----
";
pub const CLIENT_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW
QyNTUxOQAAACCAbvPBCfv9z+2Mlf7HpnborFYTssGe5bv7usZrcaznqQAAAJBGY6f/RmOn
/wAAAAtzc2gtZWQyNTUxOQAAACCAbvPBCfv9z+2Mlf7HpnborFYTssGe5bv7usZrcaznqQ
AAAEAGYVDfrqvQJMIUSZeYVFxPvopR5eDZnxHsXBkani1C54Bu88EJ+/3P7YyV/semduis
VhOywZ7lu/u6xmtxrOepAAAABmNsaWVudAECAwQFBgc=
-----END OPENSSH PRIVATE KEY-----
";
pub const RSA_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----
b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAABFwAAAAdzc2gtcn
NhAAAAAwEAAQAAAQEAvwLSFN3vh03/G0TwUKnQM69J6L5WMnGSmq9n/rHRTlUhrOG3y+Ud
FYkyU2ETlugC22EUufJ66xbtS58cpNpgqTbU9qX2MgYALnwEym316wUtReMeZSmzPtsspE
OFrmu1KLPS9/mUuF9goNaoy+XhOJZeX0xcoCCd9S8Uyd7NrP3XRntbc/P69GTLa4slp1UQ
TAr+0wZDB2KaA3I2zrbVW/p9WFQxGrM6yaZR6WQmH5PFTUMkiAJa+EozUXLF2wq+TZjUOu
QHZpVWqJuNiQLwzb0o7yJfEHrpNWBo9bA4O+o5+K5odaGRtcN3U8jSNlsiDi0piTZhGPb/
zBUJYgg0+wAAA8BhUQZJYVEGSQAAAAdzc2gtcnNhAAABAQC/AtIU3e+HTf8bRPBQqdAzr0
novlYycZKar2f+sdFOVSGs4bfL5R0ViTJTYROW6ALbYRS58nrrFu1Lnxyk2mCpNtT2pfYy
BgAufATKbfXrBS1F4x5lKbM+2yykQ4Wua7Uos9L3+ZS4X2Cg1qjL5eE4ll5fTFygIJ31Lx
TJ3s2s/ddGe1tz8/r0ZMtriyWnVRBMCv7TBkMHYpoDcjbOttVb+n1YVDEaszrJplHpZCYf
k8VNQySIAlr4SjNRcsXbCr5NmNQ65AdmlVaom42JAvDNvSjvIl8Qeuk1YGj1sDg76jn4rm
h1oZG1w3dTyNI2WyIOLSmJNmEY9v/MFQliCDT7AAAAAwEAAQAAAQAAta55JF/09T266LUp
34+l+YNBSZ/BXTmpuHge8qMv8tIGten8aHQEtfdJZwVvHJqSHRi6HiQFxpaIHuW42RTd3B
XLes9g3TPX+F7+L41n26OQ7GibAJ4pYCAY1iVjggPwzEY+5J8AVl5iCpoi884z6x8bpIl9
kNF1bUDbBShneaJTTGnssNwRt4dgI3ElKLm2GOkQq+0rE2qcDmpCswulweOMkW2BZ5wZDY
Xm+96jQImuS/DT/8qZTdPIzeGs0GSzmxraI2vN0dqHDzZBzaOjFLoNnFF0RCdZZGObaFYL
H2CDz0MWNMPPjeIQmSGcIXzTGIhPPknBaHPQZfZ3nskFAAAAgQC3EKaMSeq6myANM93eVD
/3jRqjGolFTHHRuPSZrIK8RrYxhdV31vtZjq8mOkaOC7ciUX5ksjwwj4bArPb+ehVKN49P
AaCLQAH+e3E/hgb5OhJ6mW7lNC70kG6a3bD6667LlMv3j3HWJ1Bmru8HDxiTGsaeoPq/GP
3zfDw3LOMgfgAAAIEA6eoJF/8xUJM21pripdqrL23LxLCBlqxHywlMc3VSloB+I6K8IfbQ
VytDuP874bF+ja8dwAVdYEgHpUDcw636i57UrPU/h4KAoU8cg3EdEBznrGU3hlGvIsIxjc
qOr+ezOAQ5Muapcw+MyBvB4D7UOgzPrntgoXdwMnM+INXeNt8AAACBANELxI8KzW5ff9z7
9Gw+WAKyfRXHD54pE8elfTdmvLf31WREmY8Nr+WM6TciHibdVv8FDI4Z6TaDp+pxqPRNlS
zmsL91t3v1QyCtWej11rIzV7YB55/ibY80512/bc5JQm2FQDnMGkU2kX/ts6vHECb/aaum
s5TYgMlMdUaOAFFlAAAABHRlc3QBAgMEBQY=
-----END OPENSSH PRIVATE KEY-----
";
// Not the key of the server: what a file holds after a host was reinstalled.
pub const OTHER_PUBLIC: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKz+d7teqxdefYuytF921PeNhFlO0SDtXy57BMwsJWLh";

#[derive(Clone, Default)]
pub struct Host {
    // Sign-ins it was asked for, with a key or a password.
    pub sign_ins: Arc<AtomicUsize>,
    // Accepts nobody.
    pub closed: bool,
    // Refuses every command.
    pub closed_to_commands: bool,
    // Ends the connection this long after a command arrived.
    pub cut_after: Option<Duration>,
    // A directory put first on PATH: where a test leaves its own programs.
    pub path: Option<String>,
    // The temporary directory of what runs there.
    pub tmp: Option<String>,
}

impl Host {
    pub async fn start(self) -> SocketAddr {
        let mut config = server::Config::default();
        config.keys = vec![russh::keys::decode_secret_key(SERVER_KEY, None).unwrap()];
        config.auth_rejection_time = Duration::from_millis(1);
        // A test may move the clock.
        config.inactivity_timeout = None;
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let handler = Connection {
                    host: self.clone(),
                    channel: None,
                };
                let config = Arc::clone(&config);
                tokio::spawn(async move {
                    if let Ok(session) = server::run_stream(config, socket, handler).await {
                        let _ = session.await;
                    }
                });
            }
        });
        address
    }
}

struct Connection {
    host: Host,
    channel: Option<Channel<Msg>>,
}

impl Connection {
    fn sign_in(&self) -> Auth {
        self.host.sign_ins.fetch_add(1, Ordering::SeqCst);
        if self.host.closed {
            Auth::reject()
        } else {
            Auth::Accept
        }
    }
}

impl server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _user: &str,
        _key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        Ok(self.sign_in())
    }

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        let answer = self.sign_in();
        Ok(if password == "hunter22" {
            answer
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        self.channel = Some(channel);
        Ok(())
    }

    // Being a jump host.
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _from: &str,
        _from_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // Refused by dropping the reply.
        let Ok(mut to) = TcpStream::connect((host, port as u16)).await else {
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut to).await;
        });
        Ok(())
    }

    // A few command lines play a part; any other is run.
    async fn exec_request(
        &mut self,
        id: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(command).into_owned();
        let handle = session.handle();
        if let Some(after) = self.host.cut_after {
            let handle = handle.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                cut(&handle).await;
            });
        }
        match command.as_str() {
            _ if self.host.closed_to_commands => return session.channel_failure(id),
            "play refused" => return session.channel_failure(id),
            "play no status" => {
                session.channel_success(id)?;
                return session.close(id);
            }
            "play lost" => {
                tokio::spawn(async move { cut(&handle).await });
                return Ok(());
            }
            "play status lost" => {
                tokio::spawn(async move {
                    let _ = handle.exit_status_request(id, 0).await;
                    cut(&handle).await;
                });
                return Ok(());
            }
            "play not closed" => {
                tokio::spawn(async move {
                    let _ = handle.exit_status_request(id, 3).await;
                    let _ = handle.eof(id).await;
                    cut(&handle).await;
                });
                return Ok(());
            }
            "play signal" => {
                tokio::spawn(async move {
                    let _ = handle
                        .exit_signal_request(id, Sig::KILL, false, String::new(), String::new())
                        .await;
                    let _ = handle.close(id).await;
                });
                return Ok(());
            }
            _ => {}
        }
        session.channel_success(id)?;
        let channel = self.channel.take().expect("a session was opened");
        let mut child = tokio::process::Command::new("/bin/sh");
        child.arg("-c").arg(command);
        if let Some(path) = &self.host.path {
            let rest = std::env::var("PATH").unwrap();
            child.env("PATH", format!("{path}:{rest}"));
        }
        if let Some(tmp) = &self.host.tmp {
            child.env("TMPDIR", tmp);
        }
        child
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        tokio::spawn(run(child, channel, id, handle));
        Ok(())
    }
}

async fn cut(handle: &Handle) {
    let _ = handle
        .disconnect(Disconnect::ByApplication, String::new(), String::new())
        .await;
}

// As sshd does: the status when the program ends, and the channel closed once
// nobody holds its output.
async fn run(
    mut command: tokio::process::Command,
    mut channel: Channel<Msg>,
    id: ChannelId,
    handle: Handle,
) {
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take();
    tokio::spawn(async move {
        while let Some(message) = channel.wait().await {
            match (message, &mut stdin) {
                (ChannelMsg::Data { data }, Some(to)) => {
                    let _ = to.write_all(&data).await;
                }
                (ChannelMsg::Eof, _) => stdin = None,
                _ => {}
            }
        }
    });
    let out = tokio::spawn(copy(child.stdout.take().unwrap(), id, handle.clone(), None));
    let err = tokio::spawn(copy(
        child.stderr.take().unwrap(),
        id,
        handle.clone(),
        Some(1),
    ));
    let status = child.wait().await.unwrap();
    let _ = handle
        .exit_status_request(id, status.code().unwrap_or(255) as u32)
        .await;
    let _ = (out.await, err.await);
    let _ = handle.eof(id).await;
    let _ = handle.close(id).await;
}

async fn copy(
    mut from: impl AsyncRead + Unpin,
    id: ChannelId,
    handle: Handle,
    extended: Option<u32>,
) {
    let mut buffer = [0u8; 4096];
    while let Ok(n @ 1..) = from.read(&mut buffer).await {
        let data = buffer[..n].to_vec();
        let _ = match extended {
            Some(code) => handle.extended_data(id, code, data).await,
            None => handle.data(id, data).await,
        };
    }
}

pub fn key_login(key: &str) -> Login {
    Login {
        user: "tester".to_string(),
        secret: Secret::Key(read_key(key, None).unwrap()),
    }
}

// An endpoint for this host whose recorded key is the one given.
pub fn endpoint_with(address: SocketAddr, public: &str) -> Endpoint {
    let line = format!("[127.0.0.1]:{} {public}\n", address.port());
    Endpoint {
        address: "127.0.0.1".to_string(),
        port: address.port(),
        login: key_login(CLIENT_KEY),
        host_keys: HostKeys::Known(Arc::new(KnownHosts::parse(&line))),
        legacy_algorithms: false,
        keepalive: Some(Duration::from_secs(15)),
    }
}

pub fn endpoint(address: SocketAddr) -> Endpoint {
    let key = russh::keys::decode_secret_key(SERVER_KEY, None).unwrap();
    endpoint_with(address, &key.public_key().to_openssh().unwrap())
}
