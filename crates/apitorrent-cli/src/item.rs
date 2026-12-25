//! What the list has: torrents, and files from links.

use apitorrent_types::downloads::{DownloadState, DownloadSummary};
use apitorrent_types::{TorrentState, TorrentSummary};
use serde_json::{Value, json};

use crate::api::Api;
use crate::args;
use crate::problem::{Problem, Result};

/// Something with an id and a name, which a command can be for.
pub(crate) trait Named {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    /// Whether its id, or an info-hash, begins like this.
    fn begins(&self, hash: &str) -> bool;
}

impl Named for TorrentSummary {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn begins(&self, hash: &str) -> bool {
        let begins = |h: &Option<String>| h.as_ref().is_some_and(|h| h.starts_with(hash));
        self.id.starts_with(hash) || begins(&self.info_hash_v1) || begins(&self.info_hash_v2)
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Item {
    Torrent(Box<TorrentSummary>),
    File(Box<DownloadSummary>),
}

impl Named for Item {
    fn id(&self) -> &str {
        match self {
            Self::Torrent(t) => &t.id,
            Self::File(d) => &d.id,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Torrent(t) => &t.name,
            Self::File(d) => &d.name,
        }
    }

    fn begins(&self, hash: &str) -> bool {
        match self {
            Self::Torrent(t) => t.begins(hash),
            Self::File(d) => d.id.starts_with(hash),
        }
    }
}

impl From<TorrentSummary> for Item {
    fn from(t: TorrentSummary) -> Self {
        Self::Torrent(Box::new(t))
    }
}

impl From<DownloadSummary> for Item {
    fn from(d: DownloadSummary) -> Self {
        Self::File(Box::new(d))
    }
}

/// Everything in the space.
pub(crate) async fn all(api: &Api) -> Result<Vec<Item>> {
    let torrents: Vec<TorrentSummary> = api.get("/torrents").await?;
    let files: Vec<DownloadSummary> = match api.get("/downloads").await {
        // A server from before there were any.
        Err(Problem::NotFound(_)) => Vec::new(),
        files => files?,
    };
    let torrents = torrents.into_iter().map(Item::from);
    Ok(torrents.chain(files.into_iter().map(Item::from)).collect())
}

impl Item {
    /// Where the API has it.
    pub(crate) fn path(&self) -> String {
        match self {
            Self::Torrent(t) => format!("/torrents/{}", t.id),
            Self::File(d) => format!("/downloads/{}", d.id),
        }
    }

    /// As the API gives it. A file says that it is one.
    pub(crate) fn json(&self) -> Value {
        match self {
            Self::Torrent(t) => json!(t),
            Self::File(d) => {
                let mut v = json!(d);
                v["kind"] = "file".into();
                v
            }
        }
    }

    pub(crate) fn size(&self) -> u64 {
        match self {
            Self::Torrent(t) => t.size,
            Self::File(d) => d.size.unwrap_or(d.done),
        }
    }

    #[allow(clippy::cast_precision_loss, reason = "shown as a percentage")]
    pub(crate) fn progress(&self) -> f64 {
        match self {
            Self::Torrent(t) => t.progress,
            Self::File(d) => match d.size {
                _ if d.state == DownloadState::Complete => 1.0,
                Some(size) if size > 0 => (d.done as f64 / size as f64).min(1.0),
                _ => 0.0,
            },
        }
    }

    pub(crate) fn download_rate(&self) -> u64 {
        match self {
            Self::Torrent(t) => t.download_rate,
            Self::File(d) => d.download_rate,
        }
    }

    pub(crate) fn upload_rate(&self) -> u64 {
        match self {
            Self::Torrent(t) => t.upload_rate,
            Self::File(_) => 0,
        }
    }

    pub(crate) fn added_at(&self) -> i64 {
        match self {
            Self::Torrent(t) => t.added_at,
            Self::File(d) => d.added_at,
        }
    }

    pub(crate) fn label(&self) -> Option<&str> {
        match self {
            Self::Torrent(t) => t.label.as_deref(),
            Self::File(d) => d.label.as_deref(),
        }
    }

    pub(crate) fn tags(&self) -> &[String] {
        match self {
            Self::Torrent(t) => &t.tags,
            Self::File(d) => &d.tags,
        }
    }

    /// The hosts of a torrent's trackers.
    pub(crate) fn trackers(&self) -> &[String] {
        match self {
            Self::Torrent(t) => &t.trackers,
            Self::File(_) => &[],
        }
    }

    pub(crate) fn is_in(&self, wanted: args::State) -> bool {
        let named = match self {
            Self::Torrent(t) => match t.state {
                TorrentState::Metadata => args::State::Metadata,
                TorrentState::Checking => args::State::Checking,
                TorrentState::Downloading => args::State::Downloading,
                TorrentState::Seeding => args::State::Seeding,
                TorrentState::Paused => args::State::Paused,
                TorrentState::Queued => args::State::Queued,
                TorrentState::Error => args::State::Error,
                TorrentState::Moving => args::State::Moving,
            },
            Self::File(d) => match d.state {
                DownloadState::Downloading | DownloadState::Retrying => args::State::Downloading,
                DownloadState::Checking | DownloadState::Unpacking => args::State::Checking,
                DownloadState::Queued => args::State::Queued,
                DownloadState::Paused => args::State::Paused,
                DownloadState::Complete => args::State::Complete,
                DownloadState::Error => args::State::Error,
            },
        };
        named == wanted
    }
}

/// A file's state, as the web UI words it.
pub(crate) fn file_state(d: &DownloadSummary) -> String {
    let word = match d.state {
        DownloadState::Downloading => say!("Downloading"),
        DownloadState::Retrying => say!("Retrying"),
        DownloadState::Checking => say!("Checking"),
        DownloadState::Unpacking => say!("Unpacking"),
        DownloadState::Queued => say!("Queued"),
        DownloadState::Paused => say!("Paused"),
        DownloadState::Complete => say!("Complete"),
        DownloadState::Error => say!("Error"),
    };
    let runs = matches!(
        d.state,
        DownloadState::Downloading
            | DownloadState::Retrying
            | DownloadState::Checking
            | DownloadState::Unpacking
            | DownloadState::Queued
    );
    if d.forced && runs {
        say!("{state} (forced)", state = word)
    } else {
        word
    }
}
