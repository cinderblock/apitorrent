//! What plugins may ask of apitorrent.

use apitorrent_text::{Text, text};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use ts_rs::TS;

use apitorrent_types::automation::{ReleaseCandidate, SubmitCandidatesOutcome};
use apitorrent_types::blocklist::PluginBlocklist;
use apitorrent_types::downloads::{AddDownloadRequest, DownloadSummary};
use apitorrent_types::files::{SkipFiles, TopFolder, UnfinishedFiles};
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceId};
use apitorrent_types::speeds::AltSpeedsStatus;
use apitorrent_types::ssl::{CertificateFiles, SslStatus, StoredCertificate};
use apitorrent_types::tags::TagEdit;
use apitorrent_types::{
    AddPeersReport, AddTorrentRequest, FilePriority, QueueMove, QueueSettings, SeedLimits,
    TorrentDetail, TorrentId, TorrentState, TorrentSummary,
};

use crate::BoxFuture;

/// A failed call, as the plugin sees it: a stable code and a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct AppError {
    pub code: String,
    pub message: Text,
}

impl AppError {
    pub fn new(code: impl Into<String>, message: Text) -> Self {
        Self {
            code: code.into(),
            message,
        }
    }

    /// With someone else's words.
    pub fn raw(code: impl Into<String>, words: impl std::fmt::Display) -> Self {
        Self::new(code, Text::raw(words))
    }
}

/// The result of adding a torrent. Adding one that already exists isn't an error for a
/// plugin: a feed seeing the same release twice is normal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AddOutcome {
    /// The new torrent's id; `null` when it was a duplicate.
    pub id: Option<TorrentId>,
    pub duplicate: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TorrentControl {
    Pause,
    Resume,
    SetLabel(Option<String>),
    EditTags(TagEdit),
    /// The torrent's own seed limits; `None` follows its group's or the instance's.
    SetSeedLimits(Option<SeedLimits>),
    /// The torrent's own rate limits in bytes per second (0: none of its own). Its
    /// connection limit is kept.
    SetRateLimits {
        download: u64,
        upload: u64,
    },
    /// Move it in the queue.
    Queue(QueueMove),
    /// Verify its pieces on disk again.
    Recheck,
    /// Announce to its trackers now, or as soon as each allows.
    Announce,
    /// Run it whatever the queue says, or stop doing so.
    ForceStart(bool),
    /// The name it is shown under; `None` goes back to its own.
    SetName(Option<String>),
    /// Move its files to a folder relative to the download directory (empty: that directory
    /// itself). Refused at once when it can't be done; otherwise the files move in the
    /// background. This and `Rename` need `torrents:files`.
    Move {
        save_path: String,
    },
    /// Rename one of its files or folders: whole paths as its details show them, with `/`.
    Rename {
        from: String,
        to: String,
    },
    /// Change the priority of some files (0 skips one); the others keep theirs.
    SetFilePriorities(Vec<FilePriority>),
    /// Download every file front to back, or stop doing so.
    SetSequential(bool),
    /// Fetch each file's first and last piece first, or stop doing so.
    SetFirstLast(bool),
    /// Super-seed it (BEP 16), or stop doing so.
    SetSuperSeed(bool),
    /// Replace its trackers: announce URLs, by tier. Needs `torrents:trackers`.
    SetTrackers(Vec<Vec<String>>),
}

/// A change to a download that isn't a torrent.
#[derive(Clone, PartialEq, Eq)]
pub enum DownloadControl {
    Pause,
    /// Let it run in its turn, or at once by force. One that stopped tries again.
    Resume {
        force: bool,
    },
    SetLabel(Option<String>),
    EditTags(TagEdit),
    /// Its own limit in bytes per second (0: none of its own).
    SetRateLimit(u64),
    /// The password of the archives in a Usenet post. One that stopped for it goes on.
    SetPassword(String),
    /// Move it in the queue, which it shares with torrents.
    Queue(QueueMove),
}

