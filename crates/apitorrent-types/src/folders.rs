//! Browsing the folders on the daemon's machine, so a server admin can pick a storage root
//! or a download folder without typing its path (`GET /api/v1/folders`).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// `GET /api/v1/folders?path=…`: the folders inside `path`, or, without one, the places to
/// start from. Server admins only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FolderListing {
    /// The folder listed; `None` for the starting places.
    pub path: Option<String>,
    /// The folder above it; `None` at the top of a drive or at `/`.
    pub parent: Option<String>,
    /// Its folders by name (files aren't listed), or the starting places.
    pub folders: Vec<FolderEntry>,
    /// More folders than are listed.
    pub truncated: bool,
    /// Where to start: the home folder, the download folder, the storage roots, and `/`
    /// or each drive.
    pub places: Vec<FolderEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FolderEntry {
    pub name: String,
    /// The full path on the daemon's machine.
    pub path: String,
}
