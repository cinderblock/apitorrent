//! Moving torrents here from a client on another machine.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::spaces::SpaceId;
use crate::{ClientInstall, ClientKind, ClientLogin, ImportFilter, ImportOptions};

/// A machine that is reached over SSH, and the account there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RemoteMachine {
    /// A name or an address.
    pub host: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    pub username: String,
}

fn ssh_port() -> u16 {
    22
}

impl std::fmt::Display for RemoteMachine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}@{}", self.username, self.host)?;
        if self.port != 22 {
            write!(f, ":{}", self.port)?;
        }
        Ok(())
    }
}

/// `POST /api/v1/import/machines`: sign in to another machine, and look for clients there.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectMachineRequest {
    pub machine: RemoteMachine,
    /// Kept in memory only, for as long as the connection is. Null signs in with the key from
    /// `POST /api/v1/import/machines/key`.
    #[serde(default)]
    pub password: Option<String>,
    /// The key of the machine that the user confirmed, as a `newHost` answer gave it.
    #[serde(default)]
    pub fingerprint: Option<String>,
}

impl std::fmt::Debug for ConnectMachineRequest {
    /// Never the password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectMachineRequest")
            .field("machine", &self.machine)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// How signing in to another machine went.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", tag = "kind")]
#[ts(export)]
pub enum ConnectMachineAnswer {
    Connected {
        connection: MachineConnection,
    },
    /// Nobody has confirmed this machine's key yet: ask the user, then send it along. The
    /// login wasn't sent.
    NewHost {
        fingerprint: String,
    },
    /// Its key isn't the one that was confirmed. The login wasn't sent.
    ChangedHost {
        fingerprint: String,
        message: Text,
    },
    /// It didn't take the login.
    Refused {
        message: Text,
    },
    Unreachable {
        message: Text,
    },
}

/// Another machine apitorrent is signed in to. A restart forgets it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MachineConnection {
    /// What requests about it name it by.
    pub id: String,
    pub machine: RemoteMachine,
    /// The clients found there, running ones first.
    pub clients: Vec<ClientInstall>,
}

/// `POST /api/v1/import/machines/key` (with a [`RemoteMachine`]): a key of apitorrent's own to
/// sign in there with, so a move goes on by itself after a restart. Deleted once nothing is
/// left to move from there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MachineKey {
    /// The line for `~/.ssh/authorized_keys` there.
    pub authorized_line: String,
}

/// `POST /api/v1/import/{client}/move`: move torrents here from a client on another machine,
/// one at a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MoveRequest {
    /// The id of a [`MachineConnection`].
    pub connection: String,
    /// The client's config directory, there.
    pub config_dir: String,
    /// The folder here for the files. The folders below the one that holds all of them there
    /// stay as they are.
    pub destination: String,
    /// Which torrents to move; the default takes them all.
    #[serde(default)]
    pub filter: ImportFilter,
    #[serde(default)]
    pub options: ImportOptions,
    /// The login of the client's web interface, for one that asks for it.
    #[serde(default)]
    pub login: Option<ClientLogin>,
}

/// `POST /api/v1/import/moves/{id}/resume`: go on with a move that stopped.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ResumeMoveRequest {
    /// The id of a [`MachineConnection`] to the same machine.
    pub connection: String,
    pub login: Option<ClientLogin>,
    /// Try those again that couldn't be moved.
    pub retry: bool,
}

/// Where a torrent that is being moved is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MoveState {
    /// There, as it was. What was copied of it already is kept.
    Waiting,
    /// Stopped there, and not started here yet.
    Switching,
    /// Here. The other client has it stopped.
    Here,
    /// It couldn't be moved.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MoveTorrent {
    /// Its id here.
    pub id: String,
    pub name: String,
    #[ts(type = "number")]
    pub size: u64,
    pub state: MoveState,
    /// Whether it ran there, and so runs here once it is; null until that was asked.
    pub ran: Option<bool>,
    /// It was stopped there for the move.
    pub stopped_there: bool,
    /// Why it couldn't be moved.
    pub reason: Option<Text>,
}

/// A move of torrents from a client on another machine. It outlives a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Move {
    #[ts(type = "number")]
    pub id: i64,
    #[ts(type = "number")]
    pub space: SpaceId,
    pub machine: RemoteMachine,
    /// The machine's SSH key, as it was confirmed.
    pub fingerprint: String,
    pub client: ClientKind,
    /// The client's config directory, there.
    pub config_dir: String,
    pub destination: String,
    /// Milliseconds since the Unix epoch.
    #[ts(type = "number")]
    pub started_at: i64,
    /// The job that carries it out now. Null when it has stopped or is done.
    #[ts(type = "number | null")]
    pub job: Option<u64>,
    /// In the order they move.
    pub torrents: Vec<MoveTorrent>,
}

impl Move {
    /// Whether any of it is still to do, without trying failed ones again.
    #[must_use]
    pub fn is_done(&self) -> bool {
        !self
            .torrents
            .iter()
            .any(|t| matches!(t.state, MoveState::Waiting | MoveState::Switching))
    }
}
