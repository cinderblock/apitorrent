//! Browsing the folders on the daemon's machine, so a server admin can pick a storage root,
//! a download folder, or what to make a torrent of without typing its path (`GET
//! /api/v1/folders`).

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// `GET /api/v1/folders?path=…`: the folders inside `path`, or, without one, the places to
/// start from. With `files=true`, its files too. Server admins only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FolderListing {
    /// The folder listed; `None` for the starting places.
    pub path: Option<String>,
    /// The folder above it; `None` at the top of a drive or at `/`.
    pub parent: Option<String>,
    /// Its folders by name, or the starting places.
    pub folders: Vec<FolderEntry>,
    /// Its files by name, when they were asked for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<FileInFolder>>", optional)]
    pub files: Vec<FileInFolder>,
    /// More folders (or files) than are listed.
    pub truncated: bool,
    /// Where to start: the home folder, the download folder, the storage roots, and `/`
    /// or each drive.
    pub places: Vec<FolderEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FolderEntry {
    pub name: String,
    /// The full path on the daemon's machine.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FileInFolder {
    pub name: String,
    /// The full path on the daemon's machine.
    pub path: String,
    #[ts(type = "number")]
    pub size: u64,
}
