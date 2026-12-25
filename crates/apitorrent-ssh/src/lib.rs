//! Another machine over SSH, as an import sees it ([`Machine`]): its files over SFTP, and what
//! listens there through the same connection. Nothing is installed or run there, no root is
//! needed, and nothing is written.
//!
//! The server's key is checked before anything is sent to it. [`connect`] without a known
//! fingerprint gives back the one it found ([`ConnectError::NewHost`]) for the user to confirm,
//! and has sent no login by then.
//!
//! It opens no listening port on this machine: others with an account here could use one to
//! reach a client there that asks for no login.

mod key;
mod sftp;

use apitorrent_text::{Text, text};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use apitorrent_import::machine::{
    Answer, Contents, Entry, Listener, Machine, MachineError, Stat, Stream,
};
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelOpenFailure, Disconnect, MethodKind};
use tokio::time::timeout;

pub use key::MoveKey;
use sftp::Files;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Signing in: some servers wait a few seconds before they refuse.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
/// A quiet connection is asked this often whether it still stands, and given up after
/// [`KEEPALIVES`] without an answer.
const KEEPALIVE: Duration = Duration::from_secs(15);
const KEEPALIVES: usize = 4;
/// What may be on its way here at once. A gigabit line with 150 ms there and back holds 19 MB.
const WINDOW: u32 = 32 * 1024 * 1024;

/// Which machine, and as whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub username: String,
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.username, self.host)?;
        if self.port != 22 {
            write!(f, ":{}", self.port)?;
        }
        Ok(())
    }
}

/// How to sign in.
#[derive(Clone)]
pub enum Login {
    Password(String),
    Key(MoveKey),
}

impl fmt::Debug for Login {
    /// Says which kind, never what it is.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Password(_) => "Password",
            Self::Key(_) => "Key",
        })
    }
}

/// Why there is no connection.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum ConnectError {
    /// Nobody has confirmed this machine's key yet. The login wasn't sent.
    NewHost {
        fingerprint: String,
    },
    /// It has another key than the one confirmed before. The login wasn't sent.
    ChangedHost {
        fingerprint: String,
    },
    Refused,
    NoPasswords,
    /// It wants something more than the login, such as a one-time code.
    NeedsMore,
    NoFiles(Text),
    Unreachable(Text),
}

impl ConnectError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NewHost { fingerprint } => {
                text!("its key hasn't been confirmed yet"; fingerprint)
            }
            Self::ChangedHost { fingerprint } => text!(
                "its key isn't the one confirmed before (it is {fingerprint} now). It may have been set up again, or this may be another machine",
                fingerprint
            ),
            Self::Refused => text!("it refused that login"),
            Self::NoPasswords => text!("it doesn't take a password from this account, only a key"),
            Self::NeedsMore => text!("it asks for more than a password or a key"),
            Self::NoFiles(why) => {
                text!("it lets this account in, but not to its files (SFTP)"; why)
            }
            Self::Unreachable(why) => text!("couldn't connect"; why),
        }
    }
}

apitorrent_text::told!(ConnectError);

/// A connection to a machine, signed in.
pub struct Ssh {
    name: String,
    handle: Handle<Checker>,
    files: Files,
    /// The part for files broke, though the connection itself may look fine.
    broken: AtomicBool,
}

impl fmt::Debug for Ssh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ssh")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Connect to `target` and sign in. `known` is the key's fingerprint the user confirmed.
///
/// # Errors
///
/// See [`ConnectError`]. A refused login isn't tried again: servers ban addresses for that.
pub async fn connect(
    target: &Target,
    known: Option<&str>,
    login: &Login,
) -> Result<Ssh, ConnectError> {
    let config = client::Config {
        window_size: WINDOW,
        keepalive_interval: Some(KEEPALIVE),
        keepalive_max: KEEPALIVES,
        nodelay: true,
        ..client::Config::default()
    };
    let checker = Checker {
        known: known.map(str::to_owned),
    };
    let address = (target.host.as_str(), target.port);
    let mut handle = timeout(
        CONNECT_TIMEOUT,
        client::connect(Arc::new(config), address, checker),
    )
    .await
    .map_err(|_| ConnectError::Unreachable(text!("no answer")))?
    .map_err(|e| match e {
        CheckError::Key(e) => e,
        CheckError::Ssh(e) => ConnectError::Unreachable(Text::of(&e)),
    })?;
    timeout(LOGIN_TIMEOUT, sign_in(&mut handle, target, login))
        .await
        .map_err(|_| ConnectError::Unreachable(text!("no answer to the login")))??;
    let files = timeout(CONNECT_TIMEOUT, Files::open(&handle))
        .await
        .map_err(|_| ConnectError::NoFiles(text!("no answer")))?
        .map_err(ConnectError::NoFiles)?;
    Ok(Ssh {
        name: target.to_string(),
        handle,
        files,
        broken: AtomicBool::new(false),
    })
}

