//! Unpacking the archives (RAR, ZIP, and 7z) in finished torrents.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::TorrentId;

/// Whether a torrent's archives are unpacked when it finishes, and where to. The archives
/// stay as they are, so the torrent goes on seeding.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Unpack {
    pub enabled: bool,
    /// The folder that archives are unpacked to, each at its own path in the torrent. Empty
    /// unpacks each beside itself. Either way its files are in a new folder with its name.
    pub to: String,
}

/// `PUT /torrents/{id}/unpack`: the torrent's own setting. `null` follows its group's or the
/// instance's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetUnpackRequest {
    pub settings: Option<Unpack>,
}

/// `POST /torrents/{id}/unpack`: unpack what can be unpacked now, whatever the settings say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct UnpackRequest {
    /// Tried before the passwords in the settings, and not stored.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub password: Option<String>,
}

/// How far an archive is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ArchiveState {
    /// Nobody asked for it.
    #[default]
    NotUnpacked,
    /// It waits for its turn: one torrent is unpacked at a time.
    Waiting,
    Unpacking,
    Unpacked,
    /// Its files were there already, all with the right size. They don't count as the
    /// torrent's: removing the torrent leaves them.
    AlreadyThere,
    Failed,
}

/// An archive in a torrent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TorrentArchive {
    /// The path in the torrent of the archive, or of its first part.
    pub path: String,
    /// The files it consists of.
    pub parts: u32,
    pub state: ArchiveState,
    /// The folder with its files, once it is unpacked.
    pub folder: Option<String>,
    /// The files in it, once it is unpacked, and their size.
    pub files: u32,
    #[ts(type = "number")]
    pub bytes: u64,
    /// Why it couldn't be unpacked.
    pub problem: Option<String>,
    /// It couldn't be unpacked without a password, or not with one that is known.
    pub needs_password: bool,
}

/// What came of unpacking a torrent's archives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UnpackReport {
    pub torrent: TorrentId,
    pub name: String,
    /// The archives that are unpacked now, those that were already included.
    pub unpacked: u32,
    /// The files that came out of them, and their size.
    pub files: u32,
    #[ts(type = "number")]
    pub bytes: u64,
    pub problems: Vec<UnpackProblem>,
}

/// An archive that couldn't be unpacked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UnpackProblem {
    /// Its path in the torrent.
    pub archive: String,
    pub why: String,
}
