//! Searching for torrents, through the plugins that answer searches.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// The longest text searched for, in characters.
pub const MAX_QUERY: usize = 300;

/// Something that answers searches: an endpoint set up in a plugin's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchSource {
    /// The plugin that asks it.
    pub plugin: String,
    /// Which of the plugin's sources it is.
    pub id: String,
    pub name: String,
}

/// `GET /search/sources`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchSources {
    pub sources: Vec<SearchSource>,
    /// Search plugins that couldn't say what they search, and why.
    pub problems: Vec<SearchProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchProblem {
    pub plugin: String,
    pub error: Text,
}

/// `POST /search`: ask every source at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StartSearchRequest {
    pub query: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SearchStatus {
    Searching,
    Done,
    Failed,
}

/// How far one source is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchProgress {
    pub source: SearchSource,
    pub status: SearchStatus,
    /// Why it failed.
    pub error: Option<Text>,
    /// How many results it gave, before merging.
    pub found: u32,
}

/// A search, with what it found so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchState {
    pub id: String,
    pub query: String,
    /// Goes up with every change. Send it as `since` to wait for the next one.
    pub version: u32,
    /// Every source has answered or failed.
    pub done: bool,
    pub sources: Vec<SearchProgress>,
    /// In the order they came.
    pub results: Vec<SearchResult>,
}

/// What a search result is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SearchKind {
    #[default]
    Torrent,
    /// A post on Usenet, which an NZB file lists.
    Usenet,
}

/// One result of a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchPick {
    /// The search's id.
    pub search: String,
    /// The result's id.
    pub result: String,
}

/// What was found, by one source or several. To add a torrent, give its id and the search's as an
/// `AddSource` of kind `search`. For either kind, `POST /downloads/inspect` with them gives what to
/// add. Links stay on the server, as they often hold a key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchResult {
    pub id: String,
    #[serde(default)]
    pub kind: SearchKind,
    pub title: String,
    /// In bytes.
    #[ts(type = "number | null")]
    pub size: Option<u64>,
    pub seeders: Option<u32>,
    pub leechers: Option<u32>,
    /// When it was published, in milliseconds since the Unix epoch.
    #[ts(type = "number | null")]
    pub published: Option<i64>,
    /// Where it was found.
    pub indexers: Vec<String>,
    /// Its page on the indexer's website.
    pub details: Option<String>,
    /// The space has it already, under this id.
    pub torrent: Option<crate::TorrentId>,
}
