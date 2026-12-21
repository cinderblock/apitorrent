//! Announcing to trackers on request: `POST /torrents/{id}/announce` for one torrent, and
//! `POST /torrents/announce` for several.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::bulk::BulkFailure;

/// `POST /torrents/announce`: the torrents to announce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AnnounceRequest {
    pub ids: Vec<String>,
}

/// What asking for an announce did for one torrent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TorrentAnnounce {
    pub id: String,
    /// Trackers it announces to now.
    pub announcing: u32,
    /// Trackers that asked for more time between announces. Each hears from the torrent as
    /// soon as it allows.
    pub waiting: Vec<AnnounceWait>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AnnounceWait {
    /// The tracker's host name.
    pub tracker: String,
    /// When the next announce to it goes (Unix milliseconds).
    #[ts(type = "number")]
    pub at: i64,
}

/// What asking several torrents to announce did. One failing leaves the others.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AnnounceReport {
    pub torrents: Vec<TorrentAnnounce>,
    /// Torrents that can't announce, and why: paused, waiting in the queue, checking, or
    /// without trackers.
    pub failed: Vec<BulkFailure>,
}