/// The password stays out of logs.
impl std::fmt::Debug for DownloadControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pause => f.write_str("Pause"),
            Self::Resume { force } => write!(f, "Resume {{ force: {force} }}"),
            Self::SetLabel(label) => f.debug_tuple("SetLabel").field(label).finish(),
            Self::EditTags(edit) => f.debug_tuple("EditTags").field(edit).finish(),
            Self::SetRateLimit(rate) => f.debug_tuple("SetRateLimit").field(rate).finish(),
            Self::SetPassword(_) => f.write_str("SetPassword(…)"),
            Self::Queue(to) => f.debug_tuple("Queue").field(to).finish(),
        }
    }
}

/// How the server is doing, for software that shows it beside the torrents. Needs
/// `torrents:read` or `downloads:read`. What was transferred, the connections, and the free
/// space are the plugin's space's.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppStats {
    /// Bytes downloaded and uploaded since the server started.
    #[ts(type = "number")]
    pub session_downloaded: u64,
    #[ts(type = "number")]
    pub session_uploaded: u64,
    /// Bytes downloaded and uploaded in all, removed torrents included.
    #[ts(type = "number")]
    pub total_downloaded: u64,
    #[ts(type = "number")]
    pub total_uploaded: u64,
    /// Connected peers.
    pub connections: u32,
    /// Nodes in the DHT's routing tables; `null` while the DHT is off.
    pub dht_nodes: Option<u32>,
    /// Bytes that may still be written where torrents are saved; `null` when the disk can't
    /// be read.
    #[ts(type = "number | null")]
    pub free_space: Option<u64>,
}

/// Where each piece of a torrent stands, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "u8", try_from = "u8")]
#[repr(u8)]
pub enum PieceStanding {
    Missing = 0,
    Downloading = 1,
    Here = 2,
    /// Missing, and only files that are skipped need it.
    Skipped = 3,
}

impl From<PieceStanding> for u8 {
    fn from(p: PieceStanding) -> u8 {
        p as u8
    }
}

impl TryFrom<u8> for PieceStanding {
    type Error = String;

    fn try_from(v: u8) -> Result<Self, String> {
        Ok(match v {
            0 => Self::Missing,
            1 => Self::Downloading,
            2 => Self::Here,
            3 => Self::Skipped,
            _ => return Err(format!("no piece state {v}")),
        })
    }
}

/// A torrent's `.torrent` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedTorrent {
    /// The torrent's name.
    pub name: String,
    pub data: Vec<u8>,
}

/// The server's speed limits, in bytes per second; 0 means unlimited.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppSpeeds {
    /// The usual limits, in force while `alt.on` is false.
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    /// The alternative limits, and whether they are in force.
    pub alt: AltSpeedsStatus,
}

/// About this apitorrent instance, for plugins that describe it to other software (a
/// compatibility layer's "preferences", say). Needs `torrents:read` or `downloads:read`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    /// apitorrent's version.
    pub version: String,
    /// Where torrents are saved unless they say otherwise (absolute). Plugins name save
    /// paths relative to it.
    pub download_dir: String,
    /// The instance's seed limits, which torrents without their own (or their group's)
    /// follow.
    pub seed_limits: SeedLimits,
    pub queue: QueueSettings,
    /// The port peers connect to.
    pub peer_port: u16,
    pub speeds: AppSpeeds,
    /// What happens to new torrents' files until they are complete.
    pub unfinished: UnfinishedFiles,
    /// Whether new torrents reserve their files' space before they download.
    pub reserve_space: bool,
    /// Files new torrents leave out.
    pub skip_files: SkipFiles,
    /// The folder new torrents' files are in.
    pub top_folder: TopFolder,
}

