//! Signing in to other machines, and staying signed in for a move.

use apitorrent_text::{Text, text};
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use apitorrent_import::machine::Machine;
use apitorrent_import::system;
use apitorrent_ssh::{ConnectError, Login, MoveKey, Target};
use apitorrent_types::ClientInstall;
use apitorrent_types::moves::{
    ConnectMachineAnswer, ConnectMachineRequest, MachineConnection, MachineKey, RemoteMachine,
};
use apitorrent_types::spaces::SpaceId;
use base64::Engine as _;
use sha2::Digest as _;

use crate::clients::{self, Host};
use crate::{Core, CoreError, client_import};

/// Connections kept at once; the oldest that no move uses goes first.
const KEEP: usize = 16;

type Connecting = Pin<Box<dyn Future<Output = Result<Arc<dyn Machine>, ConnectError>> + Send>>;

/// A machine apitorrent can sign in to, and is signed in to most of the time.
pub(crate) struct Connection {
    /// Only this space's admins may use it.
    pub space: SpaceId,
    pub target: RemoteMachine,
    pub fingerprint: String,
    now: Mutex<Option<Arc<dyn Machine>>>,
    /// Signs in with what the user gave. That is in here, and nowhere else.
    again: Box<dyn Fn() -> Connecting + Send + Sync>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

/// Why there is no connection.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub(crate) struct NoConnection(ConnectError);

impl NoConnection {
    /// What to tell a person.
    pub(crate) fn text(&self) -> Text {
        self.0.text()
    }
}

apitorrent_text::told!(NoConnection);

impl NoConnection {
    /// Whether trying again by itself makes sense.
    pub(super) fn can_change(&self) -> bool {
        matches!(self.0, ConnectError::Unreachable(_))
    }
}

impl Connection {
    pub(super) fn new(
        space: SpaceId,
        target: RemoteMachine,
        fingerprint: String,
        now: Option<Arc<dyn Machine>>,
        again: impl Fn() -> Connecting + Send + Sync + 'static,
    ) -> Self {
        Self {
            space,
            target,
            fingerprint,
            now: Mutex::new(now),
            again: Box::new(again),
        }
    }

    fn over_ssh(
        space: SpaceId,
        target: RemoteMachine,
        fingerprint: String,
        login: Login,
        now: Option<Arc<dyn Machine>>,
    ) -> Self {
        let (to, known) = (ssh_target(&target), fingerprint.clone());
        Self::new(space, target, fingerprint, now, move || {
            let (to, known, login) = (to.clone(), known.clone(), login.clone());
            Box::pin(async move {
                let ssh = apitorrent_ssh::connect(&to, Some(&known), &login).await?;
                Ok(Arc::new(ssh) as Arc<dyn Machine>)
            })
        })
    }

    /// The machine, after signing in again if that is needed.
    pub(super) async fn machine(&self) -> Result<Arc<dyn Machine>, NoConnection> {
        let now = self.now.lock().expect("connection lock poisoned").clone();
        if let Some(machine) = now.filter(|m| m.connected()) {
            return Ok(machine);
        }
        let machine = (self.again)().await.map_err(NoConnection)?;
        *self.now.lock().expect("connection lock poisoned") = Some(machine.clone());
        Ok(machine)
    }

