//! Creating a torrent from files on the daemon's machine (`POST
//! /api/v1/torrents/create/jobs`). Server admins only, as for browsing its folders.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::TorrentId;

/// The protocol versions a new torrent supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TorrentFormat {
    V1,
    V2,
    /// Both: clients that know only one of them can use it.
    #[default]
    Hybrid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreateTorrentRequest {
    /// The file or folder to share: its full path on the daemon's machine. The torrent is
    /// named after it, except a v2 or hybrid one of a folder with nothing but one file in
    /// it: v2 writes that as the file itself.
    pub path: String,
    #[serde(default)]
    pub format: TorrentFormat,
    /// In bytes: a power of two from 16 KiB to 128 MiB. `null` picks one for the size.
    #[serde(default)]
    pub piece_length: Option<u32>,
    /// Announce tiers.
    #[serde(default)]
    pub trackers: Vec<Vec<String>>,
    /// `http` and `https` URLs that serve the same files.
    #[serde(default)]
    pub web_seeds: Vec<String>,
    /// Peers come only from its trackers.
    #[serde(default)]
    pub private: bool,
    /// The `source` tag some private trackers ask for.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub comment: Option<String>,
    /// Add it to the space once it is made, seeding the files where they are.
    #[serde(default)]
    pub seed: bool,
}

/// A torrent that was made. Its `.torrent` file is at `GET /api/v1/jobs/{id}/torrent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CreatedTorrent {
    pub id: TorrentId,
    pub name: String,
    /// The folder its file or folder is in, which is where it seeds from.
    pub save_path: String,
    pub magnet: String,
    #[ts(type = "number")]
    pub size: u64,
    pub files: u32,
    pub piece_length: u32,
    pub pieces: u32,
    /// Links and special files in the folder, which are left out: how many, and the first
    /// few by path.
    pub left_out: u32,
    pub left_out_paths: Vec<String>,
    /// It was added to the space, seeding in place.
    pub seeding: bool,
    /// Why it wasn't, when the request asked for that.
    pub seed_problem: Option<Text>,
}