/// Something that happened to a torrent or a file from a link. Rate and progress ticks are not events; poll
/// `torrents.list()` for those.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type")]
pub enum AppEvent {
    /// Sent about a second after it appears: by then an import has said where it came from
    /// (`importedAt`).
    #[serde(rename = "torrent.added")]
    TorrentAdded { torrent: TorrentSummary },
    #[serde(rename = "torrent.removed")]
    TorrentRemoved { id: TorrentId },
    #[serde(rename = "torrent.stateChanged")]
    TorrentStateChanged {
        torrent: TorrentSummary,
        previous: TorrentState,
    },
    /// It has every file it wants, for the first time (`completedAt` is now set). Not sent
    /// for a torrent that came complete from another client.
    #[serde(rename = "torrent.finished")]
    TorrentFinished { torrent: TorrentSummary },
    /// A file from a link.
    #[serde(rename = "download.added")]
    DownloadAdded { download: DownloadSummary },
    /// The whole file is there, under its final name.
    #[serde(rename = "download.finished")]
    DownloadFinished { download: DownloadSummary },
    /// It stopped, and doesn't try again by itself: `problem` and `message` say why.
    #[serde(rename = "download.failed")]
    DownloadFailed { download: DownloadSummary },
}

/// What plugins may ask of apitorrent. The host checks each call against the plugin's
/// grants before it gets here, so implementations don't.
///
/// Futures are `'static` and `Send` because the host runs them on the daemon's runtime, not
/// on a plugin's thread: work they spawn must outlive any one plugin.
pub trait AppApi: Send + Sync + 'static {
    fn info(&self) -> AppInfo;
    fn torrents(&self) -> Vec<TorrentSummary>;
    fn torrent(&self, id: TorrentId) -> BoxFuture<Result<TorrentDetail, AppError>>;
    fn add_torrent(&self, req: AddTorrentRequest) -> BoxFuture<Result<AddOutcome, AppError>>;
    fn control(&self, id: TorrentId, action: TorrentControl) -> BoxFuture<Result<(), AppError>>;
    fn remove(&self, id: TorrentId, delete_files: bool) -> BoxFuture<Result<(), AppError>>;

    /// The downloads that aren't torrents.
    fn downloads(&self) -> Vec<DownloadSummary> {
        Vec::new()
    }

    /// Download what an NZB file lists. Gives the download's id.
    fn add_download(&self, req: AddDownloadRequest) -> BoxFuture<Result<String, AppError>> {
        let _ = req;
        Box::pin(async {
            Err(AppError::new(
                "unsupported",
                text!("this server doesn't download from Usenet"),
            ))
        })
    }

    fn control_download(
        &self,
        id: String,
        action: DownloadControl,
    ) -> BoxFuture<Result<(), AppError>> {
        let _ = action;
        Box::pin(async move { Err(AppError::new("not_found", text!("no download {id}", id))) })
    }

    fn remove_download(&self, id: String, delete_files: bool) -> BoxFuture<Result<(), AppError>> {
        let _ = delete_files;
        Box::pin(async move { Err(AppError::new("not_found", text!("no download {id}", id))) })
    }

    /// Turn the alternative speed limits on or off, for the whole server.
    fn set_alt_speeds(&self, _on: bool) -> BoxFuture<Result<(), AppError>> {
        Box::pin(async {
            Err(AppError::new(
                "unsupported",
                text!("this server has no alternative speed limits"),
            ))
        })
    }

    /// Set the speed limits that are in force now (the usual or the alternative ones), for
    /// the whole server, in bytes per second. 0 is unlimited; `None` leaves one as it is.
    fn set_speed_limits(
        &self,
        download: Option<u64>,
        upload: Option<u64>,
    ) -> BoxFuture<Result<(), AppError>> {
        let _ = (download, upload);
        Box::pin(async {
            Err(AppError::new(
                "unsupported",
                text!("this server's speed limits can't be changed"),
            ))
        })
    }

    /// Ban a peer's IP address, in every space.
    fn ban_peer(&self, ip: &str) -> Result<(), AppError> {
        let _ = ip;
        Err(AppError::new(
            "unsupported",
            text!("this server doesn't ban peers"),
        ))
    }

    /// Try these peers (`address:port` each) for a torrent. Doesn't wait for how that ends.
    /// Needs `torrents:trackers`.
    fn add_peers(
        &self,
        id: TorrentId,
        peers: Vec<String>,
    ) -> BoxFuture<Result<AddPeersReport, AppError>> {
        let _ = peers;
        Box::pin(async move { Err(AppError::new("not_found", text!("no torrent {id}", id))) })
    }

    /// The certificate an SSL torrent shows its peers, without its private key. Needs
    /// `torrents:read`.
    fn certificate(&self, id: TorrentId) -> BoxFuture<Result<StoredCertificate, AppError>> {
        Box::pin(async move { Err(AppError::new("not_found", text!("no torrent {id}", id))) })
    }

    /// Give an SSL torrent its certificate, or with `None` take it away. Needs
    /// `torrents:control`.
    fn set_certificate(
        &self,
        id: TorrentId,
        files: Option<CertificateFiles>,
    ) -> BoxFuture<Result<SslStatus, AppError>> {
        let _ = files;
        Box::pin(async move { Err(AppError::new("not_found", text!("no torrent {id}", id))) })
    }

    fn stats(&self) -> BoxFuture<Result<AppStats, AppError>> {
        Box::pin(async { Ok(AppStats::default()) })
    }

    /// Where each piece stands. `None` while that isn't known: its files are being checked,
    /// or it waits for its metadata.
    fn pieces(&self, id: TorrentId) -> BoxFuture<Result<Option<Vec<PieceStanding>>, AppError>> {
        Box::pin(async move { Err(AppError::new("not_found", text!("no torrent {id}", id))) })
    }

    /// The torrent's `.torrent` file, with the trackers it has now.
    fn export_torrent(&self, id: TorrentId) -> BoxFuture<Result<ExportedTorrent, AppError>> {
        Box::pin(async move { Err(AppError::new("not_found", text!("no torrent {id}", id))) })
    }

    /// A stream of events from now on. A receiver that falls behind skips ahead (`Lagged`).
    fn events(&self) -> broadcast::Receiver<AppEvent>;

    /// The space this view works on (see `apitorrent_types::spaces`).
    fn space(&self) -> SpaceId {
        DEFAULT_SPACE
    }

    /// Every space, for starting a space-aware plugin's instances.
    fn spaces(&self) -> Vec<SpaceId> {
        vec![DEFAULT_SPACE]
    }

    /// The same API working on another space, for a space-aware plugin's instance there.
    /// `None` when the implementation has no spaces: the plugin then runs once, globally.
    fn for_space(&self, space: SpaceId) -> Option<std::sync::Arc<dyn AppApi>> {
        let _ = space;
        None
    }

    /// Store release candidates from `source`, a plugin with the `source` role (the host
    /// checks the role), for the core's rules. Submitting a candidate again updates it.
    /// Implementations without rules refuse.
    fn submit_candidates(
        &self,
        source: &str,
        candidates: Vec<ReleaseCandidate>,
    ) -> BoxFuture<Result<SubmitCandidatesOutcome, AppError>> {
        let _ = (source, candidates);
        Box::pin(async {
            Err(AppError::new(
                "unsupported",
                text!("this server doesn't take release candidates"),
            ))
        })
    }

    /// Replace `plugin`'s blocklist: P2P, DAT or CIDR lines; plain, gzipped or zipped. It
    /// applies to every space, and stays in force (restarts included) until the plugin
    /// replaces or clears it, or [`Self::keep_blocklists`] leaves the plugin out. A list
    /// without a readable address is an error and changes nothing.
    fn set_blocklist(
        &self,
        plugin: &str,
        list: Vec<u8>,
    ) -> BoxFuture<Result<PluginBlocklist, AppError>> {
        let _ = (plugin, list);
        Box::pin(async {
            Err(AppError::new(
                "unsupported",
                text!("this server doesn't take blocklists"),
            ))
        })
    }

    /// Remove `plugin`'s blocklist, if it has one.
    fn clear_blocklist(&self, plugin: &str) -> BoxFuture<Result<(), AppError>> {
        let _ = plugin;
        Box::pin(async { Ok(()) })
    }

    /// Only these plugins may have a blocklist: the enabled ones with `blocklist:write`,
    /// whether they run or have failed. The others' lists are dropped. The host calls this
    /// before it starts plugins and whenever the answer may have changed.
    fn keep_blocklists(&self, plugins: &[String]) {
        let _ = plugins;
    }
}
