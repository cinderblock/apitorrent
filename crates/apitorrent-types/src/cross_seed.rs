//! Cross-seeding: finding the same content on other indexers, and seeding it there too from the
//! files that are already here.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// The shortest pause between the torrents searched for.
pub const MIN_PAUSE_SECS: u32 = 30;
pub const MAX_PAUSE_SECS: u32 = 86_400;

/// What happens to a match whose files aren't all here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum IncompleteMatches {
    /// It is listed, and someone may add it.
    #[default]
    Offer,
    /// It is added, and what is missing is downloaded.
    Add,
}

/// Searching for finished torrents on the indexers of their space's search plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct CrossSeedSettings {
    /// Search for finished torrents without being asked, the newest first. Off, only those
    /// someone asks for are searched for.
    pub automatic: bool,
    pub incomplete: IncompleteMatches,
    /// Seconds from one torrent's search to the next, also for those someone asks for:
    /// 30 to 86400.
    pub pause_secs: u32,
    /// How many torrents each indexer is asked about in 24 hours. Those someone asks for
    /// count, and aren't held up by it.
    pub per_day: u32,
    /// Days until a torrent is searched for again; 0 is never. It never holds up someone who
    /// asks.
    pub repeat_days: u32,
    /// The folder on the server for the files of matches, each indexer's in a folder of its
    /// own. Empty: `cross-seeds` in the save folder of the torrent whose files they are. On
    /// another drive than those, nothing can be linked.
    pub folder: String,
}

impl Default for CrossSeedSettings {
    fn default() -> Self {
        Self {
            automatic: false,
            incomplete: IncompleteMatches::Offer,
            pause_secs: 60,
            per_day: 100,
            repeat_days: 30,
            folder: String::new(),
        }
    }
}

/// Where the search for one torrent is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CrossSeedPhase {
    /// None is under way.
    #[default]
    Idle,
    /// It is next, or others are first.
    Waiting,
    /// The indexers are being asked.
    Searching,
    /// The files of what was found are being compared.
    Comparing,
}

/// Why a match wasn't added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CrossSeedObstacle {
    /// Some of its data isn't here.
    Incomplete,
    /// Its files are on a drive that can't share them with the folder for matches.
    OtherDrive,
    /// Adding it failed. The log says why.
    Failed,
}

/// A torrent from an indexer with files that are here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CrossSeedMatch {
    /// Its torrent id.
    pub id: String,
    pub name: String,
    pub indexer: String,
    /// Its page on the indexer's site.
    pub details: Option<String>,
    pub private: bool,
    #[ts(type = "number")]
    pub size: u64,
    /// Bytes in the files that are here whole.
    #[ts(type = "number")]
    pub here: u64,
    /// Up to 20 of the files that aren't.
    pub missing: Vec<String>,
    /// How many aren't.
    pub missing_count: u32,
    /// When it was found (ms since the Unix epoch).
    #[ts(type = "number")]
    pub found_at: i64,
    /// Why it wasn't added, unless it was.
    pub obstacle: Option<CrossSeedObstacle>,
    /// The space has it now.
    pub added: bool,
}

/// An indexer that couldn't be asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CrossSeedProblem {
    pub indexer: String,
    pub error: Text,
}

/// `GET /torrents/{id}/cross-seed`: what searching for one torrent found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CrossSeedState {
    pub phase: CrossSeedPhase,
    /// While waiting, the earliest its turn can come.
    #[ts(type = "number | null")]
    pub starts_at: Option<i64>,
    /// When it was last searched for.
    #[ts(type = "number | null")]
    pub searched_at: Option<i64>,
    /// Asking before this starts no new search.
    #[ts(type = "number | null")]
    pub again_at: Option<i64>,
    /// The indexers that failed last time.
    pub problems: Vec<CrossSeedProblem>,
    /// Newest first.
    pub matches: Vec<CrossSeedMatch>,
}

/// A match that waits for someone's decision, and the torrent whose files it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CrossSeedOffer {
    /// The id of the torrent that is here.
    pub torrent: String,
    pub torrent_name: String,
    pub found: CrossSeedMatch,
}

/// `GET /cross-seed`: how searching goes in this space.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CrossSeedOverview {
    /// How many indexers the space has.
    pub indexers: u32,
    /// The finished torrents still to be searched for. 0 while it isn't automatic.
    pub left: u32,
    /// The name of the one being searched for.
    pub current: Option<String>,
    /// Matches that weren't added, newest first, at most 200.
    pub offers: Vec<CrossSeedOffer>,
}

/// `POST /torrents/{id}/cross-seed/{match}`: the torrent that was added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CrossSeedAdded {
    pub id: String,
}