    /// The connection broke: sign in again next time, whatever it says itself.
    pub(super) fn lost(&self) {
        self.now.lock().expect("connection lock poisoned").take();
    }
}

fn ssh_target(m: &RemoteMachine) -> Target {
    Target {
        host: m.host.clone(),
        port: m.port,
        username: m.username.clone(),
    }
}

/// The machine as the user typed it, without what isn't part of a name.
fn cleaned(m: &RemoteMachine) -> Result<RemoteMachine, CoreError> {
    let host = m.host.trim().trim_matches(['[', ']']);
    let username = m.username.trim();
    let bad = |s: &str| s.is_empty() || s.contains(|c: char| c.is_whitespace() || c.is_control());
    if bad(host) || bad(username) || m.port == 0 {
        return Err(CoreError::InvalidRequest(text!(
            "give the machine's address, a port, and a username there"
        )));
    }
    Ok(RemoteMachine {
        host: host.to_owned(),
        port: m.port,
        username: username.to_owned(),
    })
}

impl Core {
    /// Sign in to another machine, and look for clients there. The connection is kept until
    /// apitorrent stops, or others take its place.
    pub async fn connect_machine(
        &self,
        space: SpaceId,
        req: ConnectMachineRequest,
    ) -> Result<ConnectMachineAnswer, CoreError> {
        let target = cleaned(&req.machine)?;
        let login = match req.password {
            Some(password) => Login::Password(password),
            None => Login::Key(self.stored_key(space, &target).await?.ok_or_else(|| {
                CoreError::InvalidRequest(text!("give a password, or make a key first"))
            })?),
        };
        let known = req.fingerprint;
        let ssh =
            match apitorrent_ssh::connect(&ssh_target(&target), known.as_deref(), &login).await {
                Ok(ssh) => ssh,
                Err(e) => {
                    let message = e.text();
                    return Ok(match e {
                        ConnectError::NewHost { fingerprint } => {
                            ConnectMachineAnswer::NewHost { fingerprint }
                        }
                        ConnectError::ChangedHost { fingerprint } => {
                            ConnectMachineAnswer::ChangedHost {
                                fingerprint,
                                message,
                            }
                        }
                        ConnectError::Unreachable(_) | ConnectError::NoFiles(_) => {
                            ConnectMachineAnswer::Unreachable { message }
                        }
                        _ => ConnectMachineAnswer::Refused { message },
                    });
                }
            };
        let fingerprint = known.expect("it doesn't sign in without");
        let machine: Arc<dyn Machine> = Arc::new(ssh);
        let connection =
            Connection::over_ssh(space, target.clone(), fingerprint, login, Some(machine));
        let clients = self.clients_on(&connection).await?;
        Ok(ConnectMachineAnswer::Connected {
            connection: MachineConnection {
                id: self.keep(Arc::new(connection)),
                machine: target,
                clients,
            },
        })
    }

    /// Keep a connection; returns its id, which can't be guessed.
    pub(super) fn keep(&self, connection: Arc<Connection>) -> String {
        let id: [u8; 16] = rand::random();
        let id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id);
        let mut all = self
            .inner
            .moving
            .connections
            .lock()
            .expect("connections lock poisoned");
        // One per machine and account: a new sign-in replaces the last one.
        all.retain(|_, c| c.space != connection.space || c.target != connection.target);
        while all.len() >= KEEP {
            let unused = all.iter().find(|(_, c)| Arc::strong_count(c) == 1);
            let Some(unused) = unused.map(|(id, _)| id.clone()) else {
                break;
            };
            all.remove(&unused);
        }
        all.insert(id.clone(), connection);
        id
    }

    pub(super) fn connection(
        &self,
        space: SpaceId,
        id: &str,
    ) -> Result<Arc<Connection>, CoreError> {
        let all = self
            .inner
            .moving
            .connections
            .lock()
            .expect("connections lock poisoned");
        let one = all.get(id).filter(|c| c.space == space);
        one.cloned().ok_or_else(|| {
            CoreError::InvalidRequest(text!(
                "apitorrent isn't signed in to that machine any more. Sign in again"
            ))
        })
    }

    /// Where the clients there are read and asked.
    pub(crate) async fn host_of(&self, connection: &Connection) -> Result<Host, CoreError> {
        let failed = |e: Text| {
            CoreError::InvalidRequest(text!(
                "{target}: {why}",
                target = connection.target.to_string(),
                why = e
            ))
        };
        let machine = connection
            .machine()
            .await
            .map_err(|e| failed(Text::from(e)))?;
        Host::other(machine, &self.inner.config.data_dir)
            .await
            .map_err(failed)
    }

    /// The same, for a connection's id.
    pub(crate) async fn machine_host(&self, space: SpaceId, id: &str) -> Result<Host, CoreError> {
        let connection = self.connection(space, id)?;
        self.host_of(&connection).await
    }

