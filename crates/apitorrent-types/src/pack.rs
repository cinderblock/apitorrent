//! Making one torrent of several the space already has, such as a season pack of single
//! episodes (`POST /api/v1/torrents/packs/preview`, then `/torrents/packs/jobs`). The job ends
//! with a [`CreatedTorrent`](crate::create::CreatedTorrent), like any torrent made here.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::TorrentId;
use crate::create::TorrentFormat;

/// Which torrents to make a pack of. One episode stands for all of its season the space has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PackPreviewRequest {
    pub torrents: Vec<TorrentId>,
}

/// What a pack of some torrents would be, before anything is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PackPreview {
    /// A name for it, made of the torrents' own; empty when they have nothing in common.
    pub name: String,
    /// The folder most of the torrents are in.
    pub save_path: String,
    /// The format they all have, or hybrid.
    pub format: TorrentFormat,
    /// In episode order, then by name.
    pub torrents: Vec<PackTorrent>,
    /// The different sets of trackers they have, the most common first.
    pub origins: Vec<PackOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PackTorrent {
    pub id: TorrentId,
    pub name: String,
    /// `null` when its name doesn't say.
    pub season: Option<u32>,
    /// The episodes its name says it has; empty when it doesn't say.
    pub episodes: Vec<u32>,
    /// The files a pack takes from it, in bytes.
    #[ts(type = "number")]
    pub size: u64,
    /// Its other files (samples, `.nfo` files, pictures): how many.
    pub extras: u32,
    /// Its files are all here. One that isn't finished can't go in.
    pub complete: bool,
    /// It belongs in the pack: finished, and the best release of its episode here.
    pub picked: bool,
}

/// Where torrents come from: what a pack for the same place needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PackOrigin {
    /// Announce tiers.
    pub trackers: Vec<Vec<String>>,
    pub private: bool,
    pub source: Option<String>,
    /// How many of the torrents have these.
    pub torrents: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools)] // independent choices of one request
pub struct CreatePackRequest {
    /// Two or more, all finished.
    pub torrents: Vec<TorrentId>,
    /// The pack's name, and its folder's.
    pub name: String,
    /// The folder the pack's own folder goes in.
    pub save_path: String,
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
    /// Take every file, not only the videos and their subtitles. Each torrent then keeps its
    /// own folder.
    #[serde(default)]
    pub extras: bool,
    /// Copy files that can't be linked, which takes their size in disk space. Without it, such
    /// a pack is refused (`needs_copy`).
    #[serde(default)]
    pub copy: bool,
    /// Add it to the space once it is made, seeding.
    #[serde(default)]
    pub seed: bool,
}
