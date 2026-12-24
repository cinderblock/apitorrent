//! Searching for torrents and Usenet posts: what the core asks of `search` plugins.

use apitorrent_types::search::{SearchSource, SearchSources};
use apitorrent_types::spaces::SpaceId;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{AppError, BoxFuture};

/// What a `search` plugin is asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchQuery {
    /// What the person typed, trimmed and never empty.
    pub query: String,
    /// The id of the source to ask, one of those `sources()` named.
    pub source: String,
}

/// A torrent or a Usenet post that a `search` plugin found. It needs a title, and a way to get it:
/// `torrent`, `magnet`, or `infoHash`, or for a post `nzb`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export, optional_fields)]
pub struct SearchHit {
    #[ts(optional = false)]
    pub title: String,
    /// The URL of its `.torrent` file, or one that redirects to it or to a magnet link. Only
    /// the server sees it. It is fetched with the plugin's network grants, or if they don't
    /// cover it, from public addresses only.
    pub torrent: Option<String>,
    /// Only the server sees it.
    pub magnet: Option<String>,
    /// The URL of its NZB file, which makes it a Usenet post. Only the server sees it, and fetches
    /// it as it does `torrent`.
    pub nzb: Option<String>,
    /// Hexadecimal. The same torrent from several sources is shown once by it.
    pub info_hash: Option<String>,
    /// In bytes.
    pub size: Option<f64>,
    pub seeders: Option<f64>,
    pub leechers: Option<f64>,
    /// When it was published, in milliseconds since the Unix epoch.
    pub published: Option<f64>,
    /// Where it was found, if the source asks several places. Its name otherwise.
    pub indexer: Option<String>,
    /// Its page on the indexer's website. People see it, so it must not hold a key.
    pub details: Option<String>,
}

/// What the link of a [`SearchHit`] led to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchFetch {
    /// A file, which should be a `.torrent`, or the NZB file of a post.
    Body(Vec<u8>),
    Magnet(String),
    /// This URL, which the plugin has no grant for.
    Elsewhere(String),
}

/// The running `search` plugins. Their answers and errors never hold a secret from their
/// settings.
pub trait TorrentSearch: Send + Sync + 'static {
    /// What can be asked in a space.
    fn sources(&self, space: SpaceId) -> BoxFuture<SearchSources>;

    /// Ask one source.
    fn search(
        &self,
        space: SpaceId,
        source: SearchSource,
        query: String,
    ) -> BoxFuture<Result<Vec<SearchHit>, AppError>>;

    /// Follow the link of a hit, as far as the plugin's grants go, and read at most
    /// `max_bytes` of what is there.
    fn fetch(
        &self,
        space: SpaceId,
        plugin: String,
        url: String,
        max_bytes: usize,
    ) -> BoxFuture<Result<SearchFetch, AppError>>;
}
