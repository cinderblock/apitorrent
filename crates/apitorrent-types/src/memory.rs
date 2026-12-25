//! How much memory apitorrent uses and where it goes (`GET /api/v1/memory`), for the status
//! bar: what each of the caller's spaces holds, and the server's own parts.

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::spaces::SpaceId;

/// The whole process's memory, split into what the caller's spaces hold and the server's
/// own parts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryUsage {
    /// Physical memory the process uses (resident set on Linux and macOS, working set on
    /// Windows), in bytes; null when the system doesn't say.
    #[ts(type = "number | null")]
    pub process: Option<u64>,
    /// Bytes set aside for pieces being downloaded, across every torrent on the server. A
    /// piece takes up memory once its first block is here.
    #[ts(type = "number")]
    pub pieces_used: u64,
    /// The most `piecesUsed` may reach.
    #[ts(type = "number")]
    pub pieces_limit: u64,
    /// The spaces the caller may use: the request's own first, then those holding the most.
    pub spaces: Vec<SpaceMemory>,
    /// The rest of `process`, part by part, in a fixed order. With `spaces` (memory several
    /// of them share counted once) they add up to `process`. Empty when `process` is null.
    pub server: Vec<MemoryPart>,
    /// Some memory counts in more than one of `spaces`, because they hold the same torrent.
    pub shared: bool,
}

/// What one space holds in memory. A torrent in several spaces counts in each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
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
    /// Bytes of the torrents' live state: which pieces they have and want, their file
    /// tables, trackers' state, the peers they know of, and the server's records of them.
    #[ts(type = "number")]
    pub torrents: u64,
    /// Bytes of the torrents' connections to peers: what is kept for each, and their read
    /// and write buffers. uTP's buffers are counted under `utp` in the server's parts.
    #[ts(type = "number")]
    pub connections: u64,
    /// Bytes of the space's own instances of plugins that run one per space.
    #[ts(type = "number")]
    pub plugins: u64,
}

impl SpaceMemory {
    pub fn total(&self) -> u64 {
        self.pieces
            .saturating_add(self.metadata)
            .saturating_add(self.torrents)
            .saturating_add(self.connections)
            .saturating_add(self.plugins)
    }
}

/// One of the server's own parts of its memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryPart {
    pub kind: MemoryKind,
    #[ts(type = "number")]
    pub bytes: u64,
    /// What it is made of, largest first: each plugin, for `plugins`. Empty for the others.
    pub items: Vec<MemoryItem>,
}

/// A named piece of a [`MemoryPart`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MemoryItem {
    pub name: String,
    #[ts(type = "number")]
    pub bytes: u64,
}

/// What a [`MemoryPart`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MemoryKind {
    /// What the spaces the caller may not use hold, plugins included.
    OtherSpaces,
    /// Plugins that run one instance for the whole server, each with its JavaScript engine.
    Plugins,
    /// The DHT: its routing tables, the peers others announced to us, lookups under way.
    Dht,
    /// uTP connections' send, receive and reorder buffers.
    Utp,
    /// Bans and blocklists.
    Blocklist,
    /// SQLite: its page caches and prepared statements.
    Database,
    /// The rest of what the server holds through Rust's allocator, not counted in any part
    /// above: web and API sessions, queues, caches, and everything too small to measure on
    /// its own.
    Heap,
    /// Memory the allocator keeps after it is freed, for reuse, and threads' stacks.
    Allocator,
    /// The program's code and libraries, and files mapped into memory.
    Program,
    /// The rest, where the system doesn't split private memory from mapped files (or Rust's
    /// allocations aren't counted).
    Unmeasured,
}