async fn sign_in(
    handle: &mut Handle<Checker>,
    target: &Target,
    login: &Login,
) -> Result<(), ConnectError> {
    let broke = |e: russh::Error| ConnectError::Unreachable(Text::of(&e));
    let user = target.username.as_str();
    let answer = match login {
        Login::Key(key) => {
            let key = PrivateKeyWithHashAlg::new(key.private(), None);
            handle.authenticate_publickey(user, key).await
        }
        Login::Password(password) => handle.authenticate_password(user, password.as_str()).await,
    }
    .map_err(broke)?;
    let AuthResult::Failure {
        remaining_methods,
        partial_success,
    } = answer
    else {
        return Ok(());
    };
    if partial_success {
        return Err(ConnectError::NeedsMore);
    }
    let Login::Password(password) = login else {
        return Err(ConnectError::Refused);
    };
    if remaining_methods.contains(&MethodKind::Password) {
        return Err(ConnectError::Refused);
    }
    // Some servers ask for the password as a question instead.
    if !remaining_methods.contains(&MethodKind::KeyboardInteractive) {
        return Err(ConnectError::NoPasswords);
    }
    let mut answer = handle
        .authenticate_keyboard_interactive_start(user, None)
        .await
        .map_err(broke)?;
    let mut given = false;
    loop {
        let responses = match answer {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure {
                partial_success: true,
                ..
            } => return Err(ConnectError::NeedsMore),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Err(ConnectError::Refused),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => match &prompts[..] {
                [] => Vec::new(),
                // One hidden question, once, is the password.
                [only] if !only.echo && !given => {
                    given = true;
                    vec![password.clone()]
                }
                // Asked again: it was wrong. Anything else is more than a password.
                [only] if !only.echo && only.prompt.to_lowercase().contains("password") => {
                    return Err(ConnectError::Refused);
                }
                _ => return Err(ConnectError::NeedsMore),
            },
        };
        answer = handle
            .authenticate_keyboard_interactive_respond(responses)
            .await
            .map_err(broke)?;
    }
}

impl Ssh {
    /// Say goodbye. Dropping it closes the connection too.
    pub async fn close(self) {
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "", "")
            .await;
    }

    /// An error as it is, unless what is behind it is that the connection broke.
    fn told(&self, e: MachineError) -> MachineError {
        let e = match e {
            MachineError::Other(why) if self.handle.is_closed() => MachineError::Lost(why),
            e => e,
        };
        if matches!(e, MachineError::Lost(_)) {
            self.broken.store(true, Ordering::Relaxed);
        }
        e
    }
}

impl Machine for Ssh {
    fn name(&self) -> &str {
        &self.name
    }

    fn connected(&self) -> bool {
        !self.handle.is_closed() && !self.broken.load(Ordering::Relaxed)
    }

    fn home(&self) -> Answer<'_, String> {
        Box::pin(async { self.files.home().await.map_err(|e| self.told(e)) })
    }

    fn stat<'a>(&'a self, path: &'a str) -> Answer<'a, Option<Stat>> {
        Box::pin(async move {
            match self.files.stat(path).await {
                Ok(stat) => Ok(Some(stat)),
                Err(MachineError::NotThere(_)) => Ok(None),
                Err(e) => Err(self.told(e)),
            }
        })
    }

    fn list<'a>(&'a self, path: &'a str) -> Answer<'a, Vec<Entry>> {
        Box::pin(async move { self.files.list(path).await.map_err(|e| self.told(e)) })
    }

    fn read_link<'a>(&'a self, path: &'a str) -> Answer<'a, String> {
        Box::pin(async move { self.files.read_link(path).await.map_err(|e| self.told(e)) })
    }

    fn read<'a>(&'a self, path: &'a str, from: u64, len: Option<u64>) -> Answer<'a, Contents> {
        Box::pin(async move {
            let contents = self.files.read(path, from, len).await;
            contents.map_err(|e| self.told(e))
        })
    }

    fn dial<'a>(&'a self, to: &'a Listener) -> Answer<'a, Box<dyn Stream>> {
        Box::pin(async move {
            let open = async {
                match to {
                    Listener::Tcp { host, port } => {
                        let port = u32::from(*port);
                        self.handle
                            .channel_open_direct_tcpip(host.as_str(), port, "127.0.0.1", 0)
                            .await
                    }
                    Listener::Unix { path } => {
                        self.handle
                            .channel_open_direct_streamlocal(path.as_str())
                            .await
                    }
                }
            };
            let channel = timeout(DIAL_TIMEOUT, open)
                .await
                .map_err(|_| self.told(MachineError::Other(text!("no answer from {to}", to))))?
                .map_err(|e| match e {
                    russh::Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed) => {
                        MachineError::NothingListens(to.clone())
                    }
                    russh::Error::ChannelOpenFailure(
                        ChannelOpenFailure::AdministrativelyProhibited
                        | ChannelOpenFailure::UnknownChannelType,
                    ) => MachineError::NoDialing,
                    e => self.told(MachineError::Other(Text::of(&e))),
                })?;
            let stream: Box<dyn Stream> = Box::new(channel.into_stream());
            Ok(stream)
        })
    }
}

/// Checks the server's key against the one the user confirmed.
struct Checker {
    known: Option<String>,
}

#[derive(Debug)]
enum CheckError {
    Key(ConnectError),
    Ssh(russh::Error),
}

impl From<russh::Error> for CheckError {
    fn from(e: russh::Error) -> Self {
        Self::Ssh(e)
    }
}

impl client::Handler for Checker {
    type Error = CheckError;

    fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        let fingerprint = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.fingerprint(HashAlg::Sha256),
            PublicKeyOrCertificate::Certificate(c) => c.public_key().fingerprint(HashAlg::Sha256),
        }
        .to_string();
        std::future::ready(match &self.known {
            Some(known) if *known == fingerprint => Ok(true),
            Some(_) => Err(CheckError::Key(ConnectError::ChangedHost { fingerprint })),
            None => Err(CheckError::Key(ConnectError::NewHost { fingerprint })),
        })
    }
}
