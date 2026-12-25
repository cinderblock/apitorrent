//! Unpacking the archives (RAR, ZIP, and 7z) in finished torrents.

use apitorrent_text::Text;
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
    /// The files it consists of, by number, in order. The first one stands for the archive:
    /// `GET /torrents/{id}/files/{index}/archive` has its contents.
    pub parts: Vec<u32>,
    /// It can be unpacked to a copy. TAR archives are only read in place, and so are those of
    /// which only some files are downloaded.
    pub can_unpack: bool,
    pub state: ArchiveState,
    /// The folder that stands for it in links to folders, by its path in the torrent.
    pub listed_as: String,
    /// The folder with its files, once it is unpacked.
    pub folder: Option<String>,
    /// The files in it, once it is unpacked, and their size.
    pub files: u32,
    #[ts(type = "number")]
    pub bytes: u64,
    /// Why it couldn't be unpacked.
    pub problem: Option<Text>,
    /// It couldn't be unpacked without a password, or not with one that is known.
    pub needs_password: bool,
}

/// `PUT /torrents/{id}/archivePassword`: the password of a torrent's archives, tried before
/// those in the settings. It is stored with the torrent and never sent back. `null` forgets it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetArchivePasswordRequest {
    pub password: Option<String>,
}

/// How far the contents of an archive are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ContentsState {
    /// They are being read, which fetches the parts of the archive that list them first.
    Reading,
    Complete,
    /// They can't be read any further for now. A file that is listed may still open.
    Failed,
}

/// `GET /torrents/{id}/files/{index}/archive`: what is in an archive, read in place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ArchiveContents {
    pub state: ContentsState,
    /// Why they can't be read any further.
    pub problem: Option<Text>,
    /// The code that a request for one of the files is refused with for the same reason, such
    /// as `file_no_peers`.
    pub code: Option<String>,
    /// Its files, or some of them, can't be read without a password that isn't known.
    pub needs_password: bool,
    /// Entries that aren't listed: links, devices, and those whose path makes no sense.
    pub left_out: u32,
    /// The files known so far. More can follow while the contents are read.
    pub total: u32,
    pub files: Vec<ArchiveFile>,
}

/// A file in an archive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct ArchiveFile {
    /// Stands for it in requests. It never changes.
    pub number: u32,
    /// Its path in the archive, with `/`.
    pub path: String,
    #[ts(type = "number")]
    pub size: u64,
    /// Unix time in milliseconds.
    #[ts(type = "number | null")]
    pub modified: Option<i64>,
    pub encrypted: bool,
    /// The part of the archive it ends in isn't read yet, so it can't be opened.
    pub pending: bool,
    /// It isn't compressed: any place in it can be read at once. Otherwise a player can only
    /// jump back and forth slowly.
    pub seekable: bool,
    /// It is downloaded. Not all are when only some of the archive's files were chosen.
    pub wanted: bool,
    /// How much is here of what it takes to read it, from 0 to 1.
    pub progress: f64,
}

/// `PUT /torrents/{id}/files/{index}/archive/wanted`: which files of an archive to download.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetArchiveFilesRequest {
    /// Their numbers, as in `ArchiveFile.number`. `null` downloads the whole archive.
    pub files: Option<Vec<u32>>,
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
    pub why: Text,
}
