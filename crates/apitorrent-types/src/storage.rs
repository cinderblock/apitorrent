//! The disks a space's storage is on, with their free space and how much of each the
//! space's torrents use (`GET /api/v1/storage`), for the status bar.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// A filesystem (a disk, a partition or a network share) holding some of a space's
/// storage folders or torrents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StorageVolume {
    /// Where the filesystem starts: its mount point on Linux and macOS, its drive (`D:\`)
    /// or share (`\\nas\media\`) on Windows. For a volume that couldn't be read, the
    /// folder that was asked about.
    pub mount_point: String,
    /// What is mounted there (`/dev/sdb1`, `nas:/export`), where the system says (Linux).
    pub device: Option<String>,
    /// The filesystem's type (`ext4`, `zfs`, `nfs4`), where the system says (Linux).
    pub file_system: Option<String>,
    /// Size of the filesystem, in bytes.
    #[ts(type = "number")]
    pub total: u64,
    /// Bytes not in use.
    #[ts(type = "number")]
    pub free: u64,
    /// Bytes the daemon may still write: `free` less space reserved for the system
    /// administrator, or the daemon user's quota.
    #[ts(type = "number")]
    pub available: u64,
    /// The space's storage folders on this filesystem: its storage roots, its download
    /// folder and its folder rules' folders, sorted.
    pub locations: Vec<String>,
    /// The space's torrents saving here.
    pub torrents: u32,
    /// Total size of those torrents' files.
    #[ts(type = "number")]
    pub torrents_size: u64,
    /// Bytes of them on disk, counted in whole pieces (so within a piece per torrent).
    #[ts(type = "number")]
    pub torrents_have: u64,
    /// Wanted bytes they still have to download, counted the same way.
    #[ts(type = "number")]
    pub torrents_left: u64,
    /// Why the filesystem couldn't be read (a drive that is offline, say); the byte counts
    /// are then 0.
    pub error: Option<Text>,
}