    async fn clients_on(&self, connection: &Connection) -> Result<Vec<ClientInstall>, CoreError> {
        let host = self.host_of(connection).await?;
        let found = clients::discover(&host)
            .await
            .map_err(CoreError::InvalidRequest)?;
        Ok(found
            .into_iter()
            .map(|mut f| {
                if f.problem == Some(system::unreadable(f.client)) {
                    f.problem = Some(system::unreadable_there(f.client));
                }
                let mut c = client_import::install_view(f, 0, 0);
                // A path of that machine, joined with this one's separator.
                if cfg!(windows) {
                    c.config_dir = c.config_dir.replace('\\', "/");
                }
                c
            })
            .collect())
    }

    /// The key to sign in to a machine with, made the first time.
    pub async fn machine_key(
        &self,
        space: SpaceId,
        machine: &RemoteMachine,
    ) -> Result<MachineKey, CoreError> {
        self.space(space)?;
        let machine = cleaned(machine)?;
        let key = if let Some(key) = self.stored_key(space, &machine).await? {
            key
        } else {
            let key = MoveKey::generate("apitorrent").map_err(CoreError::InvalidRequest)?;
            let text = key.to_text().map_err(CoreError::InvalidRequest)?;
            let path = self.key_path(space, &machine);
            tokio::task::spawn_blocking(move || write_private(&path, &text))
                .await
                .expect("writing a key panicked")?;
            key
        };
        Ok(MachineKey {
            authorized_line: key.authorized_line().map_err(CoreError::InvalidRequest)?,
        })
    }

    /// Each space has keys of its own: an admin of one doesn't get into the machines of
    /// another's.
    fn key_path(&self, space: SpaceId, machine: &RemoteMachine) -> PathBuf {
        let RemoteMachine {
            host,
            port,
            username,
        } = machine;
        let name = format!("{space} {username}@{host}:{port}");
        let name = hex::encode(&sha2::Sha256::digest(name.as_bytes())[..16]);
        let keys = self.inner.config.data_dir.join("machine-keys");
        keys.join(name)
    }

    async fn stored_key(
        &self,
        space: SpaceId,
        machine: &RemoteMachine,
    ) -> Result<Option<MoveKey>, CoreError> {
        match tokio::fs::read_to_string(self.key_path(space, machine)).await {
            Ok(text) => MoveKey::from_text(&text)
                .map(Some)
                .map_err(CoreError::InvalidRequest),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// A connection that isn't there yet, with the key made for that machine, if there is one.
    pub(super) async fn with_key(
        &self,
        space: SpaceId,
        machine: &RemoteMachine,
        fingerprint: &str,
    ) -> Option<Arc<Connection>> {
        let key = match self.stored_key(space, machine).await {
            Ok(key) => key?,
            Err(e) => {
                tracing::warn!(%machine, error = %e, "couldn't read the key for it");
                return None;
            }
        };
        let login = Login::Key(key);
        let c = Connection::over_ssh(space, machine.clone(), fingerprint.to_owned(), login, None);
        let c = Arc::new(c);
        self.keep(c.clone());
        Some(c)
    }

    /// Delete the key made for a machine, once nothing is left to move from there.
    pub(super) async fn drop_key(
        &self,
        space: SpaceId,
        machine: &RemoteMachine,
    ) -> Result<(), CoreError> {
        let m = machine.clone();
        let needed = self
            .db(move |db| {
                for row in db
                    .moves()?
                    .iter()
                    .filter(|r| r.space == space && r.machine == m)
                {
                    let torrents = db.move_torrents(row.id)?;
                    if torrents
                        .iter()
                        .any(|t| t.reason.is_some() || super::is_left(t))
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
            .await?;
        if needed {
            return Ok(());
        }
        match tokio::fs::remove_file(self.key_path(space, machine)).await {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// Write a file only this account can read, in a folder only it can enter.
fn write_private(path: &std::path::Path, text: &str) -> io::Result<()> {
    use std::io::Write as _;
    let mut dir = std::fs::DirBuilder::new();
    dir.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.create(path.parent().expect("it has a folder"))?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}
