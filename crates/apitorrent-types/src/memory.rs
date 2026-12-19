//! How much memory apitorrent uses, and how much of it each space's torrents hold
//! (`GET /api/v1/memory`), for the status bar.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::spaces::SpaceId;

/// The whole process's memory, and what the caller's spaces hold of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryUsage {
    /// Physical memory the process uses (resident set on Linux and macOS, working set on
    /// Windows), in bytes; null when the system doesn't say.
    #[ts(type = "number | null")]
    pub process: Option<u64>,
    /// Bytes of pieces being downloaded, across every torrent on the server.
    #[ts(type = "number")]
    pub pieces_used: u64,
    /// The most `piecesUsed` may reach.
    #[ts(type = "number")]
    pub pieces_limit: u64,
    /// The spaces the caller may use: the request's own first, then those holding the most.
    pub spaces: Vec<SpaceMemory>,
    /// The rest of `process`: everything that isn't in `spaces`, with memory several of
    /// them share taken off once. Null when `process` is.
    #[ts(type = "number | null")]
    pub other: Option<u64>,
    /// Some memory counts in more than one of `spaces`, because they hold the same torrent.
    pub shared: bool,
}

/// What one space's torrents hold in memory. A torrent in several spaces counts in each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceMemory {
    #[ts(type = "number")]
    pub id: SpaceId,
    pub name: String,
    /// Bytes of pieces being downloaded.
    #[ts(type = "number")]
    pub pieces: u64,
    /// Bytes of the torrents' metadata: file lists, piece hashes and trackers.
    #[ts(type = "number")]
    pub metadata: u64,
}

impl SpaceMemory {
    pub fn total(&self) -> u64 {
        self.pieces.saturating_add(self.metadata)
    }
}
