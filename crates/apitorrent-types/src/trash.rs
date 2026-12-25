//! Removing files to a trash instead of deleting them for good.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::spaces::SpaceId;

/// How a server's trash works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct TrashSettings {
    /// Whether files go to the trash when whoever removes them doesn't say: plugins, the
    /// qBittorrent-compatible API, and rules that remove torrents by themselves.
    pub by_default: bool,
    /// Items are deleted for good after this many days in the trash; 0 keeps them until
    /// someone empties it. The system's own trash has its own rules.
    pub keep_days: u32,
}

impl Default for TrashSettings {
    fn default() -> Self {
        Self {
            by_default: false,
            keep_days: 30,
        }
    }
}

/// The most days an item can be told to stay.
pub const MAX_KEEP_DAYS: u32 = 3650;

/// `GET /trash`: what is in the trash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrashStatus {
    /// Files go to the system's own trash (the Recycle Bin on Windows). What is in there
    /// isn't listed here.
    pub system: bool,
    /// Newest first.
    pub items: Vec<TrashItem>,
}

/// Files that went to the trash together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrashItem {
    #[ts(type = "number")]
    pub id: i64,
    /// The torrent's name, or the file's.
    pub name: String,
    pub reason: TrashReason,
    /// The space the torrent was in; null for files that belonged to none.
    #[ts(type = "number | null")]
    pub space: Option<SpaceId>,
    /// The folder the files were in.
    pub from: String,
    /// Where they are now.
    pub folders: Vec<String>,
    #[ts(type = "number")]
    pub files: u64,
    #[ts(type = "number")]
    pub bytes: u64,
    /// How much deleting it frees: less than `bytes` when files in it had other names on
    /// the disk (hard links) when they went to the trash.
    #[ts(type = "number")]
    pub frees: u64,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub trashed_at: i64,
    /// When it will be deleted for good (Unix milliseconds); null when it stays.
    #[ts(type = "number | null")]
    pub expires_at: Option<i64>,
}

/// Why files are in the trash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TrashReason {
    /// Their torrent was removed.
    TorrentRemoved,
    /// They belonged to no torrent.
    Leftover,
    /// Their download, which wasn't a torrent, was removed.
    DownloadRemoved,
}

/// `POST /trash/empty`: delete items for good.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EmptyTrashRequest {
    /// The items to delete. Only what the person saw: something that arrived since stays.
    #[ts(type = "number[]")]
    pub ids: Vec<i64>,
}

/// What came of deleting items, or of putting one back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrashReport {
    #[ts(type = "number")]
    pub files: u64,
    #[ts(type = "number")]
    pub bytes: u64,
    /// What couldn't be done, one sentence each; what they are about stays in the trash.
    pub problems: Vec<Text>,
}
