//! The finished files as a read-only folder for other programs, such as media servers.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// Whether the finished files of every space are shown in a read-only folder, and where.
/// Archives are folders in it, whose files are unpacked as they are read. Linux only.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ReadOnlyFolder {
    pub enabled: bool,
    /// A full path, outside the folders torrents download to. The folder must be empty; it is
    /// made if only it is missing.
    pub path: String,
    /// Every user of the server's machine can read it, not just the one the server runs as.
    pub everyone: bool,
}

/// `GET /read-only-folder`: how the read-only folder is doing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReadOnlyFolderStatus {
    /// This server can show one: it runs on Linux.
    pub supported: bool,
    pub state: ReadOnlyFolderState,
    /// Why it failed. It is tried again every half minute.
    pub problem: Option<ReadOnlyFolderProblem>,
    /// The same in the system's words.
    pub error: Option<Text>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ReadOnlyFolderState {
    #[default]
    Off,
    /// A change of the settings is being applied.
    Changing,
    On,
    Failed,
}

/// Why the read-only folder can't be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ReadOnlyFolderProblem {
    /// The folder can't be made or looked into.
    Folder,
    NotEmpty,
    /// The system has no FUSE: `/dev/fuse` or `fusermount3` is missing.
    NoFuse,
    /// The server's process may not mount anything, as in a sandboxed service or a container.
    NotAllowed,
    /// `/etc/fuse.conf` doesn't have `user_allow_other`, which showing it to everyone needs.
    EveryoneNotAllowed,
    Other,
}
