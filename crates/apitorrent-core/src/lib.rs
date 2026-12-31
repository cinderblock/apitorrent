//! apitorrent's core: the torrent registry above the engine.
//!
//! The core owns the instance database, adds and restores torrents in the engine, keeps the
//! revisioned store that clients sync from, and saves resume state. The API server is a thin
//! layer over [`Core`].

pub mod adapters;
pub mod automation;
pub mod backup;
mod blocklist;
mod by_hand;
pub mod catch_up;
mod certificates;
pub mod client_import;
pub mod clients;
pub mod content;
mod countries;
mod create;
pub mod cross_seed;
pub mod db;
pub mod dedupe;
mod disk_floor;
mod downloads;
mod episode;
mod events;
mod export;
pub mod files;
pub mod fingerprint;
pub mod folders;
pub mod following;
mod from_url;
mod i2p;
mod identity_removed;
pub mod import;
pub mod in_use;
pub mod inside;
mod jobs;
mod journal;
pub mod leftovers;
pub mod library;
mod library_index;
pub mod media;
mod memory;
mod moving;
mod pack;
pub mod passkeys;
mod piece_map;
pub mod plugin_api;
pub mod ports;
pub mod programs;
mod queue_order;
mod read_only_folder;
mod relocate;
mod rename;
mod roots;
pub mod routes;
mod saved_filters;
mod search;
pub mod seeding;
pub mod settings;
mod share;
mod skip;
pub mod spaces;
mod speeds;
pub mod storage;
pub mod store;
mod tags;
mod top_folder;
mod transfer;
pub mod trash;
pub mod tree;
#[doc(hidden)]
mod unfinished;
mod unpack;
mod usenet;
pub mod watch_folders;

use apitorrent_text::{Text, text};
pub use jobs::Progress;
pub use memory::process_memory;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use tokio::sync::{Notify, broadcast, oneshot, watch};

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::layout::Layout;
use apitorrent_engine::metadata::FetchStatus;
use apitorrent_engine::netif::Net;
use apitorrent_engine::port_check::PortChecker;
use apitorrent_engine::storage::Placement;
use apitorrent_engine::{
    AddTorrent, EntryKey, EntryParams, EntryStats, PeerAddr, Session, SessionConfig, SpaceState,
    TorrentHandle, TorrentState as EngineState, UnwantedPolicy as EnginePolicy, Via,
};
use apitorrent_metainfo::sanitize::Naming;
use apitorrent_metainfo::{Magnet, Torrent};
use apitorrent_types::bulk::{BulkEdit, BulkFailure, BulkReport, TorrentSettings};
use apitorrent_types::downloads::DownloadProblem;
use apitorrent_types::files::{MoveCompleted, Reservation, TopFolder};
use apitorrent_types::i2p::TorrentNetwork;
use apitorrent_types::spaces::{DEFAULT_SPACE, Space, SpaceId};
use apitorrent_types::tags::TagEdit;
use apitorrent_types::{
    AddSource, AddTorrentRequest, ClientKind, FilePlacement, FilePriority, ImportOrigin,
    PreviewFile, QueueMove, QueuePlaceRequest, Settings, TorrentDetail, TorrentFile, TorrentId,
    TorrentLimits, TorrentPreview, TorrentState, TorrentSummary, UnwantedPolicy,
};

use crate::db::{Completed, Database, ResumeRow, TorrentRow};
use crate::files::wanted_by;
pub use crate::store::{Patch, Snapshot, Store};
use crate::trash::RemovedFiles;

/// How often summaries are refreshed from the engine.
const REFRESH: Duration = Duration::from_secs(1);
/// How often resume state is saved.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// How often seeding times are saved. They change all the time for every seeding torrent, so
/// this writes thousands of rows; a crash loses no more than this much seeding time.
const SAVE_SEEDING_EVERY: Duration = Duration::from_mins(5);
/// How often seeding time is counted while no torrent has a seed limit to reach. With one, it
/// is every [`REFRESH`].
const COUNT_SEEDING_EVERY: Duration = Duration::from_secs(5);
/// How long a shutdown waits for torrents to finish the piece writes under way and save
/// the pieces they had started. A torrent still busy after it is left as it is, and the
/// pieces it hadn't saved download again. With the rest of a shutdown, this keeps it well
/// inside the 90 s systemd allows before killing a service.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(20);
/// How often the fingerprinter looks for files to fingerprint.
const FINGERPRINT_EVERY: Duration = Duration::from_mins(5);
/// How often superseded torrents are checked for retirement.
const RETIRE_EVERY: Duration = Duration::from_secs(60);
/// After a restart, how often and how long a client that doesn't answer yet (it may be
/// starting too) is asked again before its taken-over torrents are left stopped.
const RESTORE_RECHECK_WAIT: Duration = Duration::from_secs(10);
const RESTORE_RECHECK_TRIES: u32 = 12;

/// A torrent entry: a torrent in one space. The same torrent (info-hash) can be in several
/// spaces; they share one swarm in the engine (see `Swarm`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub space: SpaceId,
    pub id: TorrentId,
}

impl Key {
    pub fn new(space: SpaceId, id: impl Into<TorrentId>) -> Self {
        Self {
            space,
            id: id.into(),
        }
    }

    /// The entry's key in its engine torrent: the space id (one entry per space).
    fn engine(&self) -> EntryKey {
        u64::try_from(self.space).unwrap_or(0)
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.space, self.id)
    }
}

/// The name a space's limits have in the engine.
fn engine_space(space: SpaceId) -> String {
    space.to_string()
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    /// Where the database lives.
    pub data_dir: PathBuf,
    /// The default save path for new torrents.
    pub download_dir: PathBuf,
    pub session: SessionConfig,
}

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum CoreError {
    InvalidTorrent(Text),
    Duplicate,
    NotFound,
    Unsupported(Text),
    InvalidRequest(Text),
    /// The client it was imported from still runs it, and couldn't be made to stop.
    OtherOwner(Text),
    /// Its peers come from its trackers alone (see `by_hand`).
    Private,
    /// The same work is already running (an import into the space, say).
    Busy(Text),
    /// A certificate or its key can't be used (see `certificates`).
    Certificate(apitorrent_engine::ssl::BadCertificate),
    /// A certificate for a torrent that takes none, or that doesn't say so yet.
    NotSsl(Text),
    /// Files couldn't go to the trash (see `trash`).
    Trash(Text),
    /// A URL didn't lead to a torrent.
    Fetch(Text),
    /// A link gave no file (see `downloads`).
    Link(DownloadProblem, Text),
    /// A pack's files can't be linked where it goes, and copying them wasn't asked for.
    NeedsCopy(Text),
    Database(#[from] rusqlite::Error),
    Io(#[from] std::io::Error),
}

impl CoreError {
    /// What to tell the person who asked.
    pub fn text(&self) -> Text {
        match self {
            CoreError::InvalidTorrent(why) => {
                text!("this isn't a torrent that can be used: {why}", why)
            }
            CoreError::Duplicate => text!("the torrent is already added"),
            CoreError::NotFound => text!("no such torrent"),
            CoreError::Unsupported(what) => text!("not supported yet: {what}", what),
            CoreError::Private => {
                text!("peers can't be added to a private torrent: they come from its tracker alone")
            }
            CoreError::Certificate(e) => e.text(),
            CoreError::Fetch(why) => text!("couldn't download the torrent: {why}", why),
            CoreError::InvalidRequest(why)
            | CoreError::OtherOwner(why)
            | CoreError::Busy(why)
            | CoreError::NotSsl(why)
            | CoreError::Trash(why)
            | CoreError::Link(_, why)
            | CoreError::NeedsCopy(why) => why.clone(),
            CoreError::Database(e) => text!("the server's database had a problem"; e),
            CoreError::Io(e) => text!("the server couldn't read or write a file"; e),
        }
    }

    /// The stable error code used in API responses.
    pub fn code(&self) -> &'static str {
        match self {
            CoreError::InvalidTorrent(_) => "invalid_torrent",
            CoreError::Duplicate => "duplicate",
            CoreError::NotFound => "not_found",
            CoreError::Unsupported(_) => "unsupported",
            CoreError::InvalidRequest(_) => "invalid_request",
            CoreError::OtherOwner(_) => "other_owner",
            CoreError::Private => "private_torrent",
            CoreError::Busy(_) => "busy",
            CoreError::Certificate(e) => certificates::code(*e),
            CoreError::NotSsl(_) => "not_ssl_torrent",
            CoreError::Trash(_) => "trash_failed",
            CoreError::Fetch(_) => "fetch_failed",
            CoreError::Link(problem, _) => match problem {
                DownloadProblem::NeedsLogin => "needs_login",
                DownloadProblem::WebPage => "web_page",
                DownloadProblem::NewsServer => "no_news_server",
                DownloadProblem::NeedsPassword => "needs_password",
                _ => "fetch_failed",
            },
            CoreError::NeedsCopy(_) => "needs_copy",
            CoreError::Database(_) | CoreError::Io(_) => "internal",
        }
    }
}

/// A torrent's `.torrent` file in the database, for the piece hashes that aren't kept in
/// memory. Never read one while holding the database: this takes it.
struct StoredTorrent {
    db: Arc<Mutex<Database>>,
    id: TorrentId,
}

impl apitorrent_metainfo::TorrentSource for StoredTorrent {
    fn read(&self) -> std::io::Result<Vec<u8>> {
        self.db
            .lock()
            .expect("database lock poisoned")
            .torrent_file(&self.id)
            .map_err(std::io::Error::other)?
            .ok_or_else(|| std::io::Error::other(text!("the torrent is no longer in the database")))
    }
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts about a torrent"
)]
struct Entry {
    torrent: Arc<Torrent>,
    /// What `torrent` takes up in memory (see `memory`), but for its info dictionary, whose
    /// piece hashes come and go.
    metadata_bytes: u64,
    /// The swarm's engine torrent, shared with the torrent's entries in other spaces.
    handle: TorrentHandle,
    save_path: PathBuf,
    /// This entry's announce list (from its own `.torrent`).
    trackers: Vec<Vec<String>>,
    network: TorrentNetwork,
    /// Files placed in this entry's save path while it isn't the swarm's primary (see
    /// `place_secondaries`). The primary's files are the engine's own.
    placed: Vec<bool>,
    /// Placing a file failed; not tried again before then.
    place_retry: Option<std::time::Instant>,
    label: Option<String>,
    tags: Vec<String>,
    added_at: i64,
    /// When it first had every file it wants (see [`Core::note_completed`]).
    completed: Completed,
    paused: bool,
    file_priorities: Vec<u8>,
    unwanted: UnwantedPolicy,
    /// Totals from previous sessions; the engine's counters start at zero each run.
    downloaded_base: u64,
    uploaded_base: u64,
    queue_position: u32,
    limits: TorrentLimits,
    /// Started by force: the queue always lets it run (see [`Core::force_start`]).
    forced: bool,
    /// Paused by the queue (not by the user) until a slot frees up.
    queued: bool,
    /// Since when a running torrent has been below the queue's slow rate.
    slow_since: Option<std::time::Instant>,
    /// Waiting for free space where it downloads to (see `disk_floor`).
    low_space: bool,
    /// Told to ask for no data because of that. Not while it waits for the room to reserve
    /// its space, which it does on its own.
    held_for_space: bool,
    group: Option<String>,
    naming: u8,
    /// The pack or newer version that replaced it (see `adapters`).
    superseded: adapters::Link,
    /// When it was imported from another client; `None` if it was added here.
    imported_at: Option<i64>,
    /// Imported from another client and not taken over yet: where from.
    waiting_in: Option<ImportOrigin>,
    /// Imported from a `.torrent` file another client left but didn't list: where from.
    leftover_in: Option<ImportOrigin>,
    /// Per-file paths overriding the naming policy.
    file_paths: Option<Vec<Vec<String>>>,
    /// File order, sequential files, moving completed files, and the files moved (see
    /// `files`).
    files: crate::files::FileOptions,
    /// Why moving a completed file failed, by file, until a move of it succeeds.
    move_errors: HashMap<usize, Text>,
    /// Its files are being moved to another save path, or waiting their turn (see
    /// [`Core::move_storage`]).
    moving: bool,
    /// Why its last move to another save path failed.
    move_error: Option<Text>,
    /// What an SSL torrent's peers are shown (see `certificates`).
    certificate: Option<Box<apitorrent_engine::ssl::PeerCertificate>>,
    /// The engine's stats as `refresh` last saw them: it rebuilds a summary only when
    /// they changed, or after a write to the torrents map. Follows `handle`.
    stats_seen: Mutex<watch::Receiver<apitorrent_engine::TorrentStats>>,
    /// The same, as `save_resume` last saw them: resume state (pieces, placements, totals)
    /// changes only with them, or through a write to the torrents map.
    saved_seen: Mutex<watch::Receiver<apitorrent_engine::TorrentStats>>,
}

impl Entry {
    /// The name it is shown under.
    fn name(&self) -> &str {
        self.files.name.as_ref().unwrap_or(&self.torrent.info.name)
    }

    /// See `TorrentSummary::root`.
    fn root(&self) -> Option<String> {
        if self.files.name.is_none() && self.file_paths.is_none() {
            return None;
        }
        let root = self.file_paths.as_ref().map_or_else(
            || self.torrent.info.name.as_str(),
            |paths| {
                let mut firsts = paths
                    .iter()
                    .zip(&self.torrent.info.files)
                    .filter(|(_, f)| !f.is_pad())
                    .filter_map(|(p, _)| p.first());
                let first = firsts.next().map_or("", String::as_str);
                if firsts.all(|p| p == first) {
                    first
                } else {
                    ""
                }
            },
        );
        (root != self.name()).then(|| root.to_owned())
    }

    /// Show where an imported torrent came from, and when.
    fn set_imported(&mut self, r: &db::ImportedRow) {
        self.imported_at = Some(r.imported_at);
        self.waiting_in = r.taken_over_at.is_none().then(|| r.origin.clone());
        self.leftover_in = r.leftover.then(|| r.origin.clone());
    }
}

/// The torrents map, counting write locks. An entry changes only under one, so a summary
/// can only change through a write or through the engine's stats (see `Core::refresh`).
struct Torrents {
    map: RwLock<HashMap<Key, Entry>>,
    writes: std::sync::atomic::AtomicU64,
}

impl Torrents {
    fn new() -> Self {
        Self {
            map: RwLock::new(HashMap::new()),
            writes: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn read(&self) -> std::sync::LockResult<std::sync::RwLockReadGuard<'_, HashMap<Key, Entry>>> {
        self.map.read()
    }

    fn write(&self) -> std::sync::LockResult<std::sync::RwLockWriteGuard<'_, HashMap<Key, Entry>>> {
        let guard = self.map.write();
        self.writes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        guard
    }

    /// How many write locks have been taken.
    fn writes(&self) -> u64 {
        self.writes.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// What a swarm restarted on moved files picks up from.
struct SwarmResume {
    held_path: PathBuf,
    /// `None` to check all of it.
    have: Option<Bitfield>,
    /// Check the pieces `have` lacks.
    check_missing: bool,
    placements: Vec<Placement>,
    linked: Vec<usize>,
}

/// The parts of a pending magnet that the torrent replacing it takes over.
struct PendingSnapshot {
    /// It came from another client, and keeps the trackers it had there.
    imported: bool,
    network: TorrentNetwork,
    held_path: PathBuf,
    paused: bool,
    forced: bool,
    unwanted: UnwantedPolicy,
    label: Option<String>,
    tags: Vec<String>,
    added_at: i64,
    queue_position: u32,
    limits: TorrentLimits,
    files: crate::files::FileOptions,
}

/// A magnet link waiting for its metadata.
struct Pending {
    magnet: Magnet,
    uri: String,
    save_path: PathBuf,
    held_path: PathBuf,
    label: Option<String>,
    tags: Vec<String>,
    added_at: i64,
    /// When it was imported from another client; `None` if it was added here.
    imported_at: Option<i64>,
    network: TorrentNetwork,
    paused: bool,
    /// Started by force, for the torrent it becomes.
    forced: bool,
    unwanted: UnwantedPolicy,
    queue_position: u32,
    naming: u8,
    limits: TorrentLimits,
    files: crate::files::FileOptions,
    /// Progress of the fetch, and a way to cancel it; `None` while paused.
    fetch: Option<(watch::Receiver<FetchStatus>, oneshot::Sender<()>)>,
    /// For asking the fetch to announce; `None` before the first one.
    announce: Option<apitorrent_engine::metadata::FetchAnnounce>,
}

/// A torrent as the library sees it: id, metainfo, where each file is, handle.
type LibrarySnapshot = (String, Arc<Torrent>, Vec<PathBuf>, TorrentHandle);

/// One engine torrent per info-hash, whatever the number of spaces holding it. Its storage
/// is the primary's: the oldest entry. The other entries get their files by link or copy as
/// they complete.
struct Swarm {
    handle: TorrentHandle,
    primary: SpaceId,
}

/// When seeding time was last counted (see [`Core::apply_seed_limits`]).
struct SeedClock {
    counted: std::time::Instant,
    /// Whether a torrent had a seed limit to reach then, or limits changed since.
    limited: bool,
}

/// Everything needed to start a torrent in the engine and track it.
struct Spawn {
    key: Key,
    /// Peers to try straight away (found while fetching a magnet's metadata).
    peers: Vec<PeerAddr>,
    torrent: Arc<Torrent>,
    /// The entry's announce list (from its own `.torrent`).
    trackers: Vec<Vec<String>>,
    network: TorrentNetwork,
    save_path: PathBuf,
    held_path: PathBuf,
    have: Option<Bitfield>,
    /// Check the pieces `have` lacks.
    check_missing: bool,
    placements: Option<Vec<Placement>>,
    paused: bool,
    file_priorities: Vec<u8>,
    unwanted: UnwantedPolicy,
    label: Option<String>,
    tags: Vec<String>,
    added_at: i64,
    completed: Completed,
    totals: (u64, u64),
    queue_position: u32,
    limits: TorrentLimits,
    /// Start paused by the queue; the next queue pass decides.
    queued: bool,
    naming: u8,
    /// Files hard-linked from other torrents (copy-on-write in the engine).
    linked: Vec<usize>,
    /// Per-file paths overriding the naming policy.
    file_paths: Option<Vec<Vec<String>>>,
    files: crate::files::FileOptions,
    /// A magnet link's tracker sessions from its metadata fetch, for the entry to carry on.
    tracker_session: Option<apitorrent_engine::metadata::TrackerSession>,
}

struct Inner {
    config: CoreConfig,
    db: Arc<Mutex<Database>>,
    session: Session,
    torrents: Torrents,
    /// The torrents map's write count at the last full refresh (see `Core::refresh`).
    refreshed_writes: std::sync::atomic::AtomicU64,
    /// The same at the last full resume save (see `Core::save_resume`).
    saved_writes: std::sync::atomic::AtomicU64,
    /// Torrents whose summaries changed outside the engine (a new minute of seeding time),
    /// rebuilt by the next `Core::refresh`.
    resummarize: Mutex<rustc_hash::FxHashSet<Key>>,
    /// Held while the engine is told which network interfaces to use.
    networks: Mutex<()>,
    /// Held from reading torrents until the store has what was read. Otherwise the slower of
    /// two refreshes could put an older state over a newer one, where it would stay until
    /// the torrent changes again, or bring back one that was removed. Locked before any
    /// other.
    showing: Mutex<()>,
    /// The queue had limits at its last pass (see `Core::apply_queue`).
    queue_was_limited: std::sync::atomic::AtomicBool,
    pending: RwLock<HashMap<Key, Pending>>,
    seen_on_internet: i2p::SeenOnInternet,
    /// The engine torrents, by torrent id. Locked after `torrents` when both are needed.
    swarms: Mutex<HashMap<TorrentId, Swarm>>,
    spaces: RwLock<BTreeMap<SpaceId, Space>>,
    store: Store,
    stop: Notify,
    settings: RwLock<Settings>,
    /// Torrents whose library matches may supersede others, decided once their first
    /// check is done (see `settle_supersedes`).
    supersede_pending: Mutex<HashMap<Key, Vec<library::SupersedeCandidate>>>,
    /// Fingerprints by absolute path (see `fingerprint`), mirrored in the database.
    fingerprints: RwLock<HashMap<PathBuf, fingerprint::Fingerprint>>,
    /// Set at shutdown, so a fingerprint in progress stops reading.
    stopping: Arc<std::sync::atomic::AtomicBool>,
    /// Seeding time and seed limits per torrent (see `seeding`).
    /// Fx-hashed: `apply_seed_limits` looks up every seeding torrent every few seconds, and
    /// `SipHash` was most of an idle instance's CPU at 10,000 torrents.
    seeding: Mutex<rustc_hash::FxHashMap<Key, seeding::SeedState>>,
    seed_clock: Mutex<SeedClock>,
    /// Storage roots; only their share locators change while running.
    roots: RwLock<Vec<apitorrent_types::StorageRoot>>,
    /// Rules, aliases and channels (see `automation`).
    automation: automation::Automation,
    /// Tracker adapters for pack switchover (see `adapters`).
    adapters: adapters::AdapterState,
    /// Searches for torrents (see `search`).
    searches: search::Searches,
    /// Looking for finished torrents on other indexers (see `cross_seed`).
    cross_seeds: cross_seed::CrossSeeds,
    /// Retroactive dedupe and library folders (see `library_index`).
    library: library_index::LibraryState,
    /// Where the content library supplied files' bytes from (see `share`).
    reuse: share::ReuseBook,
    /// Long work running in the background, such as an import (see `jobs`).
    jobs: Arc<jobs::Jobs>,
    /// Torrents moving here from other machines (see `moving`).
    moving: moving::Moving,
    /// The piece maps being looked at (see `piece_map`).
    piece_maps: piece_map::PieceMaps,
    transfer: transfer::Transfer,
    /// Held while a pack's files are linked, until its job runs (see `pack`).
    pack_starting: tokio::sync::Mutex<()>,
    /// Completed files being moved right now (see `files`), by torrent id and file.
    moving_files: Mutex<std::collections::HashSet<(TorrentId, usize)>>,
    /// Held while files move (to another save path, or completed files where their
    /// setting sends them), so moves run one at a time and never overlap.
    move_lock: tokio::sync::Mutex<()>,
    /// Held from looking at where a new torrent's files would go until the torrent is there
    /// (see `top_folder`).
    placing: tokio::sync::Mutex<()>,
    /// Held (shared) by whatever moves a torrent's files, from before it writes that down
    /// until that record is closed. Stopping waits for it: work left over from a server that
    /// has stopped must not touch what the next one wrote down. Taken after `move_lock` and
    /// the files lock.
    recording: tokio::sync::RwLock<()>,
    /// Held while one torrent's files move or get other names (see `Core::files_lock`).
    files_locks: Mutex<HashMap<TorrentId, Arc<tokio::sync::Mutex<()>>>>,
    /// What is known about the disks' free space.
    floor: disk_floor::Floor,
    /// Held while a torrent is taken over from another client (see `catch_up`). Moves take
    /// torrents over while they hold `move_lock`, so that is never waited for under this.
    catching_up: tokio::sync::Mutex<()>,
    /// Held while a torrent's tags are read, changed, and stored (see `tags`).
    tagging: tokio::sync::Mutex<()>,
    /// The blocklist from the settings (see `blocklist`).
    blocklist: blocklist::BlocklistState,
    countries: countries::CountriesState,
    /// How the watch folders are doing (see `watch_folders`).
    watch: crate::watch_folders::WatchState,
    /// The clients whose new torrents are imported (see `following`).
    following: following::Following,
    /// The alternative speed limits' switch (see `speeds`).
    alt_speeds: speeds::AltSpeedsState,
    /// The programs run when torrents are added or finish (see `programs`), once set.
    programs: std::sync::OnceLock<programs::Programs>,
    /// See `trash`.
    trash: trash::TrashState,
    /// See `read_only_folder`.
    read_only_folder: read_only_folder::FolderState,
    /// See `unpack`.
    unpacks: unpack::Unpacks,
    /// See `media`.
    media: media::MediaState,
    /// See `inside`.
    insides: inside::Insides,
    /// See `in_use`.
    in_use: in_use::InUse,
    local_key: in_use::LocalKey,
    /// See `leftovers`.
    leftovers: leftovers::LeftoversSlot,
    /// See `backup`.
    backup: backup::BackupState,
    /// See `downloads`.
    downloads: downloads::Downloads,
    news: usenet::News,
}

pub(crate) const SETTINGS_KEY: &str = "settings";
/// The DHT's node id and good nodes, base64 of its own encoding.
const DHT_STATE_KEY: &str = "dht_state";
/// The names of the network interfaces the web UI listens on, a JSON list.
const WEB_INTERFACES_KEY: &str = "web_interfaces";
/// Set once completion dates were filled in from Deluge (see `Core::fill_completed`).
const COMPLETED_FILLED_KEY: &str = "completed_filled_from_deluge";

/// A running instance. Cheap to clone.
#[derive(Clone)]
pub struct Core {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Core")
            .field("data_dir", &self.inner.config.data_dir)
            .finish_non_exhaustive()
    }
}

/// Read what another client has, off the async runtime.
async fn load_client(origin: ImportOrigin) -> Result<apitorrent_import::ClientState, CoreError> {
    tokio::task::spawn_blocking(move || clients::load(&origin))
        .await
        .expect("client reader panicked")
        .map_err(CoreError::InvalidRequest)
}

/// What a client was doing with the torrents it was just made to stop.
struct StoppedThere {
    /// Those to start here: it was running them, as far as the user had a say.
    start: HashSet<Key>,
    /// Those it ran until now, by its ids.
    ran: HashSet<String>,
    /// Those it goes on with until it is closed, by its ids: not to start here.
    held: HashSet<String>,
    /// What its files say about them, now that it has stopped them.
    saved: Option<catch_up::Saved>,
}

/// Whether a torrent taken over from another client starts here: it did there, as far as the
/// user had a say. `there` is what is recorded, `seen` what the running client said before it
/// was asked to stop, and `saved` what its files say when it isn't running.
fn started_by_user(there: db::There, seen: Option<bool>, saved: Option<bool>) -> bool {
    use db::There;
    match seen.or(saved) {
        Some(true) => true,
        Some(false) => there == There::AskedToStop,
        None => matches!(there, There::Running | There::AskedToStop),
    }
}

impl Core {
    /// Open the database, start the engine and restore every saved torrent.
    pub async fn start(config: CoreConfig) -> Result<Self, CoreError> {
        std::fs::create_dir_all(&config.data_dir)?;
        std::fs::create_dir_all(&config.download_dir)?;
        let db_path = config.data_dir.join("apitorrent.db");
        let db = tokio::task::spawn_blocking(move || Database::open(&db_path))
            .await
            .expect("database open panicked")?;
        let root = roots::root_for(&db, &config.download_dir)?;
        roots::write_marker(&root);
        identity_removed::retire(&db)?;
        let stored = db.meta(SETTINGS_KEY)?;
        let settings = settings::from_stored(stored.as_deref(), &config.session)
            .map_err(CoreError::InvalidRequest)?;
        let mut session_config = config.session.clone();
        // Before the session opens anything: none of it may go out another way.
        let spaces: BTreeMap<SpaceId, Space> =
            db.spaces()?.into_iter().map(|s| (s.id, s)).collect();
        session_config.networks = settings::networks(&settings, spaces.values());
        session_config.webrtc = settings::webrtc(&settings);
        // Force proxy: what can't go through the proxy doesn't start at all, whatever the
        // discovery settings say (`ports::apply_discovery` only ever turns these off).
        if settings::forces_proxy(&settings) {
            session_config.dht = None;
            session_config.lsd = None;
            session_config.utp = false;
            session_config.port_mapping = None;
            tracing::info!("force proxy: starting without the DHT, LSD, uTP and port forwarding");
        }
        // The DHT starts from the nodes it knew last time, when there is saved state.
        if let Some(dht) = session_config.dht.as_mut()
            && dht.state.is_none()
            && let Some(saved) = db.meta(DHT_STATE_KEY)?
            && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(saved)
        {
            dht.state = apitorrent_dht::PersistedState::from_bytes(&bytes).ok();
        }
        let automation = automation::Automation::open(&config.data_dir)?;
        let seen_on_internet = db.seen_on_internet()?;
        let db = Arc::new(Mutex::new(db));
        session_config.i2p = i2p::config(&settings);
        session_config.i2p_keys = Arc::new(i2p::StoredKeys(db.clone()));
        let session = Session::start(session_config).await?;
        tracing::info!(peer_port = session.listen_port(), "engine started");
        let core = Core {
            inner: Arc::new(Inner {
                config,
                db,
                session,
                torrents: Torrents::new(),
                refreshed_writes: std::sync::atomic::AtomicU64::new(u64::MAX),
                saved_writes: std::sync::atomic::AtomicU64::new(u64::MAX),
                resummarize: Mutex::default(),
                networks: Mutex::default(),
                showing: Mutex::default(),
                queue_was_limited: std::sync::atomic::AtomicBool::new(false),
                pending: RwLock::new(HashMap::new()),
                seen_on_internet: i2p::SeenOnInternet::new(seen_on_internet),
                swarms: Mutex::new(HashMap::new()),
                spaces: RwLock::new(spaces),
                store: Store::new(),
                stop: Notify::new(),
                settings: RwLock::new(settings),
                supersede_pending: Mutex::new(HashMap::new()),
                fingerprints: RwLock::new(HashMap::new()),
                stopping: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                seeding: Mutex::default(),
                seed_clock: Mutex::new(SeedClock {
                    counted: std::time::Instant::now(),
                    limited: true,
                }),
                roots: RwLock::new(vec![root]),
                automation,
                adapters: adapters::AdapterState::default(),
                searches: search::Searches::default(),
                cross_seeds: cross_seed::CrossSeeds::default(),
                library: library_index::LibraryState::default(),
                reuse: share::ReuseBook::default(),
                jobs: Arc::default(),
                moving: moving::Moving::default(),
                piece_maps: piece_map::PieceMaps::default(),
                transfer: transfer::Transfer::default(),
                pack_starting: tokio::sync::Mutex::default(),
                moving_files: Mutex::default(),
                move_lock: tokio::sync::Mutex::new(()),
                placing: tokio::sync::Mutex::new(()),
                recording: tokio::sync::RwLock::new(()),
                files_locks: Mutex::new(HashMap::new()),
                floor: disk_floor::Floor::default(),
                catching_up: tokio::sync::Mutex::new(()),
                tagging: tokio::sync::Mutex::new(()),
                blocklist: blocklist::BlocklistState::default(),
                countries: countries::CountriesState::default(),
                watch: crate::watch_folders::WatchState::default(),
                following: following::Following::default(),
                alt_speeds: speeds::AltSpeedsState::default(),
                programs: std::sync::OnceLock::new(),
                trash: trash::TrashState::default(),
                read_only_folder: read_only_folder::FolderState::default(),
                unpacks: unpack::Unpacks::default(),
                media: media::MediaState::default(),
                insides: inside::Insides::default(),
                in_use: in_use::InUse::default(),
                local_key: in_use::LocalKey::default(),
                leftovers: leftovers::LeftoversSlot::default(),
                backup: backup::BackupState::default(),
                downloads: downloads::Downloads::default(),
                news: usenet::News::default(),
            }),
        };
        core.restore_alt_speeds().await?;
        core.apply_session_settings();
        // Before any torrent starts, so a listed peer is refused from the first connection.
        core.restore_blocklist().await;
        core.restore_plugin_blocklists().await;
        core.settle_backups().await;
        core.settle_trash().await?;
        core.restore_transfer().await?;
        core.restore().await?;
        core.restore_news_servers().await?;
        core.restore_downloads().await?;
        core.restore_unpacks().await?;
        core.restore_cross_seeds().await?;
        core.load_fingerprints().await;
        match core.db(|db| db.seed_states()).await {
            Ok(rows) => core
                .inner
                .seeding
                .lock()
                .expect("seeding lock poisoned")
                .extend(rows),
            Err(e) => tracing::warn!(error = %e, "could not load seeding state"),
        }
        match core.db(|db| db.reuse()).await {
            Ok(rows) => core.inner.reuse.load(rows),
            Err(e) => tracing::warn!(error = %e, "could not load file reuse records"),
        }
        core.apply_queue().await;
        tokio::spawn(core.clone().background());
        tokio::spawn(core.clone().fingerprinter());
        tokio::spawn(core.clone().sharer());
        tokio::spawn(core.clone().automation_loop());
        tokio::spawn(core.clone().mover());
        tokio::spawn(core.clone().blocklist_loop());
        tokio::spawn(core.clone().watch_loop());
        tokio::spawn(core.clone().follow_loop());
        tokio::spawn(core.clone().floor_loop());
        tokio::spawn(core.clone().trash_loop());
        tokio::spawn(core.clone().unpack_loop());
        tokio::spawn(core.clone().cross_seed_loop());
        tokio::spawn(core.clone().backup_loop());
        tokio::spawn(core.clone().media_cache_loop());
        tokio::spawn(core.clone().covers_loop());
        core.start_library().await;
        core.go_on_with_moves().await;
        Ok(core)
    }

    pub fn settings(&self) -> Settings {
        self.inner
            .settings
            .read()
            .expect("settings lock poisoned")
            .clone()
    }

    /// Replace the instance settings. They are stored, and apply at once: rates,
    /// connection limits, groups (torrents are regrouped by label), the queue, the proxy,
    /// the network interfaces, and the blocklist. A changed speed schedule takes over from
    /// the switch.
    ///
    /// The proxies' passwords are write-only (see [`apitorrent_types::ProxySettings`]): `None`
    /// keeps the stored one, an empty string removes it. Settings without `networks`
    /// keep the network interfaces, and those without `i2p`, `webrtc`, or the way to the proxy
    /// or the I2P router keep that.
    pub async fn set_settings(&self, mut new: Settings) -> Result<(), CoreError> {
        settings::keep_unsaid(&mut new, &self.settings());
        if new.unpack_passwords.is_none() {
            new.unpack_passwords = self.settings().unpack_passwords;
        }
        new.unpack_password_count = 0;
        if new.networks.is_none() {
            new.networks = self.settings().networks;
        }
        if new.webrtc.is_none() {
            new.webrtc = self.settings().webrtc;
        }
        new.new_torrent_trackers = clean_tiers(std::mem::take(&mut new.new_torrent_trackers))?;
        settings::validate(&new).map_err(CoreError::InvalidRequest)?;
        self.check_watch_folders(&mut new.watch_folders)?;
        self.check_read_only_folder(&mut new.read_only_folder)?;
        self.check_shares(&mut new.media)?;
        self.check_media_cache(&mut new.media)?;
        if let Some(folder) = unfinished::folder(&new.unfinished)
            && let Some(f) = new
                .watch_folders
                .iter()
                .find(|f| std::path::Path::new(&f.path).starts_with(&folder))
        {
            return Err(CoreError::InvalidRequest(text!(
                "{path} is a watch folder, so it can't be in the folder for unfinished files: torrents that download there could add others",
                path = f.path
            )));
        }
        let json = serde_json::to_string(&new).expect("settings serialize");
        self.db(move |db| db.set_meta(SETTINGS_KEY, &json)).await?;
        let old = std::mem::replace(
            &mut *self.inner.settings.write().expect("settings lock poisoned"),
            new,
        );
        // First, so nothing the rest starts goes out the old way.
        self.apply_networks().await?;
        self.inner.session.set_i2p(i2p::config(&self.settings()));
        self.blocklist_settings_changed(&old.blocklist);
        self.countries_settings_changed(&old.peer_countries);
        self.alt_speeds_settings_changed(&old.alt_speeds).await?;
        self.apply_session_settings();
        self.regroup().await;
        self.download_settings_changed();
        self.apply_queue().await;
        self.files_settings_changed(None);
        self.watch_folders_changed();
        self.cross_seed_settings_changed();
        self.backup_settings_changed();
        self.read_only_folder_changed(&old.read_only_folder);
        self.media_settings_changed(&old.media);
        if old.min_free_space != self.settings().min_free_space {
            self.inner.floor.wake.notify_one();
        }
        self.seed_limits_changed();
        self.refresh();
        Ok(())
    }

    /// Have the engine use the network interfaces the settings and the spaces name. In force
    /// when it returns.
    pub(crate) async fn apply_networks(&self) -> Result<(), CoreError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            // One at a time, each with what is set by then, so that the last one wins.
            let _one = core.inner.networks.lock().expect("networks lock poisoned");
            let networks = {
                let spaces = core.inner.spaces.read().expect("spaces lock poisoned");
                settings::networks(&core.settings(), spaces.values())
            };
            core.inner.session.set_networks(networks)
        })
        .await
        .expect("reading the network interfaces panicked")?;
        Ok(())
    }

    /// Push the settings' rates, connection limits and groups into the engine.
    fn apply_session_settings(&self) {
        let s = self.settings();
        let session = &self.inner.session;
        self.apply_speeds();
        session.set_encryption(settings::encryption_policy(s.encryption));
        // On both sides of the proxy, so that turning one off never lets the other's peers
        // through in between.
        let webrtc = settings::webrtc(&s);
        if !webrtc.on {
            set_webrtc(session, webrtc.clone());
        }
        if let Err(e) = session.set_proxy(settings::proxy_settings(&s)) {
            // Only stored settings from another version could get here; new ones are
            // validated, and a valid proxy always applies.
            tracing::error!(error = %e, "the proxy settings don't apply");
        }
        set_webrtc(session, webrtc);
        session.set_connection_limits(
            s.max_connections as usize,
            s.max_half_open as usize,
            u64::from(s.connect_rate),
        );
        session.set_max_open_files(s.max_open_files as usize);
        session.set_min_free_space(s.min_free_space);
        for (name, _) in session.groups() {
            if !s.groups.iter().any(|g| g.name == name) {
                session.remove_group(&name);
            }
        }
        for g in &s.groups {
            session.set_group(&g.name, settings::group_limits(g));
        }
        self.apply_space_limits();
    }

    /// Push every space's rates and connection limit into the engine.
    fn apply_space_limits(&self) {
        let session = &self.inner.session;
        for s in self
            .inner
            .spaces
            .read()
            .expect("spaces lock poisoned")
            .values()
        {
            session.set_space(&engine_space(s.id), spaces::engine_limits(&s.settings));
        }
    }

    /// Put every torrent in the group its label selects.
    async fn regroup(&self) {
        let s = self.settings();
        let changes: Vec<(TorrentHandle, EntryKey, Option<String>)> = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            torrents
                .iter_mut()
                .filter_map(|(key, e)| {
                    let group = settings::group_for(&s, e.label.as_deref()).map(str::to_owned);
                    (group != e.group).then(|| {
                        e.group.clone_from(&group);
                        (e.handle.clone(), key.engine(), group)
                    })
                })
                .collect()
        };
        for (handle, entry, group) in changes {
            handle.set_group(entry, group).await;
        }
    }

    /// Let the queue decide which torrents run: pause the ones over the limits, resume
    /// the ones that now fit. Torrents paused by the user or in error don't take part.
    async fn apply_queue(&self) {
        use std::sync::atomic::Ordering;
        // With no limits, nothing waits, and the pass (every torrent's stats, every second)
        // is only needed to let go of torrents queued while there were limits.
        let limited = self.queue_limited();
        let was_limited = self.inner.queue_was_limited.swap(limited, Ordering::SeqCst);
        if !limited
            && !self
                .inner
                .torrents
                .read()
                .expect("torrents lock poisoned")
                .values()
                .any(|e| e.queued)
        {
            self.run_downloads(None);
            return;
        }
        let q = self.settings().queue;
        // Downloads that aren't torrents take the same slots, or have their own.
        let own_slots = self.settings().downloads.own_slots;
        let downloads = self.queued_downloads();
        let mut running_downloads = own_slots.map(|n| Self::plan_own_slots(&downloads, n));
        let space_queues: HashMap<SpaceId, apitorrent_types::QueueSettings> = self
            .inner
            .spaces
            .read()
            .expect("spaces lock poisoned")
            .values()
            .map(|s| (s.id, spaces::queue_settings(&s.settings, &q)))
            .collect();
        let now = std::time::Instant::now();
        let slow_after = Duration::from_secs(u64::from(q.slow_after_secs));
        let mut actions = Vec::new();
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let mut by_space: BTreeMap<SpaceId, Vec<settings::QueueItem>> = BTreeMap::new();
            for (key, e) in torrents.iter_mut() {
                let stats = e.handle.stats();
                let mine = entry_stats(&stats, key);
                let running = !e.paused && !e.queued && stats.error.is_none();
                let below = if stats.finished {
                    mine.upload_rate < q.slow_upload_rate
                } else {
                    mine.download_rate < q.slow_download_rate
                };
                // Slowness counted while there were no limits is stale: start again.
                if limited && !was_limited {
                    e.slow_since = None;
                }
                if running && below && !e.low_space {
                    e.slow_since.get_or_insert(now);
                } else {
                    e.slow_since = None;
                }
                if !e.paused && stats.error.is_none() && mine.certificate.is_none() {
                    by_space
                        .entry(key.space)
                        .or_default()
                        .push(settings::QueueItem {
                            id: key.to_string(),
                            position: e.queue_position,
                            finished: stats.finished,
                            forced: e.forced,
                            slow: q.ignore_slow
                                && e.slow_since.is_some_and(|t| now - t >= slow_after),
                            no_room: e.low_space && !stats.finished,
                        });
                }
            }
            if own_slots.is_none() {
                for (space, item) in downloads {
                    by_space.entry(space).or_default().push(item);
                }
            }
            // Each space's own slots first, then the instance's across the spaces.
            let mut chosen: Vec<settings::QueueItem> = Vec::new();
            for (space, items) in &by_space {
                let sq = space_queues.get(space).unwrap_or(&q);
                let active = settings::plan(items, sq);
                chosen.extend(items.iter().filter(|i| active.contains(&i.id)).cloned());
            }
            let active = settings::plan(&chosen, &q);
            if own_slots.is_none() {
                running_downloads = Some(active.clone());
            }
            for (key, e) in torrents.iter_mut() {
                let stats = e.handle.stats();
                // One without a certificate that works can't run, so it takes nobody's turn.
                let cant = entry_stats(&stats, key).certificate.is_some();
                if e.paused || stats.error.is_some() || cant {
                    continue;
                }
                let run = active.contains(&key.to_string());
                if run && e.queued {
                    e.queued = false;
                    actions.push((e.handle.clone(), key.engine(), true));
                } else if !run && !e.queued {
                    e.queued = true;
                    actions.push((e.handle.clone(), key.engine(), false));
                }
            }
        }
        self.run_downloads(running_downloads.as_ref());
        for (handle, entry, run) in actions {
            if run {
                handle.resume_entry(entry).await;
            } else {
                handle.pause_entry(entry).await;
            }
        }
    }

    /// Change a torrent's own rate and connection limits.
    pub async fn set_torrent_limits(
        &self,
        key: &Key,
        limits: TorrentLimits,
    ) -> Result<(), CoreError> {
        let handle = self.handle(key)?;
        let k = key.clone();
        self.db(move |db| {
            db.set_limits(
                &k,
                limits.download_rate,
                limits.upload_rate,
                limits.max_connections,
                limits.upload_slots,
            )
        })
        .await?;
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.limits = limits;
        }
        handle.set_limits(key.engine(), engine_limits(limits)).await;
        Ok(())
    }

    /// Replace an entry's announce tiers. Each space's entry has its own list; a URL two
    /// running entries list is still announced once, by the older. Trackers that stay carry
    /// on where they were; dropped ones are told `stopped`. Tiers are trimmed and empty ones
    /// dropped. A magnet link still fetching its metadata can't be changed yet.
    pub async fn set_trackers(&self, key: &Key, tiers: Vec<Vec<String>>) -> Result<(), CoreError> {
        let tiers = clean_tiers(tiers)?;
        if self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .contains_key(key)
        {
            return Err(CoreError::InvalidRequest(text!(
                "its trackers can be changed once its metadata has arrived"
            )));
        }
        let (handle, own) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            (e.handle.clone(), e.torrent.trackers.clone())
        };
        // The .torrent's own list again is stored as no list of its own.
        let stored =
            (tiers != own).then(|| serde_json::to_string(&tiers).expect("tiers serialize"));
        let k = key.clone();
        self.db(move |db| db.set_trackers(&k, stored.as_deref()))
            .await?;
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.trackers.clone_from(&tiers);
        }
        handle.set_trackers(key.engine(), tiers).await;
        self.refresh();
        Ok(())
    }

    /// The tracker passkeys in the space's announce URLs (see [`passkeys`]).
    #[must_use]
    pub fn tracker_passkeys(&self, space: SpaceId) -> Vec<apitorrent_types::TrackerPasskey> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        passkeys::list(
            torrents
                .iter()
                .filter(|(k, _)| k.space == space)
                .map(|(_, e)| e.trackers.as_slice()),
        )
    }

    /// Put a new passkey in place of the passkey `req.id` on every torrent in the space
    /// that uses it. Neither passkey is logged or put in an error.
    pub async fn replace_tracker_passkey(
        &self,
        space: SpaceId,
        req: apitorrent_types::ReplacePasskeyRequest,
    ) -> Result<apitorrent_types::ReplacePasskeyReport, CoreError> {
        let new = req.new_passkey.trim();
        let mut old = None;
        let using: Vec<(Key, String, Vec<Vec<String>>)> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            torrents
                .iter()
                .filter(|(k, _)| k.space == space)
                .filter_map(|(k, e)| {
                    let key = passkeys::key_of(&e.trackers, &req.id)?;
                    old.get_or_insert_with(|| key.to_owned());
                    Some((k.clone(), e.name().to_owned(), e.trackers.clone()))
                })
                .collect()
        };
        let Some(old) = old else {
            return Err(CoreError::NotFound);
        };
        for (_, _, tiers) in &using {
            if let Some(why) = passkeys::unacceptable(tiers, &old, new) {
                return Err(CoreError::InvalidRequest(why));
            }
        }
        let mut report = apitorrent_types::ReplacePasskeyReport::default();
        // Magnets still fetching their metadata keep the magnet's trackers until then.
        report.skipped.extend(
            self.inner
                .pending
                .read()
                .expect("pending lock poisoned")
                .iter()
                .filter(|(k, p)| {
                    k.space == space
                        && passkeys::key_of(std::slice::from_ref(&p.magnet.trackers), &req.id)
                            .is_some()
                })
                .map(|(k, p)| apitorrent_types::ImportSkip {
                    name: p.name(&k.id).to_owned(),
                    reason: text!("still fetching its metadata; change it once that arrives"),
                }),
        );
        for (key, name, tiers) in using {
            match self
                .set_trackers(&key, passkeys::replaced(&tiers, &old, new))
                .await
            {
                Ok(()) => report.changed += 1,
                Err(e) => report.skipped.push(apitorrent_types::ImportSkip {
                    name,
                    reason: e
                        .text()
                        .map_words(&|s| apitorrent_tracker::passkey::redact_text(s).into_owned()),
                }),
            }
        }
        tracing::info!(
            changed = report.changed,
            skipped = report.skipped.len(),
            "replaced a tracker passkey"
        );
        Ok(report)
    }

    /// Change a torrent's label, which also picks its group.
    pub async fn set_label(&self, key: &Key, label: Option<String>) -> Result<(), CoreError> {
        self.store_label(key, label).await?;
        self.regroup().await;
        self.files_settings_changed(Some(key.clone()));
        self.refresh();
        Ok(())
    }

    /// Change a torrent's label without regrouping: [`Self::set_label`], or many of them
    /// followed by one regroup.
    async fn store_label(&self, key: &Key, label: Option<String>) -> Result<(), CoreError> {
        let label = label.map(|l| l.trim().to_owned()).filter(|l| !l.is_empty());
        if let Some(p) = self
            .inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .get_mut(key)
        {
            p.label.clone_from(&label);
        } else {
            self.handle(key)?;
        }
        let k = key.clone();
        let stored = label.clone();
        self.db(move |db| db.set_label(&k, stored.as_deref()))
            .await?;
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.label = label;
        }
        Ok(())
    }

    /// Change settings on several of a space's torrents (see [`BulkEdit`]). Each torrent
    /// is changed on its own, and one failing leaves the others changed.
    pub async fn bulk_edit(&self, space: SpaceId, edit: BulkEdit) -> BulkReport {
        let mut report = BulkReport::default();
        let mut relabelled = false;
        let failure = |id: &str, e: CoreError| BulkFailure {
            id: id.to_owned(),
            code: e.code().to_owned(),
            message: match e {
                CoreError::Database(_) | CoreError::Io(_) => {
                    tracing::error!(torrent = %id, error = %e, "bulk edit failed");
                    text!("internal error")
                }
                e => Text::of(&e),
            },
        };
        for id in &edit.ids {
            let key = Key::new(space, id.as_str());
            let outcome = self.bulk_edit_one(&key, &edit, &mut relabelled).await;
            match outcome {
                Ok(()) => report.updated.push(id.clone()),
                Err(e) => report.failed.push(failure(id, e)),
            }
        }
        if relabelled {
            self.regroup().await;
            // A new group can bring a different file order or move-completed setting.
            for id in &report.updated {
                self.files_settings_changed(Some(Key::new(space, id.as_str())));
            }
        }
        if edit.move_finished {
            // After the labels: they may say where to.
            for id in std::mem::take(&mut report.updated) {
                match self.move_finished(&Key::new(space, id.as_str())).await {
                    Ok(()) => report.updated.push(id),
                    Err(e) => report.failed.push(failure(&id, e)),
                }
            }
        }
        self.refresh();
        report
    }

    async fn bulk_edit_one(
        &self,
        key: &Key,
        edit: &BulkEdit,
        relabelled: &mut bool,
    ) -> Result<(), CoreError> {
        if edit.move_finished && edit.save_path.is_some() {
            return Err(CoreError::InvalidRequest(text!(
                "choose a new location or move finished files, not both"
            )));
        }
        if let Some(label) = &edit.label {
            self.store_label(key, Some(label.clone())).await?;
            *relabelled = true;
        }
        if let Some(tags) = edit.tags.as_ref().filter(|t| !t.is_empty()) {
            self.store_tags(key, tags).await?;
        }
        if let Some(limits) = &edit.limits {
            let current = self
                .inner
                .torrents
                .read()
                .expect("torrents lock poisoned")
                .get(key)
                .map(|e| e.limits)
                .ok_or(CoreError::NotFound)?;
            self.set_torrent_limits(key, limits.apply(current)).await?;
        }
        if let Some(seed) = &edit.seed_limits {
            self.set_seed_limits(key, seed.limits).await?;
        }
        if let Some(trackers) = edit.trackers.as_ref().filter(|t| !t.is_empty()) {
            let current = self.torrent_settings_of(key)?.trackers;
            let next = trackers.apply(&current);
            if next != current {
                self.set_trackers(key, next).await?;
            }
        }
        if let Some(policy) = edit.unwanted_policy {
            self.set_unwanted_policy(key, policy).await?;
        }
        // Last: once a move starts, the torrent refuses other changes until it is done.
        if let Some(save_path) = &edit.save_path {
            self.move_storage(key, save_path).await?;
        }
        Ok(())
    }

    /// The settings a [`BulkEdit`] changes, for each of `ids` in the space. Torrents not
    /// in the space are left out.
    #[must_use]
    pub fn torrent_settings(&self, space: SpaceId, ids: &[String]) -> Vec<TorrentSettings> {
        ids.iter()
            .filter_map(|id| self.torrent_settings_of(&Key::new(space, id.as_str())).ok())
            .collect()
    }

    fn torrent_settings_of(&self, key: &Key) -> Result<TorrentSettings, CoreError> {
        let summary = self.inner.store.get(key).ok_or(CoreError::NotFound)?;
        let effective_move = |own: Option<&MoveCompleted>| {
            crate::files::effective_move(
                &self.settings(),
                self.space_moves().get(&key.space),
                summary.group.as_deref(),
                own,
            )
        };
        if let Some(p) = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .get(key)
        {
            return Ok(TorrentSettings {
                effective_move_completed: effective_move(p.files.move_completed.as_ref()),
                id: key.id.clone(),
                save_path: summary.save_path,
                label: summary.label,
                tags: summary.tags,
                limits: TorrentLimits::default(),
                seed_limits: None,
                trackers: p.magnet.trackers.iter().map(|t| vec![t.clone()]).collect(),
                unwanted_policy: p.unwanted,
            });
        }
        let (limits, trackers, unwanted_policy, own_move) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            (
                e.limits,
                e.trackers.clone(),
                e.unwanted,
                e.files.move_completed.clone(),
            )
        };
        Ok(TorrentSettings {
            effective_move_completed: effective_move(own_move.as_ref()),
            id: key.id.clone(),
            save_path: summary.save_path,
            label: summary.label,
            tags: summary.tags,
            limits,
            seed_limits: self.seed_state(key).limits,
            trackers,
            unwanted_policy,
        })
    }

    /// Move a torrent or download in its space's queue. Positions are renumbered from 0.
    pub async fn queue_move(&self, key: &Key, to: QueueMove) -> Result<(), CoreError> {
        self.reorder_queue(key.space, |ids| {
            let from = ids
                .iter()
                .position(|k| k == key)
                .ok_or(CoreError::NotFound)?;
            let item = ids.remove(from);
            let dest = match to {
                QueueMove::Top => 0,
                QueueMove::Up => from.saturating_sub(1),
                QueueMove::Down => (from + 1).min(ids.len()),
                QueueMove::Bottom => ids.len(),
            };
            ids.insert(dest, item);
            Ok(())
        })
        .await
    }

    /// Place a set of torrents, as one block in their present queue order, right before or
    /// after `anchor` in their space's queue. Positions are renumbered from 0.
    pub async fn queue_place(
        &self,
        space: SpaceId,
        req: QueuePlaceRequest,
    ) -> Result<(), CoreError> {
        self.reorder_queue(space, |ids| {
            let moving: Vec<Key> = req
                .ids
                .iter()
                .map(|id| Key::new(space, id.clone()))
                .collect();
            let anchor = Key::new(space, req.anchor.clone());
            queue_order::place_in_queue(ids, &moving, &anchor, req.side)
        })
        .await
    }

    /// Reorder one space's queue with `f`, which gets every entry of the space in queue
    /// order, then store and apply the new positions.
    async fn reorder_queue(
        &self,
        space: SpaceId,
        f: impl FnOnce(&mut Vec<Key>) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let positions = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let mut pending = self.inner.pending.write().expect("pending lock poisoned");
            let mut order: Vec<(u32, Key)> = torrents
                .iter()
                .filter(|(k, _)| k.space == space)
                .map(|(k, e)| (e.queue_position, k.clone()))
                .chain(
                    pending
                        .iter()
                        .filter(|(k, _)| k.space == space)
                        .map(|(k, p)| (p.queue_position, k.clone())),
                )
                .chain(self.download_places(space))
                .collect();
            order.sort();
            let mut ids: Vec<Key> = order.into_iter().map(|(_, k)| k).collect();
            f(&mut ids)?;
            let positions: Vec<(Key, u32)> = ids
                .into_iter()
                .enumerate()
                .map(|(i, k)| (k, u32::try_from(i).unwrap_or(u32::MAX)))
                .collect();
            for (k, pos) in &positions {
                if let Some(e) = torrents.get_mut(k) {
                    e.queue_position = *pos;
                }
                if let Some(p) = pending.get_mut(k) {
                    p.queue_position = *pos;
                }
            }
            self.place_downloads(&positions);
            positions
        };
        self.db(move |db| db.set_queue_positions(&positions))
            .await?;
        self.apply_queue().await;
        self.refresh();
        Ok(())
    }

    /// Every file's path below the save path as `torrent` and `naming` give it.
    fn named_layout(torrent: &Torrent, naming: u8) -> rename::Layout {
        match naming_from_byte(naming) {
            Naming::Portable => None,
            other => torrent.info.paths(other).ok(),
        }
        .unwrap_or_else(|| torrent.info.files.iter().map(|f| f.path.clone()).collect())
    }

    /// Where each file of a layout is on disk under `save_path`.
    fn places(save_path: &std::path::Path, layout: &rename::Layout) -> Vec<PathBuf> {
        layout
            .iter()
            .map(|p| p.iter().fold(save_path.to_path_buf(), |a, x| a.join(x)))
            .collect()
    }

    /// Where a torrent's wanted files can be had from: files of other torrents, and of library
    /// folders. `targets` is where each would go; one that is there already is left out. Only
    /// looks. `None` when there is nothing to look among.
    async fn library_matches(
        &self,
        id: &str,
        torrent: &Arc<Torrent>,
        targets: Vec<PathBuf>,
        priorities: &[u8],
        partial: bool,
    ) -> Option<(Vec<library::Match>, Vec<library::Source>)> {
        // Only torrents that could supply a wanted file, by their metadata, are asked for
        // their state: asking every one made adding the n-th torrent cost n round trips.
        let (sources, lengths) = {
            let filter = library::Prefilter::new(torrent, priorities);
            if filter.is_empty() {
                return None;
            }
            let lengths = filter.lengths();
            let sources = self
                .library_sources(Some(id), |t| filter.could_supply(t))
                .await;
            (sources, lengths)
        };
        // Files in library folders are candidates too (see `folders`).
        let folder_files = self.folder_candidates(lengths).await;
        if sources.is_empty() && folder_files.is_empty() {
            return None;
        }
        let (new, prios) = (torrent.clone(), priorities.to_vec());
        tokio::task::spawn_blocking(move || {
            let mut matches = library::find_matches(&new, &targets, &prios, &sources, partial);
            let taken: std::collections::HashSet<usize> = matches.iter().map(|m| m.file).collect();
            matches.extend(folders::find_matches(
                &new,
                &targets,
                &prios,
                &folder_files,
                partial,
                &taken,
            ));
            (matches, sources)
        })
        .await
        .ok()
    }

    /// Link files the library already has into a new torrent's save path. Returns the
    /// indices of files shared with another torrent (hard links, which the engine treats
    /// as copy-on-write). Torrents the new one may take over wait for its check (see
    /// `settle_supersedes`). With `reuse`, that decides, whatever the settings say, and no
    /// torrent is taken over: both are meant to stay.
    async fn link_from_library(
        &self,
        key: &Key,
        torrent: &Arc<Torrent>,
        save_path: &std::path::Path,
        layout: &rename::Layout,
        priorities: &[u8],
        reuse: Option<cross_seed::Reuse>,
    ) -> Vec<usize> {
        let lib = self.settings().library;
        if !lib.enabled && reuse.is_none() {
            return Vec::new();
        }
        let targets = Self::places(save_path, layout);
        let partial = reuse.map_or(lib.partial_reuse, |r| r.partial);
        let Some((matches, sources)) = self
            .library_matches(&key.id, torrent, targets.clone(), priorities, partial)
            .await
        else {
            return Vec::new();
        };
        // A copy takes room. What isn't copied now can be shared once there is some.
        let allow_copy =
            reuse.map_or(lib.allow_copy, |r| r.copy) && !self.waits_for_room(save_path);
        let core = self.clone();
        let linked = tokio::task::spawn_blocking(move || {
            let mut done = Vec::new();
            let mut shared = Vec::new();
            let mut reused = Vec::new();
            for m in &matches {
                match library::materialize(&m.from, &targets[m.file], m.full, allow_copy) {
                    Some(how) => {
                        tracing::info!(
                            file = %targets[m.file].display(),
                            from = %m.source_id,
                            ?how,
                            full = m.full,
                            by = ?m.by,
                            "reused a file from the library"
                        );
                        if how.shared() {
                            shared.push(m.file);
                        }
                        reused.push(share::PendingReuse {
                            file: m.file,
                            // A library folder's file has no torrent name: show its file
                            // name (not its path, which is the server's business).
                            source_name: sources.iter().find(|s| s.id == m.source_id).map_or_else(
                                || {
                                    m.from.file_name().map_or_else(String::new, |n| {
                                        format!("library folder file {}", n.to_string_lossy())
                                    })
                                },
                                |s| core.name_of(&s.id, &s.torrent),
                            ),
                            source_id: m.source_id.clone(),
                            how,
                        });
                        done.push(m.clone());
                    }
                    None => {
                        tracing::debug!(file = %targets[m.file].display(), "could not link or copy");
                    }
                }
            }
            (shared, library::supersede_candidates(&done, &sources), reused)
        })
        .await
        .unwrap_or_default();
        let (linked, superseded, reused) = linked;
        // Recorded once the check says how much of each file held (see `settle_reuse`).
        self.inner.reuse.set_pending(&key.id, reused);
        if !superseded.is_empty() && reuse.is_none() {
            self.inner
                .supersede_pending
                .lock()
                .expect("supersede lock poisoned")
                .insert(key.clone(), superseded);
        }
        linked
    }

    /// A snapshot of the files of every torrent `keep` accepts, except `except`'s: where
    /// they are, what's complete, and their fingerprints. Each one costs a round trip to the
    /// torrent's actor, so callers narrow it down first. A torrent in several spaces is
    /// listed once, at its primary's files (the engine's own); a source's `id` is the
    /// torrent id, whichever spaces hold it.
    async fn library_sources(
        &self,
        except: Option<&str>,
        keep: impl Fn(&Torrent) -> bool,
    ) -> Vec<library::Source> {
        let mut entries: Vec<(SpaceId, LibrarySnapshot)> = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(k, e)| Some(k.id.as_str()) != except && keep(&e.torrent))
            .map(|(k, e)| {
                (
                    k.space,
                    (
                        k.id.clone(),
                        e.torrent.clone(),
                        Self::entry_paths(e),
                        e.handle.clone(),
                    ),
                )
            })
            .collect();
        // Only primaries: the engine's own files.
        {
            let swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            entries.retain(|(space, (id, ..))| swarms.get(id).is_some_and(|s| s.primary == *space));
        }
        let mut sources = Vec::with_capacity(entries.len());
        for (_, (sid, t, file_paths, handle)) in entries {
            let Some(have) = handle.have().await else {
                continue;
            };
            let placements = handle.placements();
            let paths: Vec<Option<PathBuf>> = file_paths
                .into_iter()
                .zip(placements)
                .map(|(p, pl)| (pl == Placement::Save).then_some(p))
                .collect();
            // Whether each one is still current is checked only if a match would use it.
            let fingerprints = {
                let fps = self
                    .inner
                    .fingerprints
                    .read()
                    .expect("fingerprints lock poisoned");
                if fps.is_empty() {
                    Vec::new()
                } else {
                    paths
                        .iter()
                        .map(|p| p.as_ref().and_then(|p| fps.get(p).copied()))
                        .collect()
                }
            };
            sources.push(library::Source {
                id: sid,
                torrent: t,
                paths,
                have,
                fingerprints,
            });
        }
        sources
    }

    async fn load_fingerprints(&self) {
        match self.db(|db| db.fingerprints()).await {
            Ok(rows) => {
                let mut map = self
                    .inner
                    .fingerprints
                    .write()
                    .expect("fingerprints lock poisoned");
                for (path, fp) in rows {
                    map.insert(PathBuf::from(path), fp);
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not load file fingerprints"),
        }
    }

    /// The files worth fingerprinting: complete, in a save path, with no `pieces root` from
    /// their torrent, and no current fingerprint. Also drops fingerprints of files no
    /// torrent has any more.
    async fn fingerprint_work(&self) -> Vec<PathBuf> {
        let sources = self.library_sources(None, |_| true).await;
        let mut wanted = Vec::new();
        let mut known: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for s in &sources {
            let layout = apitorrent_engine::layout::Layout::from_info(&s.torrent.info);
            for (i, (f, p)) in s.torrent.info.files.iter().zip(&s.paths).enumerate() {
                let Some(p) = p else { continue };
                known.insert(p.clone());
                if f.is_pad() || f.length == 0 || f.pieces_root.is_some() {
                    continue;
                }
                if !layout.file_pieces(i).all(|piece| s.have.get(piece)) {
                    continue;
                }
                let current = self
                    .inner
                    .fingerprints
                    .read()
                    .expect("fingerprints lock poisoned")
                    .get(p)
                    .is_some_and(|fp| fp.current(p));
                if !current {
                    wanted.push(p.clone());
                }
            }
        }
        let gone: Vec<String> = {
            let mut map = self
                .inner
                .fingerprints
                .write()
                .expect("fingerprints lock poisoned");
            let gone: Vec<PathBuf> = map
                .keys()
                .filter(|p| !known.contains(*p))
                .cloned()
                .collect();
            for p in &gone {
                map.remove(p);
            }
            gone.iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        };
        if !gone.is_empty() {
            let _ = self.db(move |db| db.delete_fingerprints(&gone)).await;
        }
        wanted.sort();
        wanted.dedup();
        wanted
    }

    /// Fingerprint every file that needs it now, at the configured rate (or flat out with
    /// `rate` 0 here meaning the setting). Returns how many were done. The background task
    /// calls this; tests call it directly.
    pub async fn fingerprint_now(&self) -> usize {
        let rate = self.settings().library.fingerprint_rate;
        let mut done = 0;
        for path in self.fingerprint_work().await {
            if self
                .inner
                .stopping
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                break;
            }
            let stop = self.inner.stopping.clone();
            let p = path.clone();
            let result =
                tokio::task::spawn_blocking(move || fingerprint::compute(&p, rate, &stop)).await;
            match result {
                Ok(Ok(fp)) => {
                    let key = path.to_string_lossy().into_owned();
                    if self
                        .db(move |db| db.set_fingerprint(&key, &fp))
                        .await
                        .is_ok()
                    {
                        self.inner
                            .fingerprints
                            .write()
                            .expect("fingerprints lock poisoned")
                            .insert(path, fp);
                        done += 1;
                    }
                }
                Ok(Err(fingerprint::Error::Stopped)) => break,
                Ok(Err(e)) => {
                    tracing::debug!(path = %path.display(), error = %e, "fingerprint skipped");
                }
                Err(e) => tracing::warn!(error = %e, "fingerprint task failed"),
            }
        }
        if done > 0 {
            tracing::info!(files = done, "fingerprinted files for future v2 matches");
        }
        done
    }

    /// Fingerprints files in idle time: a pass every few minutes, skipped while the library
    /// or fingerprinting is off, or while a torrent is being checked (both read the disk).
    async fn fingerprinter(self) {
        let mut tick = tokio::time::interval(FINGERPRINT_EVERY);
        tick.tick().await;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = self.inner.stop.notified() => return,
            }
            // A shutdown while a pass was running missed the notification above.
            if self
                .inner
                .stopping
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                return;
            }
            let lib = self.settings().library;
            if !lib.enabled || lib.fingerprint_rate == 0 {
                continue;
            }
            let checking = self
                .inner
                .torrents
                .read()
                .expect("torrents lock poisoned")
                .values()
                .any(|e| e.handle.state() == EngineState::Checking);
            if checking {
                continue;
            }
            self.fingerprint_now().await;
        }
    }

    /// Record the supersessions that the new torrents' checks proved: a candidate counts
    /// only if every file that took it over verified. Decided once, when the check ends;
    /// pieces downloaded later don't count, since they would be a different version.
    async fn settle_supersedes(&self) {
        let ready: Vec<(Key, TorrentHandle, Arc<Torrent>)> = {
            let pending = self
                .inner
                .supersede_pending
                .lock()
                .expect("supersede lock poisoned");
            if pending.is_empty() {
                return;
            }
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            pending
                .keys()
                .filter_map(|id| {
                    let e = torrents.get(id)?;
                    (e.handle.state() != EngineState::Checking)
                        .then(|| (id.clone(), e.handle.clone(), e.torrent.clone()))
                })
                .collect()
        };
        for (id, handle, torrent) in ready {
            // What the check found, not what is there now: pieces downloaded since would be
            // a different version's, and must not count as matching.
            let Some(have) = handle.checked() else {
                continue;
            };
            let Some(cands) = self
                .inner
                .supersede_pending
                .lock()
                .expect("supersede lock poisoned")
                .remove(&id)
            else {
                continue;
            };
            let layout = apitorrent_engine::layout::Layout::from_info(&torrent.info);
            for c in cands {
                if !library::files_verified(&layout, &have, &c.files) {
                    tracing::info!(torrent = %c.source_id, by = %id, "not superseded: the matched files differ");
                    continue;
                }
                // A pack supersedes only its own space's copy of a torrent.
                let source = Key::new(id.space, c.source_id.clone());
                self.superseded_by_pack(&source, &id.id).await;
            }
        }
        // Torrents removed before their check ended. (Locks in the same order as above:
        // the pending map first.)
        let mut pending = self
            .inner
            .supersede_pending
            .lock()
            .expect("supersede lock poisoned");
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        pending.retain(|id, _| torrents.contains_key(id));
    }

    /// Remember that the pack `by`, in the same space, has every file of `source`. Nothing
    /// happens when the space doesn't have `source` any more.
    async fn superseded_by_pack(&self, source: &Key, by: &str) {
        if !self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .contains_key(source)
        {
            return;
        }
        let (k, pack) = (source.clone(), by.to_owned());
        if self
            .db(move |db| db.set_superseded(&k, &pack, false))
            .await
            .is_ok()
            && let Some(e) = self
                .inner
                .torrents
                .write()
                .expect("torrents lock poisoned")
                .get_mut(source)
        {
            tracing::info!(torrent = %source, %by, "torrent superseded by a pack");
            e.superseded = adapters::Link::Pack(by.to_owned());
        }
    }

    /// Remember that a torrent came from another client, so dedupe leaves its files to
    /// an admin, and that it was added at `added_at`. Logged, not fatal, on failure.
    async fn record_imported(&self, row: db::ImportedRow, added_at: i64) {
        let stored = row.clone();
        let written = self
            .db(move |db| {
                db.set_imported(&stored)?;
                db.set_added_at(&stored.key, added_at)
            })
            .await;
        if let Err(e) = written {
            tracing::warn!(error = %e, "could not record an imported torrent");
            return;
        }
        if let Some(p) = self
            .inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .get_mut(&row.key)
        {
            p.added_at = added_at;
            p.imported_at = Some(row.imported_at);
        }
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(&row.key)
        {
            e.added_at = added_at;
        }
        self.show_imported(&row);
    }

    /// Show a torrent as imported (`TorrentSummary::imported_at`, `waiting_in` and
    /// `leftover_in`).
    fn show_imported(&self, row: &db::ImportedRow) {
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(&row.key)
        {
            e.set_imported(row);
        }
        self.refresh_one(&row.key);
    }

    /// Mark an imported torrent as taken over (the other client has stopped it) at `at`.
    async fn mark_taken_over(&self, key: &Key, at: i64) -> Result<(), CoreError> {
        let k = key.clone();
        self.db(move |db| db.set_taken_over(&k, at)).await?;
        self.set_waiting_in(key, None);
        // Its files are ours to rename and move now.
        let (core, key) = (self.clone(), key.clone());
        tokio::spawn(async move { core.sweep_moves(Some(&key), true).await });
        Ok(())
    }

    /// Show, or stop showing, a torrent as still another client's
    /// (`TorrentSummary::waiting_in`).
    fn set_waiting_in(&self, key: &Key, origin: Option<ImportOrigin>) {
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.waiting_in = origin;
        }
        self.refresh_one(key);
    }

    /// Take the picked settings of another client over: for the instance when it is the
    /// default space, else for the space. Its folder for completed torrents is the space's
    /// either way. Returns what couldn't be taken.
    async fn take_client_settings(
        &self,
        space: SpaceId,
        state: &apitorrent_import::ClientState,
        pick: apitorrent_types::ImportSettingsPick,
        map: &[(String, String)],
    ) -> Result<Vec<Text>, CoreError> {
        if !pick.any() {
            return Ok(Vec::new());
        }
        let target = self.space(space)?;
        let mut s = target.settings.clone();
        let warning = client_import::apply_space_move(
            &mut s,
            &target.slug,
            &self.settings().move_completed,
            state,
            pick,
            map,
        );
        if space == DEFAULT_SPACE {
            let mut s = self.settings();
            client_import::apply_instance_settings(&mut s, &state.settings, pick);
            self.set_settings(s).await?;
        } else {
            client_import::apply_space_settings(&mut s, &state.settings, pick);
        }
        if s != target.settings {
            let update = apitorrent_types::spaces::UpdateSpaceRequest {
                name: target.name,
                description: target.description,
                settings: s,
            };
            self.update_space(space, update).await?;
        }
        Ok(warning.into_iter().collect())
    }

    /// What another client holds, for choosing what to import into `space`: each
    /// torrent with its label, trackers, path and progress, whether the space has it
    /// already, and why it couldn't be imported. Reads only.
    pub async fn preview_import(
        &self,
        space: SpaceId,
        client: ClientKind,
        req: apitorrent_types::ImportPreviewRequest,
    ) -> Result<apitorrent_types::ImportPreview, CoreError> {
        use apitorrent_types::{ImportPreview, ImportPreviewTorrent};
        let target_space = self.space(space)?;
        let origin = ImportOrigin::here(client, req.config_dir.clone());
        // On another machine, the paths are that machine's: the files get new ones here.
        let elsewhere = req.connection.is_some();
        let (state, host) = if let Some(id) = &req.connection {
            let host = self.machine_host(space, id).await?;
            let state = clients::load_from(&host, &origin, None).await;
            (state.map_err(CoreError::InvalidRequest)?, host)
        } else {
            (load_client(origin.clone()).await?, clients::Host::here())
        };
        let reach = clients::probe(&host, &origin).await;
        let map: Vec<(String, String)> = req
            .path_map
            .iter()
            .map(|m| (m.from.clone(), m.to.clone()))
            .collect();
        let download_dir = self.download_dir(space);
        let present: HashSet<String> = if req.new_space {
            HashSet::new()
        } else {
            self.present(space)
        };
        let roots: &[String] = if req.new_space || elsewhere {
            &[]
        } else {
            &target_space.settings.storage_roots
        };
        // Looking for every file is disk work: off the async runtime.
        let (state, summaries, mut lost) = {
            let (map, download_dir) = (map.clone(), download_dir.clone());
            tokio::task::spawn_blocking(move || {
                let summaries = client_import::summarize(&state, &map, &download_dir);
                let lost = if elsewhere {
                    HashMap::new()
                } else {
                    client_import::files_problems(&state, &map, &download_dir)
                };
                (state, summaries, lost)
            })
            .await
            .expect("looking at a client's torrents panicked")
        };
        let mut labels: Vec<String> = summaries.iter().filter_map(|s| s.label.clone()).collect();
        labels.sort();
        labels.dedup();
        let mut trackers: Vec<String> = summaries.iter().flat_map(|s| s.hosts.clone()).collect();
        trackers.sort();
        trackers.dedup();
        let torrents = summaries
            .into_iter()
            .map(|s| {
                let outside =
                    !roots.is_empty() && !roots.iter().any(|r| s.save_path.starts_with(r.as_str()));
                let problem = s.error.clone().or_else(|| {
                    outside.then(|| {
                        text!(
                            "{folder} is outside space {space}'s storage roots",
                            folder = s.save_path.display(),
                            space = target_space.slug
                        )
                    })
                });
                let d = s.details;
                ImportPreviewTorrent {
                    present: present.contains(&s.id),
                    files_problem: lost.remove(&s.id),
                    id: s.id,
                    name: s.name,
                    label: s.label,
                    tags: s.tags,
                    trackers: s.hosts,
                    save_path: s.save_path.to_string_lossy().into_owned(),
                    size: s.size,
                    progress: s.progress,
                    paused: s.paused,
                    leftover: s.leftover,
                    problem,
                    private: d.private,
                    limits: d.limits,
                    seed_limits: d.seed_limits,
                    skipped_files: d.skipped_files,
                    renamed_files: d.renamed_files,
                    downloaded: d.downloaded,
                    uploaded: d.uploaded,
                    seeding_secs: d.seeding_secs,
                    queue: d.queue,
                    added_at: d.added_at,
                    edited_trackers: d.edited_trackers,
                    move_completed: d.move_completed,
                    sequential: d.sequential,
                    first_last: d.first_last,
                    super_seed: d.super_seed,
                    not_carried: d.not_carried,
                }
            })
            .collect();
        Ok(ImportPreview {
            torrents,
            labels,
            trackers,
            download_location: state
                .settings
                .download_location
                .as_deref()
                .map(|p| import::remap(p, &map)),
            suggested_slug: client_import::suggested_slug(client, Path::new(&req.config_dir)),
            settings: client_import::settings_view(
                client,
                &state.settings,
                (!elsewhere).then_some(map.as_slice()),
            ),
            label_options: state.label_options,
            reach,
            warnings: state.warnings,
        })
    }

    /// Bring another client's torrents into a space: files where that client left them,
    /// progress from its resume data (validated against the files on disk, so nothing is
    /// rehashed), labels, queue order, per-torrent limits and all-time totals. Torrents the
    /// space already has are left alone, so importing twice is safe. See `client_import`.
    /// Waits until it's done; [`Core::start_import`] runs it in the background.
    pub async fn import_client(
        &self,
        space: SpaceId,
        client: ClientKind,
        req: apitorrent_types::ImportRequest,
    ) -> Result<apitorrent_types::ImportReport, CoreError> {
        self.import_client_with(space, client, req, &Progress::none())
            .await
    }

    /// Start [`Core::import_client`] as a background job, and return it at once. Refused
    /// while another import into the space runs.
    pub fn start_import(
        &self,
        space: SpaceId,
        client: ClientKind,
        req: apitorrent_types::ImportRequest,
    ) -> Result<apitorrent_types::Job, CoreError> {
        self.space(space)?;
        let progress = self
            .inner
            .jobs
            .start(apitorrent_types::JobKind::Import, Some(client), space)
            .ok_or_else(|| {
                CoreError::Busy(text!("an import into this space is already running"))
            })?;
        let job = self.inner.jobs.get(progress.id()).expect("just started");
        let core = self.clone();
        tokio::spawn(async move {
            let outcome = match core.import_client_with(space, client, req, &progress).await {
                Ok(report) => apitorrent_types::JobOutcome::Import { report },
                Err(e) => apitorrent_types::JobOutcome::Failed {
                    message: Text::of(&e),
                },
            };
            progress.finish(outcome);
        });
        Ok(job)
    }

    /// Start [`Core::take_over`] as a background job, and return it at once. Refused while
    /// another take-over in the space runs.
    pub fn start_take_over(
        &self,
        space: SpaceId,
        req: apitorrent_types::TakeOverRequest,
    ) -> Result<apitorrent_types::Job, CoreError> {
        self.space(space)?;
        let progress = self
            .inner
            .jobs
            .start(apitorrent_types::JobKind::TakeOver, None, space)
            .ok_or_else(|| {
                CoreError::Busy(text!("a take-over in this space is already running"))
            })?;
        let job = self.inner.jobs.get(progress.id()).expect("just started");
        let core = self.clone();
        tokio::spawn(async move {
            let outcome = match core.take_over_with(space, &req, &progress).await {
                Ok(report) => apitorrent_types::JobOutcome::TakeOver { report },
                Err(e) => apitorrent_types::JobOutcome::Failed {
                    message: Text::of(&e),
                },
            };
            progress.finish(outcome);
        });
        Ok(job)
    }

    /// One of `space`'s background jobs.
    pub fn job(&self, space: SpaceId, id: u64) -> Result<apitorrent_types::Job, CoreError> {
        self.inner
            .jobs
            .get(id)
            .filter(|j| j.space == space)
            .ok_or(CoreError::NotFound)
    }

    /// `space`'s background jobs, running and recently finished, oldest first.
    pub fn jobs(&self, space: SpaceId) -> Vec<apitorrent_types::Job> {
        self.inner.jobs.in_space(space)
    }

    /// Tell one of `space`'s running jobs to stop. It ends soon after, as cancelled.
    pub fn cancel_job(&self, space: SpaceId, id: u64) -> Result<(), CoreError> {
        let job = self.job(space, id)?;
        // One that ended just now did what was asked of it.
        if job.outcome.is_some() || self.inner.jobs.cancel(id) {
            return Ok(());
        }
        Err(CoreError::InvalidRequest(text!(
            "this kind of job can't be cancelled"
        )))
    }

    /// Forget one of `space`'s finished jobs. What it did stays done.
    pub fn forget_job(&self, space: SpaceId, id: u64) -> Result<(), CoreError> {
        self.job(space, id)?;
        if self.inner.jobs.forget(id) {
            Ok(())
        } else {
            Err(CoreError::Busy(text!("the job is still running")))
        }
    }

    async fn import_client_with(
        &self,
        space: SpaceId,
        client: ClientKind,
        req: apitorrent_types::ImportRequest,
        progress: &Progress,
    ) -> Result<apitorrent_types::ImportReport, CoreError> {
        let pick = req.options.settings;
        let mut warnings = Vec::new();
        if pick.any() {
            progress.phase(text!("Reading {client}'s state", client), 0);
            let origin = ImportOrigin::here(client, req.config_dir.clone());
            let state = load_client(origin).await?;
            let map: Vec<(String, String)> = req
                .path_map
                .iter()
                .map(|m| (m.from.clone(), m.to.clone()))
                .collect();
            warnings = self.take_client_settings(space, &state, pick, &map).await?;
        }
        let mut report = self.import_torrents(space, client, req, progress).await?;
        report.warnings.extend(warnings);
        Ok(report)
    }

    /// The ids of the space's torrents, magnet links still without metadata too.
    fn present(&self, space: SpaceId) -> HashSet<String> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let pending = self.inner.pending.read().expect("pending lock poisoned");
        torrents
            .keys()
            .chain(pending.keys())
            .filter(|k| k.space == space)
            .map(|k| k.id.clone())
            .collect()
    }

    /// An import, without taking the client's own settings.
    async fn import_torrents(
        &self,
        space: SpaceId,
        client: ClientKind,
        req: apitorrent_types::ImportRequest,
        progress: &Progress,
    ) -> Result<apitorrent_types::ImportReport, CoreError> {
        use apitorrent_types::{ImportReport, ImportSkip};
        /// Torrents written to the database per transaction: few commits, and the database
        /// isn't held long at a time.
        const BATCH: usize = 64;
        let target_space = self.space(space)?;
        progress.phase(text!("Reading {client}'s state", client), 0);
        let origin = ImportOrigin::here(client, req.config_dir.clone());
        let mut state = load_client(origin.clone()).await?;
        let pick = req.options.settings;
        let map: Vec<(String, String)> = req
            .path_map
            .iter()
            .map(|m| (m.from.clone(), m.to.clone()))
            .collect();
        let present = self.present(space);
        let download_dir = self.download_dir(space);
        let first_position = self.next_queue_position(space);
        progress.phase(text!("Reading the torrents"), 0);
        let choices = catch_up::ImportChoices {
            path_map: map,
            options: req.options.clone(),
            skipped: Vec::new(),
        };
        // Parsing every .torrent is CPU work: off the async runtime.
        let planner = {
            let slug = target_space.slug.clone();
            let roots = target_space.settings.storage_roots.clone();
            let (paused, choices) = (req.paused || req.take_over, choices.clone());
            let download_dir = download_dir.clone();
            let limits_per_torrent = space != DEFAULT_SPACE && pick.seed_limits;
            let i2p = i2p::config(&self.settings()).is_some();
            Arc::new(move |state: &apitorrent_import::ClientState| {
                client_import::plan(
                    state,
                    &client_import::Target {
                        space,
                        slug: &slug,
                        roots: &roots,
                        download_dir: &download_dir,
                        present: &present,
                        map: &choices.path_map,
                        paused,
                        limits_per_torrent,
                        options: &choices.options,
                        first_position,
                        i2p,
                    },
                )
            })
        };
        let (mut state, not_selected, mut plan) = {
            let (filter, map, planner) = (
                req.filter.clone(),
                choices.path_map.clone(),
                planner.clone(),
            );
            tokio::task::spawn_blocking(move || {
                let not_selected = client_import::select(&mut state, &filter, &map, &download_dir);
                let plan = planner(&state);
                (state, not_selected, plan)
            })
            .await
            .expect("import planner panicked")
        };
        let mut warnings = state.warnings.clone();
        // Nothing starts here while the other client still runs it.
        if !client_import::running_ids(&plan).is_empty() {
            progress.phase(text!("Pausing them in {client}", client), 0);
        }
        let stopped =
            client_import::take_over_running(&mut plan, &origin, req.login.as_ref(), &mut warnings)
                .await;
        if let Some(stopped) = stopped {
            let origin = origin.clone();
            plan = tokio::task::spawn_blocking(move || {
                stopped.catch_up(&mut state, &origin, plan, &*planner)
            })
            .await
            .expect("import planner panicked");
        }
        let taken_over_at = stopped.map(|s| s.at);
        let mut report = ImportReport {
            warnings,
            skipped: plan.skipped.clone(),
            not_selected,
            ..ImportReport::default()
        };
        report
            .skipped
            .extend(plan.already.iter().map(|name| ImportSkip {
                name: name.clone(),
                reason: text!("already in this space"),
            }));
        let total = u32::try_from(plan.torrents.len() + plan.magnets.len()).unwrap_or(u32::MAX);
        progress.phase(text!("Adding torrents"), total);
        let mut added_ids = Vec::new();
        for m in plan.magnets {
            progress.working_on(&m.name);
            let added = self
                .add(
                    space,
                    AddTorrentRequest {
                        save_path: Some(m.row.save_path.clone()),
                        paused: m.row.paused,
                        label: m.row.label.clone(),
                        tags: m.row.tags.clone(),
                        // It keeps the choices made in the other client.
                        skip_files: Some(false),
                        top_folder: Some(TopFolder::AsIs),
                        ..AddTorrentRequest::new(AddSource::Magnet { uri: m.uri.clone() })
                    },
                )
                .await;
            match added {
                Ok(id) => {
                    let mut row = m.row.clone();
                    row.id = id;
                    added_ids.push(row.id.clone());
                    let imported = client_import::imported_row(
                        &row,
                        &m.client_id,
                        &origin,
                        taken_over_at,
                        false,
                        m.there,
                        &choices,
                    );
                    self.record_imported(imported, row.added_at).await;
                    report.imported.push(m.name);
                }
                Err(e) => report.skipped.push(ImportSkip {
                    name: m.name,
                    reason: Text::of(&e),
                }),
            }
            progress.step(None);
        }
        // Where a torrent keeps held files depends only on its save path's volume: probe
        // each save path once, not once per torrent.
        let held_dirs: HashMap<PathBuf, PathBuf> = {
            let data = self.inner.config.data_dir.clone();
            let saves: HashSet<PathBuf> = plan
                .torrents
                .iter()
                .map(|t| PathBuf::from(&t.row.save_path))
                .collect();
            tokio::task::spawn_blocking(move || {
                saves
                    .into_iter()
                    .map(|save| {
                        let dir = held_dir_for(&data, &save);
                        (save, dir)
                    })
                    .collect()
            })
            .await
            .expect("held path probe panicked")
        };
        let mut torrents = plan.torrents.into_iter().peekable();
        while torrents.peek().is_some() {
            let mut batch: Vec<client_import::PlannedTorrent> =
                torrents.by_ref().take(BATCH).collect();
            for t in &mut batch {
                let held = held_dirs[Path::new(&t.row.save_path)].join(&t.row.id);
                t.row.held_path = Some(held.to_string_lossy().into_owned());
            }
            progress.working_on(&batch[0].name);
            // One transaction for the batch's rows, seeding times, file options and import
            // records.
            let rows: Vec<_> = batch
                .iter()
                .map(|t| db::NewImport {
                    row: t.row.clone(),
                    seed: t.seed,
                    files: t.files.clone(),
                    imported: Some(client_import::imported_row(
                        &t.row,
                        &t.client_id,
                        &origin,
                        taken_over_at,
                        t.leftover,
                        t.there,
                        &choices,
                    )),
                    certificate: t.certificate.clone(),
                })
                .collect();
            let imported: Vec<db::ImportedRow> =
                rows.iter().filter_map(|r| r.imported.clone()).collect();
            let written = self.db(move |db| db.insert_imported(&rows)).await?;
            for ((t, imported), stored) in batch.into_iter().zip(imported).zip(written) {
                if let Err(e) = stored {
                    report.skipped.push(ImportSkip {
                        name: t.name,
                        reason: Text::raw(e),
                    });
                    progress.step(None);
                    continue;
                }
                let (id, name) = (t.row.id.clone(), t.name.clone());
                match self.spawn_planned(t, &imported, None).await {
                    Ok(()) => {
                        added_ids.push(id);
                        report.imported.push(name);
                    }
                    Err(e) => report.skipped.push(ImportSkip {
                        name,
                        reason: Text::of(&e),
                    }),
                }
                progress.step(None);
            }
            // Show what has arrived so far, rather than everything at the end.
            self.refresh();
        }
        tracing::info!(
            space = %target_space.slug,
            imported = report.imported.len(),
            skipped = report.skipped.len(),
            %client,
            "import finished"
        );
        // No ids would mean every torrent still waiting in the space.
        if req.take_over && !added_ids.is_empty() {
            let login = req.login.map(|login| apitorrent_types::TakeOverLogin {
                client,
                config_dir: origin.config_dir.clone(),
                login,
            });
            let these = apitorrent_types::TakeOverRequest {
                ids: added_ids,
                logins: login.into_iter().collect(),
            };
            match Box::pin(self.take_over_with(space, &these, progress)).await {
                Ok(moved) => report.take_over = Some(moved),
                // What was imported stays, waiting: no reason to call the import failed.
                Err(e) => report.warnings.push(text!(
                    "{why}. What isn't running here yet is paused here, and can still be moved over.",
                    why = e.text()
                )),
            }
        }
        progress.phase(text!("Starting them"), total);
        self.apply_queue().await;
        self.refresh();
        Ok(report)
    }

    /// Start an imported torrent that is stored, or remove it again when that fails.
    async fn spawn_planned(
        &self,
        t: client_import::PlannedTorrent,
        imported: &db::ImportedRow,
        placements: Option<Vec<Placement>>,
    ) -> Result<(), CoreError> {
        let key = imported.key.clone();
        let paused = t.row.paused;
        let spawned = self
            .spawn_entry(Spawn {
                key: key.clone(),
                peers: Vec::new(),
                trackers: t.torrent.trackers.clone(),
                network: t.row.network,
                torrent: t.torrent,
                save_path: PathBuf::from(&t.row.save_path),
                held_path: PathBuf::from(t.row.held_path.expect("set before it is stored")),
                have: t.have,
                check_missing: t.check_missing,
                placements,
                paused,
                file_priorities: t.row.file_priorities.unwrap_or_default(),
                unwanted: UnwantedPolicy::Hold,
                label: t.label,
                tags: t.row.tags,
                added_at: t.row.added_at,
                completed: t.row.completed,
                totals: (t.row.downloaded_total, t.row.uploaded_total),
                queue_position: t.row.queue_position,
                limits: t.limits,
                queued: !paused && self.queue_limited(),
                naming: 0,
                linked: Vec::new(),
                file_paths: t.file_paths,
                files: t.files,
                tracker_session: None,
            })
            .await;
        if let Err(e) = spawned {
            let _ = self.db(move |db| db.remove_torrent(&key)).await;
            return Err(e);
        }
        self.inner
            .seeding
            .lock()
            .expect("seeding lock poisoned")
            .insert(key, t.seed);
        self.show_imported(imported);
        Ok(())
    }

    /// Add a torrent that was moved here from another machine, with its files in place.
    async fn add_moved(
        &self,
        mut t: client_import::PlannedTorrent,
        imported: db::ImportedRow,
        placements: Vec<Placement>,
    ) -> Result<(), CoreError> {
        let data = self.inner.config.data_dir.clone();
        let save = PathBuf::from(&t.row.save_path);
        let held = tokio::task::spawn_blocking(move || held_dir_for(&data, &save))
            .await
            .expect("held path probe panicked");
        t.row.held_path = Some(held.join(&t.row.id).to_string_lossy().into_owned());
        let new = db::NewImport {
            row: t.row.clone(),
            seed: t.seed,
            files: t.files.clone(),
            imported: Some(imported.clone()),
            certificate: t.certificate.clone(),
        };
        let mut stored = self.db(move |db| db.insert_imported(&[new])).await?;
        stored.pop().expect("one was stored")?;
        self.spawn_planned(t, &imported, Some(placements)).await?;
        self.apply_queue().await;
        self.refresh();
        Ok(())
    }

    /// Remove superseded torrents whose tracker now says they're unregistered (their files
    /// stay: the torrent that superseded them holds the same data), and ask tracker
    /// adapters for the packs of unregistered torrents. See `adapters`.
    pub async fn retire_superseded(&self) {
        adapters::retire_superseded(self).await;
    }

    /// The naming for a new torrent saved under `save_path`: the setting, unless the
    /// filesystem there can't take native names.
    async fn choose_naming(&self, save_path: &std::path::Path) -> u8 {
        if self.settings().naming == apitorrent_types::NamingPolicy::Portable {
            return 0;
        }
        let path = save_path.to_path_buf();
        tokio::task::spawn_blocking(move || match probe_filesystem(&path) {
            Ok(fs) if fs.native_names => {
                if fs.case_insensitive {
                    2
                } else {
                    1
                }
            }
            Ok(_) => {
                tracing::info!(path = %path.display(), "filesystem needs portable names");
                0
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not probe the filesystem; using portable names");
                0
            }
        })
        .await
        .unwrap_or(0)
    }

    /// The end of a space's queue.
    fn next_queue_position(&self, space: SpaceId) -> u32 {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let pending = self.inner.pending.read().expect("pending lock poisoned");
        torrents
            .iter()
            .filter(|(k, _)| k.space == space)
            .map(|(_, e)| e.queue_position + 1)
            .chain(
                pending
                    .iter()
                    .filter(|(k, _)| k.space == space)
                    .map(|(_, p)| p.queue_position + 1),
            )
            .max()
            .unwrap_or(0)
            .max(self.downloads_end(space))
    }

    /// Whether any queue limit is set, the instance's or a space's, so new and restored
    /// torrents should wait for the queue's decision rather than start at once.
    fn queue_limited(&self) -> bool {
        let s = self.settings();
        s.queue.limited()
            || s.downloads.own_slots.is_some_and(|n| n != 0)
            || self
                .inner
                .spaces
                .read()
                .expect("spaces lock poisoned")
                .values()
                .any(|s| spaces::queue_limited(&s.settings))
    }

    pub fn store(&self) -> &Store {
        &self.inner.store
    }

    /// The directories this instance downloads into, each with a `.apitorrent-root` marker.
    pub fn storage_roots(&self) -> Vec<apitorrent_types::StorageRoot> {
        self.inner.roots.read().expect("roots lock").clone()
    }

    /// Replace a storage root's share locators (where other machines reach it), after
    /// checking and normalising them. Returns the updated root.
    pub async fn set_root_locators(
        &self,
        id: &str,
        locators: &[String],
    ) -> Result<apitorrent_types::StorageRoot, CoreError> {
        if !self.storage_roots().iter().any(|r| r.id == id) {
            return Err(CoreError::NotFound);
        }
        let normal = apitorrent_types::share::normalise_locators(locators)
            .map_err(CoreError::InvalidRequest)?;
        let (key, value) = (id.to_owned(), normal.clone());
        self.db(move |db| roots::save_locators(db, &key, &value))
            .await?;
        let mut roots = self.inner.roots.write().expect("roots lock");
        let root = roots
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or(CoreError::NotFound)?;
        root.locators = normal;
        Ok(root.clone())
    }

    /// Fetch a web locator's copy of a storage root's marker file, to tell an admin whether
    /// the URL serves that root. The locator needn't be saved yet.
    pub async fn check_root_locator(
        &self,
        id: &str,
        locator: &str,
    ) -> Result<apitorrent_types::LocatorCheck, CoreError> {
        if !self.storage_roots().iter().any(|r| r.id == id) {
            return Err(CoreError::NotFound);
        }
        let parsed = apitorrent_types::share::ShareLocator::parse(locator)
            .map_err(CoreError::InvalidRequest)?;
        if !parsed.protocol.is_web() {
            return Err(CoreError::InvalidRequest(text!(
                "only http:// and https:// locators can be checked from the server"
            )));
        }
        Ok(roots::check_web_locator(id, &parsed).await)
    }

    pub fn peer_port(&self) -> u16 {
        self.inner.session.listen_port()
    }

    /// Where the server's own requests go: any interface, or the ones in the settings. It
    /// follows them.
    pub fn net(&self) -> Net {
        self.inner.session.net()
    }

    /// The proxy that trackers, and the server's other requests to the internet, go through.
    pub fn tracker_proxy(&self) -> Option<apitorrent_engine::Proxy> {
        let settings = self.inner.session.proxy()?;
        settings.for_trackers().then_some(settings.proxy)
    }

    /// The server's network interfaces, and how those that torrents may use are doing.
    pub async fn network_overview(&self) -> apitorrent_types::network::NetworkOverview {
        let session = &self.inner.session;
        let of = |space: Option<&str>| settings::network_statuses(session.uplinks(space));
        let spaces = self.spaces().into_iter().filter_map(|s| {
            s.settings.networks.as_ref()?.own.as_ref()?;
            Some(apitorrent_types::network::SpaceNetworkStatus {
                networks: of(Some(&engine_space(s.id))),
                routes: routes::of_space(session, &engine_space(s.id)),
                space: s.slug,
            })
        });
        let (server, spaces) = (of(None), spaces.collect());
        apitorrent_types::network::NetworkOverview {
            interfaces: Self::network_interfaces().await,
            server,
            spaces,
            web: None,
            routes: routes::of_server(session),
        }
    }

    /// The network interfaces chosen for the web UI and API; `None`: as the server was
    /// started.
    pub async fn web_interfaces(&self) -> Result<Option<Vec<String>>, CoreError> {
        let Some(stored) = self.db(|db| db.meta(WEB_INTERFACES_KEY)).await? else {
            return Ok(None);
        };
        // Not guessed at: that could open the web UI to a network it was kept from.
        serde_json::from_str(&stored).map(Some).map_err(|e| {
            CoreError::InvalidRequest(
                text!("the stored network interfaces of the web UI can't be read"; e),
            )
        })
    }

    pub async fn set_web_interfaces(&self, chosen: Option<&[String]>) -> Result<(), CoreError> {
        let stored = chosen.map(|c| serde_json::to_string(c).expect("names serialize"));
        self.db(move |db| match &stored {
            Some(s) => db.set_meta(WEB_INTERFACES_KEY, s),
            None => db.remove_meta(WEB_INTERFACES_KEY),
        })
        .await
    }

    async fn network_interfaces() -> Vec<apitorrent_types::network::NetworkInterface> {
        tokio::task::spawn_blocking(settings::network_interfaces)
            .await
            .expect("reading the network interfaces panicked")
    }

    /// Addresses banned right now.
    pub fn bans(&self) -> Vec<apitorrent_types::Ban> {
        use apitorrent_engine::ban::BanReason as R;
        self.inner
            .session
            .bans()
            .into_iter()
            .map(|b| apitorrent_types::Ban {
                ip: b.host.to_string(),
                reason: match b.reason {
                    R::BadData => apitorrent_types::BanReason::BadData,
                    R::Untrusted => apitorrent_types::BanReason::Untrusted,
                    R::Manual => apitorrent_types::BanReason::Manual,
                },
                count: b.count,
                until: b
                    .until
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
            })
            .collect()
    }

    pub fn ban(&self, ip: &str) -> Result<(), CoreError> {
        let ip = ip
            .parse()
            .map_err(|_| CoreError::InvalidRequest(text!("not an IP address: {ip}", ip)))?;
        self.inner.session.ban(&ip);
        Ok(())
    }

    pub fn unban(&self, ip: &str) -> Result<(), CoreError> {
        let ip = ip
            .parse()
            .map_err(|_| CoreError::InvalidRequest(text!("not an IP address: {ip}", ip)))?;
        if self.inner.session.unban(&ip) {
            Ok(())
        } else {
            Err(CoreError::NotFound)
        }
    }

    /// A snapshot of one space's torrents (or every space's, for `None`) and the patches
    /// after it. Patches cover every space: see [`Patch::for_space`].
    pub fn subscribe(&self, space: Option<SpaceId>) -> (Snapshot, broadcast::Receiver<Arc<Patch>>) {
        self.inner.store.subscribe(space)
    }

    async fn db<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Database) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, CoreError> {
        let db = self.inner.db.clone();
        tokio::task::spawn_blocking(move || f(&mut db.lock().expect("database lock poisoned")))
            .await
            .expect("database task panicked")
            .map_err(CoreError::from)
    }

    /// Once, for torrents imported before completion dates were kept: take theirs from
    /// Deluge's resume data, where that is still there.
    async fn fill_completed(&self) -> Result<(), CoreError> {
        let done = self.db(|db| db.meta(COMPLETED_FILLED_KEY)).await?;
        if done.as_deref() == Some("1") {
            return Ok(());
        }
        let mut by_source: HashMap<String, Vec<db::ImportedRow>> = HashMap::new();
        for r in self.db(|db| db.imported()).await? {
            // Only Deluge's could be imported back then.
            if r.origin.client == ClientKind::Deluge && r.origin.machine.is_none() {
                by_source
                    .entry(r.origin.config_dir.clone())
                    .or_default()
                    .push(r);
            }
        }
        let mut unread = false;
        for (source, rows) in by_source {
            let dir = PathBuf::from(&source);
            let read =
                tokio::task::spawn_blocking(move || apitorrent_deluge::completed_times(&dir))
                    .await
                    .expect("Deluge resume data task panicked");
            let times = match read {
                Ok(t) => t,
                Err(e) => {
                    unread = true;
                    tracing::warn!(%source, error = %e, "could not read completion dates from Deluge; trying again on the next start");
                    continue;
                }
            };
            let dates: Vec<(Key, i64)> = rows
                .into_iter()
                .filter_map(|r| {
                    let secs = *times.get(r.source_id())?;
                    Some((r.key, secs.saturating_mul(1000)))
                })
                .collect();
            let filled = self.db(move |db| db.fill_completed(&dates)).await?;
            tracing::info!(%source, filled, "completion dates filled in from Deluge");
        }
        if !unread {
            self.db(|db| db.set_meta(COMPLETED_FILLED_KEY, "1")).await?;
        }
        Ok(())
    }

    async fn restore(&self) -> Result<(), CoreError> {
        self.fill_completed().await?;
        let mut rows = self.db(|db| db.torrents()).await?;
        let mut file_options: HashMap<Key, crate::files::FileOptions> = self
            .db(|db| db.file_options())
            .await?
            .into_iter()
            .filter_map(|(k, json)| match serde_json::from_str(&json) {
                Ok(o) => Some((k, o)),
                Err(e) => {
                    tracing::warn!(torrent = %k, error = %e, "stored file options don't parse");
                    None
                }
            })
            .collect();
        self.settle_moves(&mut rows, &mut file_options).await?;
        let imported = self.db(|db| db.imported()).await?;
        let waiting: HashSet<Key> = imported
            .iter()
            .filter(|r| r.taken_over_at.is_none())
            .map(|r| r.key.clone())
            .collect();
        self.leave_completed(&rows, &mut file_options, &waiting)
            .await?;
        let count = rows.len();
        // A torrent in several spaces has one swarm, whose files are its primary's: the
        // entry that saved resume data last time (only primaries do), else the oldest.
        rows.sort_by_key(|r| (r.have.is_none(), r.added_at, r.space));
        let forced = self.db(|db| db.forced()).await?;
        // Taken over from another client, and maybe resumed there since: these wait stopped
        // until that client has been asked (`recheck_restored`).
        let mut recheck: HashMap<Key, db::ImportedRow> = imported
            .iter()
            .filter(|r| r.taken_over_at.is_some() && r.released_at.is_none())
            .map(|r| (r.key.clone(), r.clone()))
            .collect();
        let imported: HashMap<Key, db::ImportedRow> =
            imported.into_iter().map(|r| (r.key.clone(), r)).collect();
        let mut held = Vec::new();
        for mut row in rows {
            let key = Key::new(row.space, row.id.clone());
            if !row.paused
                && let Some(r) = recheck.remove(&key)
            {
                row.paused = true;
                held.push(r);
            }
            if row.torrent.is_empty() {
                let imported_at = imported.get(&key).map(|r| r.imported_at);
                let files = file_options.remove(&key).unwrap_or_default();
                self.restore_pending(row, imported_at, files, forced.contains(&key));
                continue;
            }
            let torrent = match Torrent::from_bytes(&row.torrent) {
                Ok(t) => Arc::new(t),
                Err(e) => {
                    tracing::error!(torrent = %key, error = %e, "stored torrent no longer parses");
                    continue;
                }
            };
            let options = file_options.remove(&key).unwrap_or_default();
            let spawn = self.spawn_of(row, torrent, options);
            if let Err(e) = self.spawn_entry_of(spawn, true).await {
                tracing::error!(torrent = %key, error = %e, "could not restore the torrent");
            }
        }
        let superseded = self.db(|db| db.superseded()).await?;
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            for (s, by, update) in superseded {
                if let Some(e) = torrents.get_mut(&s) {
                    e.superseded = if update {
                        adapters::Link::Update(by)
                    } else {
                        adapters::Link::Pack(by)
                    };
                }
            }
            for (key, r) in &imported {
                if let Some(e) = torrents.get_mut(key) {
                    e.set_imported(r);
                }
            }
            for key in &forced {
                if let Some(e) = torrents.get_mut(key) {
                    e.forced = true;
                }
            }
        }
        tracing::info!(count, "torrents restored");
        self.refresh();
        if !held.is_empty() {
            let core = self.clone();
            tokio::spawn(async move { core.recheck_restored(held).await });
        }
        Ok(())
    }

    /// What starts a stored torrent as it was.
    fn spawn_of(
        &self,
        row: TorrentRow,
        torrent: Arc<Torrent>,
        options: crate::files::FileOptions,
    ) -> Spawn {
        let pieces = u32::try_from(torrent.info.piece_count()).expect("fits");
        let have = row
            .have
            .as_deref()
            .and_then(|b| Bitfield::from_bytes(b, pieces));
        let files = torrent.info.files.len();
        let prios = row
            .file_priorities
            .filter(|p| p.len() == files)
            .unwrap_or_else(|| vec![4; files]);
        let placements = row
            .placements
            .as_deref()
            .filter(|p| p.len() == files)
            .map(|p| p.iter().map(|&b| placement_from_byte(b)).collect());
        let save_path = PathBuf::from(&row.save_path);
        let held_path = row.held_path.as_ref().map_or_else(
            || held_path_for(&self.inner.config.data_dir, &save_path, &row.id),
            PathBuf::from,
        );
        let trackers = row
            .trackers
            .as_deref()
            .and_then(|t| serde_json::from_str::<Vec<Vec<String>>>(t).ok())
            .unwrap_or_else(|| torrent.trackers.clone());
        Spawn {
            key: Key::new(row.space, row.id),
            peers: Vec::new(),
            trackers,
            network: row.network,
            torrent,
            save_path,
            held_path,
            have,
            check_missing: false,
            placements,
            paused: row.paused,
            file_priorities: prios,
            unwanted: policy_from_byte(row.unwanted_policy),
            label: row.label,
            tags: row.tags,
            added_at: row.added_at,
            completed: row.completed,
            totals: (row.downloaded_total, row.uploaded_total),
            queue_position: row.queue_position,
            limits: TorrentLimits {
                download_rate: row.download_rate,
                upload_rate: row.upload_rate,
                max_connections: row.max_connections,
                upload_slots: row.upload_slots,
            },
            queued: !row.paused && self.queue_limited(),
            naming: row.naming,
            linked: row
                .linked
                .as_deref()
                .map(unpack_indices)
                .unwrap_or_default(),
            file_paths: row
                .file_paths
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok()),
            files: options,
            tracker_session: None,
        }
    }

    /// Bring back a magnet link that was still waiting for metadata.
    fn restore_pending(
        &self,
        row: TorrentRow,
        imported_at: Option<i64>,
        files: crate::files::FileOptions,
        forced: bool,
    ) {
        let key = Key::new(row.space, row.id.clone());
        let Some(uri) = row.magnet else {
            tracing::error!(torrent = %key, "stored torrent has neither metadata nor a magnet link");
            return;
        };
        let magnet = match Magnet::parse(&uri) {
            Ok(m) => m,
            Err(e) => {
                tracing::error!(torrent = %key, error = %e, "stored magnet link no longer parses");
                return;
            }
        };
        let save_path = PathBuf::from(&row.save_path);
        let held_path = row.held_path.as_ref().map_or_else(
            || held_path_for(&self.inner.config.data_dir, &save_path, &row.id),
            PathBuf::from,
        );
        self.inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .insert(
                key.clone(),
                Pending {
                    magnet,
                    uri,
                    save_path,
                    held_path,
                    label: row.label,
                    tags: row.tags,
                    added_at: row.added_at,
                    imported_at,
                    network: row.network,
                    paused: row.paused,
                    forced,
                    unwanted: policy_from_byte(row.unwanted_policy),
                    queue_position: row.queue_position,
                    naming: row.naming,
                    limits: TorrentLimits {
                        download_rate: row.download_rate,
                        upload_rate: row.upload_rate,
                        max_connections: row.max_connections,
                        upload_slots: row.upload_slots,
                    },
                    files,
                    fetch: None,
                    announce: None,
                },
            );
        if !row.paused {
            self.start_fetch(&key);
        }
    }

    /// Start (or restart) the metadata fetch for a pending magnet link. When it finishes,
    /// the torrent starts for real.
    fn start_fetch(&self, key: &Key) {
        let link = {
            let pending = self.inner.pending.read().expect("pending lock poisoned");
            pending.get(key).map(|p| (p.magnet.info_hashes, p.network))
        };
        let Some((hashes, network)) = link else {
            return;
        };
        self.enter(hashes, network);
        let mut pending = self.inner.pending.write().expect("pending lock poisoned");
        // Whoever moved it to another network since starts it there.
        let as_it_was = |p: &&mut Pending| p.network == network && !p.paused;
        let Some(p) = pending.get_mut(key).filter(as_it_was) else {
            return;
        };
        // Only now: another space can take the torrent to the ordinary network at any moment,
        // and then looks for the fetches there are.
        let via = self.via(hashes, network);
        if let Some(old) = p.announce.take() {
            old.moved(via);
        }
        let space = engine_space(key.space);
        let session = &self.inner.session;
        let mut fetch = session.fetch_metadata(&p.magnet, Some(&space), via);
        let (cancel_tx, cancel_rx) = oneshot::channel();
        p.fetch = Some((fetch.watch(), cancel_tx));
        p.announce = Some(fetch.announce_handle());
        let core = self.clone();
        let key = key.clone();
        tokio::spawn(async move {
            tokio::select! {
                fetched = fetch.wait() => {
                    if let Some(fetched) = fetched
                        && let Err(e) = Box::pin(core.metadata_arrived(&key, fetched, network)).await
                    {
                        tracing::error!(torrent = %key, error = %e, "could not start the torrent from its metadata");
                    }
                }
                _ = cancel_rx => {}
            }
        });
    }

    /// A magnet link's metadata is here, fetched over `network`: store it as a `.torrent` and
    /// start the torrent.
    async fn metadata_arrived(
        &self,
        key: &Key,
        fetched: apitorrent_engine::metadata::Fetched,
        network: TorrentNetwork,
    ) -> Result<(), CoreError> {
        // The pending entry stays visible (to the list, details, pause and remove) until
        // the torrent replaces it below; removing it first left a gap in which the torrent
        // was nowhere, and the API answered 404.
        let Some(magnet) = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .get(key)
            .map(|p| {
                // An imported one keeps the choices made in the other client.
                let (skip, top) = match p.imported_at {
                    Some(_) => (Some(false), Some(TopFolder::AsIs)),
                    None => (p.files.skip_files, p.files.top_folder),
                };
                (p.magnet.clone(), p.save_path.clone(), p.naming, skip, top)
            })
        else {
            return Ok(()); // removed meanwhile
        };
        let (magnet, save_path, naming, skip, top) = magnet;
        let bytes = apitorrent_engine::metadata::torrent_file(
            &fetched.info,
            &magnet.trackers,
            &magnet.web_seeds,
        );
        let torrent = Arc::new(
            Torrent::from_bytes(&bytes).map_err(|e| CoreError::InvalidTorrent(Text::from(e)))?,
        );
        let mut prios = select_only_priorities(&torrent, magnet.select_only.as_deref());
        let skipped = self.skip_files(&torrent, skip, false, &mut prios);
        let hashes = torrent.info.info_hashes();
        let (k, name, stored) = (key.clone(), torrent.info.name.clone(), prios.clone());
        let (v1, v2) = (
            hashes.get_v1().map(|h| h.to_hex()),
            hashes.get_v2().map(|h| h.to_hex()),
        );
        let placed = self
            .place_top_folder(key, &torrent, &save_path, naming, top)
            .await;
        let placed_json = placed.json();
        self.db(move |db| {
            // The layout first: with the metadata there, a restart would go by it.
            db.set_file_paths(&k, placed_json.as_deref())?;
            db.set_metadata(&k, &bytes, &name, v1.as_deref(), v2.as_deref(), &stored)
        })
        .await?;
        tracing::info!(torrent = %key, name = %torrent.info.name, "metadata fetched");
        let linked = if self.swarm_exists(&key.id) {
            Vec::new()
        } else {
            let own;
            let layout = if let Some(layout) = &placed.layout {
                layout
            } else {
                own = Self::named_layout(&torrent, naming);
                &own
            };
            self.link_from_library(key, &torrent, &save_path, layout, &prios, None)
                .await
        };

        // The latest pending state (the user may have paused or relabelled it meanwhile),
        // then the torrent takes its place.
        let Some(mut snapshot) = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .get(key)
            .map(|p| PendingSnapshot {
                imported: p.imported_at.is_some(),
                network: p.network,
                held_path: p.held_path.clone(),
                paused: p.paused,
                forced: p.forced,
                unwanted: p.unwanted,
                label: p.label.clone(),
                tags: p.tags.clone(),
                added_at: p.added_at,
                queue_position: p.queue_position,
                limits: p.limits,
                files: p.files.clone(),
            })
        else {
            return Ok(()); // removed meanwhile
        };
        let asked_paused = snapshot.paused;
        if skip::nothing_left(&torrent, &prios, &skipped) && !snapshot.paused {
            // Stopped, so it doesn't pass for a finished one.
            snapshot.paused = true;
            let k = key.clone();
            self.db(move |db| db.set_paused(&k, true)).await?;
        }
        let settled = !skipped.is_empty()
            || placed.clash.is_some()
            || snapshot.files.skip_files.take().is_some()
            || snapshot.files.top_folder.take().is_some();
        snapshot.files.skipped = skipped;
        snapshot.files.top_folder_clash.clone_from(&placed.clash);
        if snapshot.files.expand_sequential_all(&torrent, &prios) || settled {
            let json = serde_json::to_string(&snapshot.files).expect("file options serialize");
            let k = key.clone();
            let _ = self
                .db(move |db| db.set_file_options(&k, Some(&json)))
                .await;
        }
        let file_paths = if snapshot.imported {
            None
        } else {
            self.begin_unfinished(
                key,
                &torrent,
                &save_path,
                naming,
                placed.layout,
                &mut snapshot.files,
            )
            .await?
        };
        let trackers = if snapshot.imported {
            None
        } else {
            self.trackers_for_new(&torrent, snapshot.network)
        };
        if let Some(t) = &trackers {
            let (k, json) = (
                key.clone(),
                serde_json::to_string(t).expect("tiers serialize"),
            );
            self.db(move |db| db.set_trackers(&k, Some(&json))).await?;
        }
        // Moved to another network meanwhile: it has no business with who it met on the first.
        let (peers, tracker_session) = if snapshot.network == network {
            (fetched.peers, Some(fetched.trackers))
        } else {
            (Vec::new(), None)
        };
        self.spawn_entry(Spawn {
            key: key.clone(),
            peers,
            tracker_session,
            network: snapshot.network,
            trackers: trackers.unwrap_or_else(|| torrent.trackers.clone()),
            torrent,
            save_path,
            held_path: snapshot.held_path,
            have: None,
            check_missing: false,
            placements: None,
            paused: snapshot.paused,
            file_priorities: prios,
            unwanted: snapshot.unwanted,
            label: snapshot.label.clone(),
            tags: snapshot.tags.clone(),
            added_at: snapshot.added_at,
            completed: Completed::NotYet,
            totals: (0, 0),
            queue_position: snapshot.queue_position,
            limits: snapshot.limits,
            queued: !snapshot.paused && self.queue_limited(),
            naming,
            linked,
            file_paths,
            files: snapshot.files,
        })
        .await?;
        drop(placed.held);
        self.mark_forced(key, snapshot.forced);
        let last = self
            .inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .remove(key);
        match last {
            // Removed in the moment between the snapshot and now: undo the torrent too.
            None => {
                tracing::info!(torrent = %key, "removed while its metadata arrived");
                self.remove(key, false).await?;
                return Ok(());
            }
            // Changed in that moment: carry the change over.
            Some(p) => {
                if p.network != snapshot.network {
                    self.move_to_network(key, p.network).await?;
                }
                if p.paused != asked_paused {
                    self.set_paused(key, p.paused).await?;
                }
                if p.forced != snapshot.forced {
                    self.force_start(key, p.forced).await?;
                }
                if p.label != snapshot.label {
                    self.set_label(key, p.label).await?;
                }
                if p.tags != snapshot.tags {
                    self.edit_tags(key, &TagEdit::replace(p.tags)).await?;
                }
                // Read again: it may have been taken over while it waited.
                if p.imported_at.is_some() {
                    let k = key.clone();
                    if let Some(r) = self.db(move |db| db.imported_one(&k)).await? {
                        self.show_imported(&r);
                    }
                }
            }
        }
        self.apply_queue().await;
        self.refresh();
        Ok(())
    }

    /// Set up a new torrent's unfinished files as the settings say (see `unfinished`), and
    /// store that before any of them is created. Files already at their final place (there
    /// before, or from the content library) stay there, and a torrent another space has
    /// takes its files from there. `placed` is the layout it was given, when that isn't its own
    /// (see `top_folder`). Returns the one it has then, when that isn't its own.
    async fn begin_unfinished(
        &self,
        key: &Key,
        torrent: &Arc<Torrent>,
        save_path: &std::path::Path,
        naming: u8,
        placed: Option<rename::Layout>,
        options: &mut crate::files::FileOptions,
    ) -> Result<Option<Vec<Vec<String>>>, CoreError> {
        let setting = self.settings().unfinished;
        if setting == apitorrent_types::files::UnfinishedFiles::default()
            || self.swarm_exists(&key.id)
        {
            return Ok(placed);
        }
        let layout = placed
            .clone()
            .unwrap_or_else(|| Self::named_layout(torrent, naming));
        let places = Self::places(save_path, &layout);
        let stay: HashSet<usize> = tokio::task::spawn_blocking(move || {
            (0..places.len())
                .filter(|&i| apitorrent_engine::moves::taken(&places[i]))
                .collect()
        })
        .await
        .expect("looking for the files panicked");
        let names =
            unfinished::begin(&setting, torrent, &key.id, &layout, &stay, options).or(placed);
        let (k, save) = (key.clone(), save_path.to_string_lossy().into_owned());
        let names_json = names
            .as_ref()
            .map(|p| serde_json::to_string(p).expect("paths serialize"));
        let options_json = options.to_json();
        self.db(move |db| {
            db.end_file_move(
                &k,
                &save,
                None,
                names_json.as_deref(),
                options_json.as_deref(),
            )
        })
        .await?;
        Ok(names)
    }

    /// A magnet link became this torrent: it carries on as forced as it was.
    fn mark_forced(&self, key: &Key, forced: bool) {
        let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
        if let Some(e) = torrents.get_mut(key) {
            e.forced = forced;
        }
    }

    /// The trackers a new torrent announces to when the settings add some to its own:
    /// `None` for just its own. A private torrent never gets any: its trackers alone may
    /// know who has it. One on I2P gets only those on I2P, since it can't use the others.
    fn trackers_for_new(
        &self,
        torrent: &Torrent,
        network: TorrentNetwork,
    ) -> Option<Vec<Vec<String>>> {
        if torrent.info.private {
            return None;
        }
        let settings = self.inner.settings.read().expect("settings lock poisoned");
        let mut more = settings.new_torrent_trackers.clone();
        if network == TorrentNetwork::I2p {
            for tier in &mut more {
                tier.retain(|t| apitorrent_i2p::is_i2p_url(t));
            }
            more.retain(|tier| !tier.is_empty());
        }
        add_trackers(&torrent.trackers, &more)
    }

    /// Whether some space already has this torrent running in the engine.
    fn swarm_exists(&self, id: &str) -> bool {
        self.inner
            .swarms
            .lock()
            .expect("swarms lock poisoned")
            .contains_key(id)
    }

    /// Whether this space already has the torrent (running or waiting for metadata).
    fn taken(&self, key: &Key) -> bool {
        self.inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .contains_key(key)
            || self
                .inner
                .pending
                .read()
                .expect("pending lock poisoned")
                .contains_key(key)
    }

    /// Validate the optional per-torrent add settings before anything is written.
    fn validate_add_options(
        &self,
        space: SpaceId,
        req: &AddTorrentRequest,
        file_count: Option<usize>,
    ) -> Result<(), CoreError> {
        if let Some(l) = req.seed_limits
            && (!l.ratio.is_finite() || l.ratio < 0.0)
        {
            return Err(CoreError::InvalidRequest(text!(
                "the ratio must be a number, 0 or more"
            )));
        }
        if let Some(m) = &req.move_completed {
            crate::files::validate_move(m).map_err(CoreError::InvalidRequest)?;
            for to in std::iter::once(&m.to).chain(m.rules.iter().map(|r| &r.to)) {
                if !to.trim().is_empty() {
                    self.check_save_path(space, Path::new(to.trim()))?;
                }
            }
        }
        if let Some(u) = &req.unpack {
            self.check_unpack(space, u)?;
        }
        if let (Some(count), Some(apitorrent_types::files::FileOrder::Manual { files })) =
            (file_count, &req.file_order)
            && let Some(bad) = files.iter().find(|&&f| f as usize >= count)
        {
            return Err(CoreError::InvalidRequest(text!("no file {bad}", bad)));
        }
        Ok(())
    }

    /// Persist a new torrent's initial seed limits if provided.
    async fn init_seed_limits(
        &self,
        key: &Key,
        seed_limits: Option<apitorrent_types::SeedLimits>,
    ) -> Result<(), CoreError> {
        let Some(limits) = seed_limits else {
            return Ok(());
        };
        let state = {
            let mut map = self.inner.seeding.lock().expect("seeding lock poisoned");
            let s = map.entry(key.clone()).or_default();
            s.limits = Some(limits);
            s.reached = false;
            *s
        };
        let k = key.clone();
        self.db(move |db| db.save_seed_states(&[(k, state)]))
            .await?;
        self.seed_limits_changed();
        Ok(())
    }

    /// Inspect a `.torrent` file or magnet link without adding it: returns parsed metadata,
    /// which visible spaces already hold it, and the best matching writable space by
    /// `SpaceMatchRules`.
    pub async fn inspect(
        &self,
        source: &AddSource,
        visible_spaces: &[SpaceId],
        writable_spaces: &[SpaceId],
    ) -> Result<TorrentPreview, CoreError> {
        if !matches!(source, AddSource::Url { .. } | AddSource::Search { .. }) {
            return self
                .inspect_source(source, visible_spaces, writable_spaces)
                .await;
        }
        if writable_spaces.is_empty() {
            return Err(CoreError::InvalidRequest(text!(
                "only those who can add torrents can have the server download one"
            )));
        }
        let led_to = match source {
            AddSource::Search { search, result } => {
                self.search_result(search, result, writable_spaces).await?
            }
            AddSource::Url { url } => {
                // Which space it is for isn't chosen yet, unless there is only one.
                let space = match writable_spaces {
                    [only] => Some(*only),
                    _ => None,
                };
                self.fetch_source(url, space).await?
            }
            AddSource::TorrentFile { .. } | AddSource::Magnet { .. } => unreachable!("done above"),
        };
        let mut preview = self
            .inspect_source(&led_to, visible_spaces, writable_spaces)
            .await?;
        preview.source = Some(led_to);
        Ok(preview)
    }

    /// [`Self::inspect`], for what a URL led to or any other source.
    async fn inspect_source(
        &self,
        source: &AddSource,
        visible_spaces: &[SpaceId],
        writable_spaces: &[SpaceId],
    ) -> Result<TorrentPreview, CoreError> {
        let writable: Vec<Space> = self
            .spaces()
            .into_iter()
            .filter(|s| writable_spaces.contains(&s.id))
            .collect();
        let present_in = |id: &str| -> Vec<SpaceId> {
            visible_spaces
                .iter()
                .copied()
                .filter(|&space| self.taken(&Key::new(space, id.to_owned())))
                .collect()
        };
        let skip = skip::Skip::new(&self.settings().skip_files);
        let preview_from_torrent =
            |torrent: &Torrent, extra_trackers: &[String]| -> TorrentPreview {
                let id = torrent.info.info_hashes().id_string();
                let mut files = Vec::new();
                let mut match_files = Vec::new();
                let mut total_size = 0u64;
                for (i, f) in torrent.info.files.iter().enumerate() {
                    if f.is_pad() {
                        continue;
                    }
                    let path = f.display_path();
                    total_size = total_size.saturating_add(f.length);
                    match_files.push((path.clone(), f.length));
                    files.push(PreviewFile {
                        index: u32::try_from(i).expect("fits"),
                        skipped_by: skip.as_ref().and_then(|s| s.by(&path)).map(str::to_owned),
                        path,
                        length: f.length,
                    });
                }
                let trackers = tracker_hosts(
                    torrent
                        .trackers
                        .iter()
                        .flatten()
                        .chain(extra_trackers.iter())
                        .map(String::as_str),
                );
                let suggested_space = crate::spaces::suggest_space(
                    &writable,
                    &torrent.info.name,
                    &trackers,
                    &match_files,
                );
                TorrentPreview {
                    network: self.network_for_new(None, tracker_urls(torrent)),
                    already_in_spaces: present_in(&id),
                    id,
                    name: torrent.info.name.clone(),
                    total_size: Some(total_size),
                    file_count: u32::try_from(torrent.info.files.len()).expect("fits"),
                    files,
                    trackers,
                    private: torrent.info.private,
                    ssl: torrent.info.ssl_cert.is_some(),
                    comment: torrent.comment.clone(),
                    has_metadata: true,
                    suggested_space,
                    source: None,
                }
            };

        match source {
            AddSource::TorrentFile { data } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data.trim())
                    .map_err(|e| CoreError::InvalidRequest(text!("bad base64"; e)))?;
                let torrent = Torrent::from_bytes(&bytes)
                    .map_err(|e| CoreError::InvalidTorrent(Text::from(e)))?;
                Ok(preview_from_torrent(&torrent, &[]))
            }
            AddSource::Magnet { uri } => {
                let magnet =
                    Magnet::parse(uri).map_err(|e| CoreError::InvalidRequest(Text::from(e)))?;
                let id = magnet.info_hashes.id_string();
                let known = {
                    let id = id.clone();
                    self.db(move |db| db.torrent_file(&id)).await?
                };
                if let Some(bytes) = known
                    && let Ok(torrent) = Torrent::from_bytes(&bytes)
                {
                    let preview = preview_from_torrent(&torrent, &magnet.trackers);
                    return Ok(TorrentPreview {
                        network: self.network_of_link(&magnet).unwrap_or(preview.network),
                        ..preview
                    });
                }
                let name = magnet.display_name.clone().unwrap_or_else(|| id.clone());
                let trackers = tracker_hosts(magnet.trackers.iter().map(String::as_str));
                let suggested_space =
                    crate::spaces::suggest_space(&writable, &name, &trackers, &[]);
                Ok(TorrentPreview {
                    network: self.network_for_new(None, i2p::places(&magnet)),
                    already_in_spaces: present_in(&id),
                    id,
                    name,
                    total_size: None,
                    file_count: 0,
                    files: Vec::new(),
                    trackers,
                    private: false,
                    ssl: false,
                    comment: None,
                    has_metadata: false,
                    suggested_space,
                    source: None,
                })
            }
            AddSource::Url { .. } | AddSource::Search { .. } => {
                Err(CoreError::Fetch(text!("it leads to another URL")))
            }
        }
    }

    /// Add a magnet link: store it, and fetch its metadata in the background. When another
    /// space already has the torrent, its metadata is used at once instead.
    async fn add_magnet(
        &self,
        space: SpaceId,
        uri: &str,
        req: AddTorrentRequest,
    ) -> Result<TorrentId, CoreError> {
        let magnet = Magnet::parse(uri).map_err(|e| CoreError::InvalidRequest(Text::from(e)))?;
        let id = magnet.info_hashes.id_string();
        let key = Key::new(space, id.clone());
        if self.taken(&key) {
            return Err(CoreError::Duplicate);
        }
        let known = {
            let id = id.clone();
            self.db(move |db| db.torrent_file(&id)).await?
        };
        if let Some(bytes) = known {
            // The swarm is already here: join it, announcing to the magnet's trackers.
            let bytes = if magnet.trackers.is_empty() {
                bytes
            } else {
                let tiers: Vec<Vec<String>> =
                    magnet.trackers.iter().map(|t| vec![t.clone()]).collect();
                import::with_trackers(&bytes, &tiers).unwrap_or(bytes)
            };
            let prios = Torrent::from_bytes(&bytes)
                .ok()
                .map(|t| select_only_priorities(&t, magnet.select_only.as_deref()));
            return self
                .add_bytes(
                    space,
                    bytes,
                    AddTorrentRequest {
                        // The link's own selection doesn't stand in for the server's.
                        skip_files: req
                            .skip_files
                            .or(req.file_priorities.is_none().then_some(true)),
                        file_priorities: req.file_priorities.clone().or(prios),
                        network: req.network.or_else(|| self.network_of_link(&magnet)),
                        ..req
                    },
                    None,
                )
                .await;
        }
        self.validate_add_options(space, &req, None)?;
        if req.certificate.is_some() {
            return Err(certificates::with_magnet());
        }
        let tags = tags::checked(&req.tags)?;
        let save_path =
            self.resolve_save_path(space, req.save_path.as_deref(), req.label.as_deref())?;
        let held_path = {
            let (data, save, id) = (
                self.inner.config.data_dir.clone(),
                save_path.clone(),
                id.clone(),
            );
            tokio::task::spawn_blocking(move || held_path_for(&data, &save, &id))
                .await
                .expect("held path probe panicked")
        };
        let name = magnet.display_name.clone().unwrap_or_else(|| id.clone());
        let naming = self.choose_naming(&save_path).await;
        let network = self.network_for_new(req.network, i2p::places(&magnet));
        let limits = req.limits.unwrap_or_default();
        let file_options = crate::files::FileOptions {
            order: req.file_order,
            sequential: Vec::new(),
            move_completed: req.move_completed,
            unpack: req.unpack,
            moved: Vec::new(),
            first_last: req.first_last,
            super_seed: req.super_seed,
            sequential_all: req.sequential,
            skip_files: req.skip_files,
            top_folder: req.top_folder,
            reserve: self.reserves(&key),
            ..crate::files::FileOptions::default()
        };
        let row = TorrentRow {
            space,
            id: id.clone(),
            info_hash_v1: magnet.info_hashes.get_v1().map(|h| h.to_hex()),
            info_hash_v2: magnet.info_hashes.get_v2().map(|h| h.to_hex()),
            name,
            torrent: Vec::new(),
            save_path: save_path.to_string_lossy().into_owned(),
            label: req.label.clone(),
            tags: tags.clone(),
            added_at: now_ms(),
            completed: Completed::NotYet,
            paused: req.paused,
            have: None,
            file_priorities: None,
            downloaded_total: 0,
            uploaded_total: 0,
            placements: None,
            held_path: Some(held_path.to_string_lossy().into_owned()),
            unwanted_policy: policy_to_byte(req.unwanted_policy),
            queue_position: self.next_queue_position(space),
            download_rate: limits.download_rate,
            upload_rate: limits.upload_rate,
            max_connections: limits.max_connections,
            upload_slots: limits.upload_slots,
            magnet: Some(uri.to_owned()),
            naming,
            linked: None,
            file_paths: None,
            trackers: None,
            network,
        };
        let (added_at, queue_position) = (row.added_at, row.queue_position);
        self.db(move |db| db.insert_torrent(&row)).await?;
        if file_options != crate::files::FileOptions::default() {
            let json = serde_json::to_string(&file_options).expect("file options serialize");
            let k = key.clone();
            self.db(move |db| db.set_file_options(&k, Some(&json)))
                .await?;
        }
        self.init_seed_limits(&key, req.seed_limits).await?;
        self.inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .insert(
                key.clone(),
                Pending {
                    magnet,
                    uri: uri.to_owned(),
                    save_path,
                    held_path,
                    label: req.label,
                    tags,
                    added_at,
                    imported_at: None,
                    network,
                    paused: req.paused,
                    forced: false,
                    unwanted: req.unwanted_policy,
                    queue_position,
                    naming,
                    limits,
                    files: file_options,
                    fetch: None,
                    announce: None,
                },
            );
        if req.queue_top {
            self.queue_move(&key, QueueMove::Top).await?;
        }
        if !req.paused {
            self.start_fetch(&key);
        }
        tracing::info!(torrent = %key, "magnet link added");
        self.refresh();
        Ok(id)
    }

    /// Let a torrent's piece hashes leave memory while nothing needs them: the database has
    /// them too, in its `.torrent`. If it doesn't, they stay. `stored`: it was just read from
    /// there, so there is no need to ask.
    async fn shelve(&self, key: &Key, torrent: &Torrent, stored: bool) {
        if !stored {
            let k = key.clone();
            match self.db(move |db| db.contains(&k)).await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::error!(torrent = %key, "a torrent started before it was saved");
                    return;
                }
                Err(e) => {
                    tracing::error!(torrent = %key, error = %e, "could not look the torrent up; its piece hashes stay in memory");
                    return;
                }
            }
        }
        let source = Arc::new(StoredTorrent {
            db: self.inner.db.clone(),
            id: key.id.clone(),
        });
        torrent
            .info
            .shelve(source, &library::samples(&torrent.info));
    }

    /// Start tracking an entry. The first entry of a torrent starts its swarm in the engine,
    /// at its own save path; a later one (another space) joins that swarm, and gets its
    /// files in its own save path as they complete (see `place_secondaries`).
    async fn spawn_entry(&self, s: Spawn) -> Result<TorrentId, CoreError> {
        Box::pin(self.spawn_entry_of(s, false)).await
    }

    /// [`Self::spawn_entry`]. `stored`: the entry was just read from the database.
    async fn spawn_entry_of(&self, s: Spawn, stored: bool) -> Result<TorrentId, CoreError> {
        let Spawn {
            key,
            peers,
            torrent,
            trackers,
            network,
            save_path,
            held_path,
            have,
            check_missing,
            placements,
            paused,
            file_priorities,
            unwanted,
            label,
            tags,
            added_at,
            completed,
            totals: (downloaded_base, uploaded_base),
            queue_position,
            limits,
            queued,
            naming,
            linked,
            file_paths: custom_paths,
            files: file_options,
            tracker_session,
        } = s;
        let file_paths = match (&custom_paths, naming_from_byte(naming)) {
            (Some(p), _) => Some(p.clone()),
            (None, Naming::Portable) => None,
            (None, other) => match torrent.info.paths(other) {
                Ok(p) => Some(p),
                Err(e) => {
                    tracing::warn!(torrent = %key, error = %e, "native paths failed; using portable names");
                    None
                }
            },
        };
        // One that reserves its space looks for the room itself.
        let low_space =
            !file_options.reserve && self.waits_for_room(file_options.downloads_to(&save_path));
        let group = settings::group_for(&self.settings(), label.as_deref()).map(str::to_owned);
        let certificate = self.certificate_of(&key, &torrent.info).await?;
        let entry = EntryParams {
            key: key.engine(),
            trackers: Some(trackers.clone()),
            limits: engine_limits(limits),
            group: group.clone(),
            space: Some(engine_space(key.space)),
            via: self.enter(torrent.info_hashes(), network),
            paused: paused || queued,
            certificate: certificate.as_deref().cloned(),
            tracker_session,
        };
        let (handle, joined) = {
            let mut swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            if let Some(swarm) = swarms.get(&key.id) {
                (swarm.handle.clone(), true)
            } else {
                let handle = self
                    .inner
                    .session
                    .add_torrent(AddTorrent {
                        held_path: Some(held_path),
                        parts_path: Some(self.parts_path(&key.id)),
                        have,
                        check_missing,
                        placements,
                        peers,
                        unwanted: engine_policy(unwanted),
                        paused: entry.paused,
                        certificate: entry.certificate.clone(),
                        tracker_session: entry.tracker_session.clone(),
                        file_priorities: Some(file_priorities.clone()),
                        file_pieces: file_options.wanted_pieces(),
                        limits: entry.limits,
                        group: group.clone(),
                        entry: entry.key,
                        trackers: entry.trackers.clone(),
                        space: entry.space.clone(),
                        via: entry.via,
                        file_paths,
                        linked,
                        file_locations: file_options.locations(torrent.info.files.len()),
                        hold_downloads: low_space,
                        reserve_space: file_options.reserve,
                        ..AddTorrent::new(torrent.clone(), save_path.clone())
                    })
                    .map_err(|_| CoreError::Duplicate)?;
                swarms.insert(
                    key.id.clone(),
                    Swarm {
                        handle: handle.clone(),
                        primary: key.space,
                    },
                );
                (handle, false)
            }
        };
        if joined {
            handle.add_entry(entry).await;
            tracing::info!(torrent = %key, "joined the swarm another space runs");
        }
        self.shelve(&key, &torrent, stored).await;
        let files = torrent.info.files.len();
        let (hashes, started) = (torrent.info_hashes(), handle.clone());
        self.inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .insert(
                key.clone(),
                Entry {
                    metadata_bytes: torrent.memory_size() as u64,
                    torrent,
                    stats_seen: Mutex::new(handle.watch()),
                    saved_seen: Mutex::new(handle.watch()),
                    handle,
                    save_path,
                    trackers,
                    network,
                    placed: vec![false; files],
                    place_retry: None,
                    label,
                    tags,
                    added_at,
                    completed,
                    paused,
                    file_priorities,
                    unwanted,
                    downloaded_base,
                    uploaded_base,
                    queue_position,
                    limits,
                    queued,
                    forced: false,
                    slow_since: None,
                    low_space,
                    held_for_space: low_space,
                    group,
                    naming,
                    superseded: adapters::Link::None,
                    imported_at: None,
                    waiting_in: None,
                    leftover_in: None,
                    file_paths: custom_paths,
                    files: file_options,
                    move_errors: HashMap::new(),
                    moving: false,
                    move_error: None,
                    certificate,
                },
            );
        if self.via(hashes, network) == Via::I2pApart {
            // Since it was started, perhaps.
            started.set_apart(key.engine()).await;
        }
        if joined {
            self.sync_priorities(&key.id).await;
        }
        self.send_file_handling(&key.id, !joined).await;
        // It may download to a disk not looked at yet.
        self.inner.floor.wake.notify_one();
        Ok(key.id)
    }

    /// The part store of a torrent's swarm.
    fn parts_path(&self, id: &str) -> PathBuf {
        self.inner
            .config
            .data_dir
            .join("parts")
            .join(format!("{id}.parts"))
    }

    /// The keys a torrent would have in each space, to look its entries up by. Walking all
    /// torrents for them would make starting with many take the square of their number.
    fn keys_in_all_spaces(&self, id: &str) -> Vec<Key> {
        let spaces = self.inner.spaces.read().expect("spaces lock poisoned");
        spaces.keys().map(|&s| Key::new(s, id)).collect()
    }

    /// Give a swarm the file priorities of all its entries: a file any of them wants is
    /// downloaded, at the highest priority any of them gives it.
    async fn sync_priorities(&self, id: &str) {
        let keys = self.keys_in_all_spaces(id);
        let (handle, (merged, pieces)) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let all = || keys.iter().filter_map(|k| torrents.get(k));
            (all().next().map(|e| e.handle.clone()), wanted_by(all()))
        };
        if let Some(handle) = handle {
            handle.set_files_wanted(merged, pieces).await;
        }
    }

    /// Add a torrent and start it (unless the request asks for it paused).
    pub async fn add(
        &self,
        space: SpaceId,
        mut req: AddTorrentRequest,
    ) -> Result<TorrentId, CoreError> {
        self.space(space)?;
        if let AddSource::Url { url } = &req.source {
            req.source = self.fetch_source(url, Some(space)).await?;
        } else if let AddSource::Search { search, result } = &req.source {
            req.source = self.search_result(search, result, &[space]).await?;
        }
        let bytes = match &req.source {
            AddSource::TorrentFile { data } => base64::engine::general_purpose::STANDARD
                .decode(data.trim())
                .map_err(|e| CoreError::InvalidRequest(text!("bad base64"; e)))?,
            AddSource::Magnet { uri } => {
                let uri = uri.clone();
                return self.add_magnet(space, &uri, req).await;
            }
            AddSource::Url { .. } | AddSource::Search { .. } => {
                return Err(CoreError::Fetch(text!("it leads to another URL")));
            }
        };
        self.add_bytes(space, bytes, req, None).await
    }

    /// Add a `.torrent` file's bytes to a space. `req.source` isn't looked at.
    async fn add_bytes(
        &self,
        space: SpaceId,
        bytes: Vec<u8>,
        req: AddTorrentRequest,
        cross_seed: Option<cross_seed::Adding>,
    ) -> Result<TorrentId, CoreError> {
        let torrent = Arc::new(
            Torrent::from_bytes(&bytes).map_err(|e| CoreError::InvalidTorrent(Text::from(e)))?,
        );
        let id = torrent.info.info_hashes().id_string();
        let key = Key::new(space, id.clone());
        if self.taken(&key) {
            return Err(CoreError::Duplicate);
        }
        let files = torrent.info.files.len();
        self.validate_add_options(space, &req, Some(files))?;
        certificates::for_new(&torrent.info, req.certificate.as_ref())?;
        let tags = tags::checked(&req.tags)?;
        let chosen = req.file_priorities.is_some();
        let mut prios = match req.file_priorities {
            Some(p) if p.len() == files => p,
            Some(p) => {
                return Err(CoreError::InvalidRequest(text!(
                    "{count} file priorities for {files} files",
                    count = p.len(),
                    files
                )));
            }
            None => vec![4; files],
        };
        let skipped = self.skip_files(&torrent, req.skip_files, chosen, &mut prios);
        // One with nothing to download is stopped, so it doesn't pass for a finished one.
        let paused = req.paused || skip::nothing_left(&torrent, &prios, &skipped);
        let save_path =
            self.resolve_save_path(space, req.save_path.as_deref(), req.label.as_deref())?;
        let hashes = torrent.info.info_hashes();
        let held_path = {
            let (data, save, id) = (
                self.inner.config.data_dir.clone(),
                save_path.clone(),
                id.clone(),
            );
            tokio::task::spawn_blocking(move || held_path_for(&data, &save, &id))
                .await
                .expect("held path probe panicked")
        };
        let limits = req.limits.unwrap_or_default();
        let naming = self.choose_naming(&save_path).await;
        let placed = self
            .place_top_folder(&key, &torrent, &save_path, naming, req.top_folder)
            .await;
        let mut file_options = crate::files::FileOptions {
            order: req.file_order,
            sequential: Vec::new(),
            move_completed: req.move_completed,
            unpack: req.unpack,
            moved: Vec::new(),
            first_last: req.first_last,
            super_seed: req.super_seed,
            sequential_all: req.sequential,
            skipped,
            top_folder_clash: placed.clash.clone(),
            // One that is here whole needs no room.
            reserve: self.reserves(&key) && cross_seed.as_ref().is_none_or(|a| !a.cross_seed.start),
            cross_seed: cross_seed.as_ref().map(|a| a.cross_seed.clone()),
            ..crate::files::FileOptions::default()
        };
        file_options.expand_sequential_all(&torrent, &prios);
        let network = self.network_for_new(req.network, tracker_urls(&torrent));
        let trackers = self.trackers_for_new(&torrent, network);
        let row = TorrentRow {
            space,
            id: id.clone(),
            info_hash_v1: hashes.get_v1().map(|h| h.to_hex()),
            info_hash_v2: hashes.get_v2().map(|h| h.to_hex()),
            name: torrent.info.name.clone(),
            torrent: bytes,
            save_path: save_path.to_string_lossy().into_owned(),
            label: req.label.clone(),
            tags: tags.clone(),
            added_at: now_ms(),
            completed: Completed::NotYet,
            paused,
            have: None,
            file_priorities: Some(prios.clone()),
            downloaded_total: 0,
            uploaded_total: 0,
            placements: None,
            held_path: Some(held_path.to_string_lossy().into_owned()),
            unwanted_policy: policy_to_byte(req.unwanted_policy),
            queue_position: self.next_queue_position(space),
            download_rate: limits.download_rate,
            upload_rate: limits.upload_rate,
            max_connections: limits.max_connections,
            upload_slots: limits.upload_slots,
            magnet: None,
            naming,
            linked: None,
            file_paths: placed.json(),
            trackers: trackers
                .as_ref()
                .map(|t| serde_json::to_string(t).expect("tiers serialize")),
            network,
        };
        let queue_position = row.queue_position;
        let added_at = row.added_at;
        let (k, certificate) = (key.clone(), req.certificate);
        self.db(move |db| {
            db.insert_torrent(&row)?;
            certificate.map_or(Ok(()), |c| db.set_certificate(&k, Some(&c)))
        })
        .await?;
        if file_options != crate::files::FileOptions::default() {
            let json = serde_json::to_string(&file_options).expect("file options serialize");
            let k = key.clone();
            self.db(move |db| db.set_file_options(&k, Some(&json)))
                .await?;
        }
        self.init_seed_limits(&key, req.seed_limits).await?;
        // A torrent another space has joins its swarm, and takes its files from there.
        let linked = if self.swarm_exists(&id) {
            Vec::new()
        } else {
            let own;
            let layout = if let Some(layout) = &placed.layout {
                layout
            } else {
                own = Self::named_layout(&torrent, naming);
                &own
            };
            let reuse = cross_seed.as_ref().map(|a| a.reuse);
            self.link_from_library(&key, &torrent, &save_path, layout, &prios, reuse)
                .await
        };
        let file_paths = self
            .begin_unfinished(
                &key,
                &torrent,
                &save_path,
                naming,
                placed.layout,
                &mut file_options,
            )
            .await?;
        let spawned = self
            .spawn_entry(Spawn {
                key: key.clone(),
                peers: Vec::new(),
                trackers: trackers.unwrap_or_else(|| torrent.trackers.clone()),
                network,
                torrent,
                save_path,
                held_path,
                have: None,
                check_missing: false,
                placements: None,
                paused,
                file_priorities: prios,
                unwanted: req.unwanted_policy,
                label: req.label,
                tags,
                added_at,
                completed: Completed::NotYet,
                totals: (0, 0),
                queue_position,
                limits,
                queued: !paused && self.queue_limited(),
                naming,
                linked,
                file_paths,
                files: file_options,
                tracker_session: None,
            })
            .await;
        drop(placed.held);
        if let Err(e) = spawned {
            let k = key.clone();
            self.db(move |db| db.remove_torrent(&k)).await?;
            return Err(e);
        }
        if req.queue_top {
            self.queue_move(&key, QueueMove::Top).await?;
        }
        // Before the check ends, so bookend pieces are held back from peers from the start.
        let reused = self.inner.reuse.pending_files(&key.id);
        if !reused.is_empty()
            && let Ok(handle) = self.handle(&key)
        {
            handle.set_reused(reused).await;
        }
        tracing::info!(torrent = %key, "torrent added");
        // Only the new torrent changed. A full queue pass and refresh walk every torrent,
        // which made adding the n-th torrent cost O(n); both run every second anyway.
        if self.queue_limited() && !req.queue_top {
            self.apply_queue().await;
        }
        self.refresh_one(&key);
        Ok(id)
    }

    /// The torrent's engine handle, for changing it. Refused while its files move: the
    /// engine torrent is stopped then, and starts again where they went.
    fn handle(&self, key: &Key) -> Result<TorrentHandle, CoreError> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let e = torrents.get(key).ok_or(CoreError::NotFound)?;
        if e.moving {
            return Err(CoreError::InvalidRequest(text!(
                "its files are being moved; try again when that is done"
            )));
        }
        Ok(e.handle.clone())
    }

    /// Whether an entry's files are its swarm's own (the engine torrent's storage).
    fn is_primary(&self, key: &Key) -> bool {
        self.inner
            .swarms
            .lock()
            .expect("swarms lock poisoned")
            .get(&key.id)
            .is_some_and(|s| s.primary == key.space)
    }

    /// Before an imported torrent runs here, make sure the client it came from has stopped
    /// it (see `clients`): the first time to take it over, and on every start after that
    /// in case it was resumed there since. Torrents that weren't imported, or whose client
    /// has let go of them, pass straight through.
    async fn ensure_taken_over(&self, key: &Key) -> Result<(), CoreError> {
        let k = key.clone();
        let Some(row) = self.db(move |db| db.imported_one(&k)).await? else {
            return Ok(());
        };
        if row.released_at.is_some() {
            return Ok(());
        }
        let ids = [row.source_id().to_owned()];
        if row.taken_over_at.is_none() {
            let origin = row.origin.clone();
            let there = self
                .stop_there(&origin, std::slice::from_ref(&row), None)
                .await
                .map_err(CoreError::OtherOwner)?;
            if there.held.contains(row.source_id()) {
                return Err(CoreError::OtherOwner(clients::still_fetching(
                    origin.client,
                )));
            }
            let ran = there.ran.contains(row.source_id());
            return self
                .finish_take_over(key, there.saved.as_ref(), ran, now_ms(), false)
                .await
                .map(drop);
        }
        let there = clients::recheck(&row.origin, &ids)
            .await
            .map_err(CoreError::OtherOwner)?;
        if !there.released.is_empty() {
            self.mark_released(key).await?;
        }
        if !there.stopped.is_empty() {
            self.check_missing(key).await?;
        }
        Ok(())
    }

    /// Stop these torrents in the client they came from, all of them `origin`'s, and say
    /// which to start here in their place: those it was running. One the user stopped or
    /// started there since the import goes by that.
    ///
    /// # Errors
    ///
    /// A message for the user: the client runs, and couldn't be made to stop them.
    async fn stop_there(
        &self,
        origin: &ImportOrigin,
        rows: &[db::ImportedRow],
        login: Option<&apitorrent_types::ClientLogin>,
    ) -> Result<StoppedThere, Text> {
        let ids: Vec<String> = rows.iter().map(|r| r.source_id().to_owned()).collect();
        let seen = clients::look(&clients::Host::here(), origin, &ids, login).await?;
        let held =
            clients::until_closed(&clients::Host::here(), origin, &client_import::runs(&seen))
                .await;
        let rows: Vec<&db::ImportedRow> = rows
            .iter()
            .filter(|r| !held.contains(r.source_id()))
            .collect();
        let ids: Vec<String> = rows.iter().map(|r| r.source_id().to_owned()).collect();
        // Recorded before they are asked to stop: should that fail halfway, the next try
        // finds them stopped, and it wasn't the user who did it.
        let running: Vec<Key> = rows
            .iter()
            .filter(|r| seen.get(r.source_id()) == Some(&true))
            .map(|r| r.key.clone())
            .collect();
        if !running.is_empty() {
            self.db(move |db| db.set_there(&running, db::There::AskedToStop))
                .await
                .map_err(|e| Text::of(&e))?;
        }
        clients::pause(&clients::Host::here(), origin, &ids, login).await?;
        // Not before they have stopped: it saves what it downloaded then.
        let saved = catch_up::Saved::read(origin.clone(), ids).await;
        let start = rows
            .iter()
            .filter(|r| {
                let id = r.source_id();
                let saved = saved.as_ref().and_then(|s| s.get(id)).map(|t| !t.paused);
                started_by_user(r.there, seen.get(id).copied(), saved)
            })
            .map(|r| r.key.clone())
            .collect();
        let ran = rows
            .iter()
            .filter(|r| seen.get(r.source_id()) == Some(&true) || r.there == db::There::AskedToStop)
            .map(|r| r.source_id().to_owned())
            .collect();
        Ok(StoppedThere {
            start,
            ran,
            held,
            saved,
        })
    }

    /// Stop asking the client an imported torrent came from about it: it let go for good.
    async fn mark_released(&self, key: &Key) -> Result<(), CoreError> {
        let (k, at) = (key.clone(), now_ms());
        self.db(move |db| db.set_released(&k, Some(at))).await?;
        tracing::info!(torrent = %key, "the client it was imported from no longer has it");
        Ok(())
    }

    /// After a restart, the torrents taken over from other clients that [`Self::restore`]
    /// held stopped: ask each client once (per config directory), then start the ones it
    /// isn't running, pausing those it is first. A client that is starting up too gets a
    /// while to answer. One that never does leaves its torrents stopped and shown as its
    /// own again, to take over by hand.
    async fn recheck_restored(&self, held: Vec<db::ImportedRow>) {
        let mut groups: std::collections::BTreeMap<ImportOrigin, Vec<db::ImportedRow>> =
            std::collections::BTreeMap::new();
        for r in held {
            groups.entry(r.origin.clone()).or_default().push(r);
        }
        // Magnet links that can hold up the others go by themselves, after them.
        let mut turns = Vec::new();
        for (origin, rows) in groups {
            let ids: Vec<String> = rows.iter().map(|r| r.source_id().to_owned()).collect();
            let held = clients::until_closed(&clients::Host::here(), &origin, &ids).await;
            let (alone, rows): (Vec<_>, Vec<_>) =
                rows.into_iter().partition(|r| held.contains(r.source_id()));
            turns.push((origin.clone(), rows));
            turns.push((origin, alone));
        }
        turns.retain(|(_, rows)| !rows.is_empty());
        for (origin, rows) in turns {
            let client = origin.client;
            let ids: Vec<String> = rows.iter().map(|r| r.source_id().to_owned()).collect();
            let mut tries = 0;
            let outcome = loop {
                match clients::recheck(&origin, &ids).await {
                    Err(e) if tries < RESTORE_RECHECK_TRIES => {
                        tries += 1;
                        tracing::info!(%client, dir = %origin.config_dir, error = %e, "it didn't answer yet; asking again shortly");
                        tokio::time::sleep(RESTORE_RECHECK_WAIT).await;
                    }
                    other => break other,
                }
            };
            match outcome {
                Ok(there) => {
                    for r in rows {
                        if there.stopped.iter().any(|id| id == r.source_id())
                            && let Err(e) = self.check_missing(&r.key).await
                        {
                            tracing::warn!(torrent = %r.key, error = %e, "could not look for what the other client downloaded of it");
                        }
                        if there.released.iter().any(|id| id == r.source_id())
                            && let Err(e) = self.mark_released(&r.key).await
                        {
                            tracing::warn!(torrent = %r.key, error = %e, "could not record that the other client let go");
                        }
                        // Paused or removed while the client was asked: leave it so.
                        let k = r.key.clone();
                        if !matches!(self.db(move |db| db.paused(&k)).await, Ok(Some(false))) {
                            continue;
                        }
                        if let Err(e) = self.apply_paused(&r.key, false).await {
                            tracing::warn!(torrent = %r.key, error = %e, "could not start the torrent after checking the other client");
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        %client,
                        dir = %origin.config_dir,
                        torrents = rows.len(),
                        error = %e,
                        "couldn't make sure it isn't running torrents taken over from it; \
                         leaving them stopped, to take over again"
                    );
                    for r in rows {
                        let k = r.key.clone();
                        let reverted = self
                            .db(move |db| {
                                db.set_not_taken_over(&k)?;
                                db.set_paused(&k, true)
                            })
                            .await;
                        match reverted {
                            Ok(()) => self.set_waiting_in(&r.key, Some(origin.clone())),
                            Err(e) => {
                                tracing::warn!(torrent = %r.key, error = %e, "could not record it as the other client's again");
                            }
                        }
                    }
                }
            }
        }
    }

    /// The other clients' installations on this machine (see `clients::discover`), with how
    /// many of each one's torrents are already imported here and elsewhere.
    pub async fn find_clients(
        &self,
        space: SpaceId,
    ) -> Result<Vec<apitorrent_types::ClientInstall>, CoreError> {
        let found = clients::discover(&clients::Host::here())
            .await
            .map_err(CoreError::InvalidRequest)?;
        let rows = self.db(|db| db.imported()).await?;
        // Imports record the directory as it was typed: compare canonical forms.
        let canonical = |p: &str| apitorrent_import::system::canonical(Path::new(p));
        let mut sources: std::collections::HashMap<String, PathBuf> =
            std::collections::HashMap::new();
        for r in &rows {
            sources
                .entry(r.origin.config_dir.clone())
                .or_insert_with(|| canonical(&r.origin.config_dir));
        }
        Ok(found
            .into_iter()
            .map(|f| {
                let (mut here, mut elsewhere) = (0u32, 0u32);
                for r in rows.iter().filter(|r| {
                    r.origin.machine.is_none()
                        && r.origin.client == f.client
                        && sources[&r.origin.config_dir] == f.config_dir
                }) {
                    if r.key.space == space {
                        here += 1;
                    } else {
                        elsewhere += 1;
                    }
                }
                client_import::install_view(f, here, elsewhere)
            })
            .collect())
    }

    /// The space's imported torrents that the client they came from may still run, by
    /// that client's config directory.
    pub async fn imports_not_taken_over(
        &self,
        space: SpaceId,
    ) -> Result<Vec<apitorrent_types::ImportSource>, CoreError> {
        let rows = self.db(|db| db.imported()).await?;
        let mut by_origin: std::collections::BTreeMap<ImportOrigin, u32> =
            std::collections::BTreeMap::new();
        for r in rows
            .iter()
            .filter(|r| r.key.space == space && r.taken_over_at.is_none())
        {
            *by_origin.entry(r.origin.clone()).or_default() += 1;
        }
        let mut out = Vec::new();
        for (origin, torrents) in by_origin {
            out.push(apitorrent_types::ImportSource {
                reach: clients::probe(&clients::Host::here(), &origin).await,
                client: origin.client,
                config_dir: origin.config_dir,
                torrents,
            });
        }
        Ok(out)
    }

    /// Take over the space's imported torrents still waiting (all of them, or those the
    /// request names): pause them in the client they came from, one call per config directory,
    /// then start here those it was running. The others stay stopped.
    pub async fn take_over(
        &self,
        space: SpaceId,
        req: &apitorrent_types::TakeOverRequest,
    ) -> Result<apitorrent_types::TakeOverReport, CoreError> {
        self.take_over_with(space, req, &Progress::none()).await
    }

    async fn take_over_with(
        &self,
        space: SpaceId,
        req: &apitorrent_types::TakeOverRequest,
        progress: &Progress,
    ) -> Result<apitorrent_types::TakeOverReport, CoreError> {
        let rows = self.db(|db| db.imported()).await?;
        let mut groups: std::collections::BTreeMap<ImportOrigin, Vec<db::ImportedRow>> =
            std::collections::BTreeMap::new();
        for r in rows.into_iter().filter(|r| {
            r.key.space == space
                && r.taken_over_at.is_none()
                && (req.ids.is_empty() || req.ids.contains(&r.key.id))
        }) {
            groups.entry(r.origin.clone()).or_default().push(r);
        }
        let name = |key: &Key| {
            self.inner
                .torrents
                .read()
                .expect("torrents lock poisoned")
                .get(key)
                .map_or_else(|| key.id.clone(), |e| e.name().to_owned())
        };
        let mut report = apitorrent_types::TakeOverReport::default();
        // An import has counted them once, adding them.
        progress.restart();
        let total = u32::try_from(groups.values().map(Vec::len).sum::<usize>()).unwrap_or(u32::MAX);
        for (origin, rows) in groups {
            progress.phase(
                text!("Pausing them in {client}", client = origin.client),
                total,
            );
            let login = req
                .logins
                .iter()
                .find(|l| l.client == origin.client && l.config_dir == origin.config_dir)
                .map(|l| &l.login);
            let there = match self.stop_there(&origin, &rows, login).await {
                Ok(s) => s,
                Err(e) => {
                    report
                        .skipped
                        .extend(rows.iter().map(|r| apitorrent_types::ImportSkip {
                            name: name(&r.key),
                            reason: e.clone(),
                        }));
                    progress.steps(u32::try_from(rows.len()).unwrap_or(u32::MAX), None);
                    continue;
                }
            };
            progress.phase(text!("Starting them here"), total);
            let at = now_ms();
            for r in rows {
                progress.working_on(&name(&r.key));
                if there.held.contains(r.source_id()) {
                    report.skipped.push(apitorrent_types::ImportSkip {
                        name: name(&r.key),
                        reason: clients::still_fetching(origin.client),
                    });
                    progress.step(None);
                    continue;
                }
                let start = there.start.contains(&r.key);
                let ran = there.ran.contains(r.source_id());
                let left = self
                    .finish_take_over(&r.key, there.saved.as_ref(), ran, at, start)
                    .await
                    .unwrap_or_else(|e| Some(e.text()));
                if let Some(reason) = left {
                    report.skipped.push(apitorrent_types::ImportSkip {
                        name: name(&r.key),
                        reason,
                    });
                    progress.step(None);
                    continue;
                }
                if !start {
                    report.left_stopped += 1;
                    progress.step(None);
                    continue;
                }
                match self.apply_paused(&r.key, false).await {
                    Ok(()) => report.taken_over += 1,
                    Err(e) => report.skipped.push(apitorrent_types::ImportSkip {
                        name: name(&r.key),
                        reason: Text::of(&e),
                    }),
                }
                progress.step(None);
            }
        }
        Ok(report)
    }

    pub async fn pause(&self, key: &Key) -> Result<(), CoreError> {
        self.set_paused(key, true).await
    }

    pub async fn resume(&self, key: &Key) -> Result<(), CoreError> {
        // Somebody wants it to seed: it gets its whole idle time again.
        if let Some(s) = self
            .inner
            .seeding
            .lock()
            .expect("seeding lock poisoned")
            .get_mut(key)
        {
            s.idle_ms = 0;
        }
        self.set_paused(key, false).await
    }

    /// Move a torrent's files to `save_path` (absolute, inside the space's storage roots).
    /// Everything that can be checked up front is: the path, files of another space's
    /// copy in the way, files already at the destination. The move itself then runs in the
    /// background, one torrent at a time; the torrent shows as moving until it is done. A
    /// move that fails leaves the files where they were, and its error shows on the
    /// torrent. A magnet link still fetching its metadata just changes where it will go.
    pub async fn move_storage(&self, key: &Key, save_path: &str) -> Result<(), CoreError> {
        let new = self.resolve_save_path(key.space, Some(save_path), None)?;
        let held_for =
            |save: &std::path::Path| held_path_for(&self.inner.config.data_dir, save, &key.id);
        let pending_move = {
            let mut pending = self.inner.pending.write().expect("pending lock poisoned");
            pending.get_mut(key).map(|p| {
                p.save_path.clone_from(&new);
                p.held_path = held_for(&new);
                p.held_path.to_string_lossy().into_owned()
            })
        };
        if let Some(held) = pending_move {
            let (k, save) = (key.clone(), new.to_string_lossy().into_owned());
            self.db(move |db| db.set_location(&k, &save, Some(&held)))
                .await?;
            self.refresh();
            return Ok(());
        }
        let (from, to, theirs) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            if e.moving {
                return Err(CoreError::InvalidRequest(text!(
                    "its files are already being moved"
                )));
            }
            if e.save_path == new {
                return Ok(());
            }
            let theirs: std::collections::HashSet<PathBuf> = torrents
                .iter()
                .filter(|(k, _)| k.id == key.id && *k != key)
                .flat_map(|(_, x)| Self::entry_paths(x))
                .collect();
            // Files already moved when they completed stay where they are.
            let (from, to): (Vec<PathBuf>, Vec<PathBuf>) = Self::entry_paths(e)
                .into_iter()
                .zip(Self::entry_places(e, &new))
                .filter(|(a, b)| a != b)
                .unzip();
            (from, to, theirs)
        };
        if from.iter().chain(&to).any(|p| theirs.contains(p)) {
            return Err(CoreError::InvalidRequest(text!(
                "the same torrent in another space uses files there; move that one instead, or \
                 choose another folder"
            )));
        }
        let probe = to.clone();
        let taken = tokio::task::spawn_blocking(move || {
            probe
                .into_iter()
                .find(|p| std::fs::symlink_metadata(p).is_ok())
        })
        .await
        .expect("path check panicked");
        if let Some(p) = taken {
            return Err(CoreError::InvalidRequest(text!(
                "{path} already exists",
                path = p.display()
            )));
        }
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            if e.moving {
                return Err(CoreError::InvalidRequest(text!(
                    "its files are already being moved"
                )));
            }
            e.moving = true;
            e.move_error = None;
        }
        self.refresh();
        let core = self.clone();
        let key = key.clone();
        tokio::spawn(async move {
            let result = {
                let _turn = core.inner.move_lock.lock().await;
                core.run_move(&key, &new).await
            };
            if let Some(e) = core
                .inner
                .torrents
                .write()
                .expect("torrents lock poisoned")
                .get_mut(&key)
            {
                e.moving = false;
                e.move_error = result.as_ref().err().cloned();
            }
            match result {
                Ok(()) => tracing::info!(torrent = %key, to = %new.display(), "files moved"),
                Err(e) => tracing::warn!(torrent = %key, error = %e, "files not moved"),
            }
            // Completed files due to move were left alone while it moved.
            core.files_settings_changed(Some(key.clone()));
            core.refresh();
        });
        Ok(())
    }

    /// Move the files (see [`Self::move_storage`]). A swarm's primary stops its engine
    /// torrent first and starts it again on the moved files, carrying over what it has,
    /// so nothing is checked again; the same torrent in other spaces rejoins it. Another
    /// space's copy just moves its own files.
    async fn run_move(&self, key: &Key, new: &std::path::Path) -> Result<(), Text> {
        self.ensure_taken_over(key)
            .await
            .map_err(|e| Text::of(&e))?;
        let lock = self.files_lock(&key.id);
        let _files = lock.lock().await;
        let primary = self.is_primary(key);
        let others = self.other_entries(key);
        let (finished, old, handle, from, to, places) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or_else(|| text!("it was removed"))?;
            (
                e.finished(),
                e.save_path.clone(),
                e.handle.clone(),
                Self::entry_paths(e),
                Self::entry_places(e, new),
                (0..e.torrent.info.files.len())
                    .map(|i| e.files.place(i))
                    .collect::<Vec<_>>(),
            )
        };
        let old_held = self.held_area(key, &old).await.map_err(|e| Text::of(&e))?;
        let data_dir = self.inner.config.data_dir.clone();
        let (id, new2) = (key.id.clone(), new.to_path_buf());
        let new_held = tokio::task::spawn_blocking(move || held_path_for(&data_dir, &new2, &id))
            .await
            .expect("held path probe panicked");
        // Files already moved when they completed stay where they are, and so do those that
        // aren't complete yet, in the folder for them.
        let files: Vec<journal::FileMove> = from
            .iter()
            .cloned()
            .zip(to)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, (from, to))| journal::FileMove {
                file: u32::try_from(i).expect("fits"),
                from,
                to,
                place: places[i],
                name: None,
                mark: None,
                held: None,
            })
            .collect();
        let held_move =
            (primary && old_held != new_held).then(|| (old_held.clone(), new_held.clone()));
        if let Some((_, to)) = &held_move
            && apitorrent_engine::moves::taken(to)
        {
            return Err(text!("{path} already exists", path = to.display()));
        }
        let mut pairs: Vec<(PathBuf, PathBuf)> = files
            .iter()
            .map(|f| (f.from.clone(), f.to.clone()))
            .collect();
        if let Some(why) = self.no_room_for(pairs.clone(), new).await {
            return Err(why);
        }
        let resume = if primary {
            pairs.extend(held_move.clone());
            Self::stop_swarm(&handle, new_held.clone()).await
        } else {
            None
        };
        let _open = self.inner.recording.read().await;
        let record = journal::Record {
            files: files.clone(),
            save_path: Some(new.to_path_buf()),
            held: held_move.clone(),
        };
        if let Err(e) = self.begin_move(key, record).await {
            if self.stopping() {
                return Err(Text::of(&e));
            }
            let resume = resume.map(|r| SwarmResume {
                held_path: old_held,
                ..r
            });
            self.restart_after_move(key, primary, &others, resume);
            return Err(text!("could not write down what is about to move"; e));
        }
        let stopping = self.inner.stopping.clone();
        let moved = tokio::task::spawn_blocking(move || {
            relocate::move_all(&pairs, &|| {
                stopping.load(std::sync::atomic::Ordering::Relaxed)
            })
        })
        .await
        .expect("move task panicked");
        if let Err(f) = &moved
            && f.stopped
        {
            // The server is stopping. The next start carries on from the journal.
            return Err(f.error.clone());
        }
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            if let Some(e) = torrents.get_mut(key) {
                match &moved {
                    Ok(()) => {
                        // Someone chose where these go: no default moves them again.
                        if finished {
                            let files = e.wanted_whole();
                            e.files.leave(files);
                        }
                        e.save_path = new.to_path_buf();
                        for f in &files {
                            f.apply(&mut e.files, &mut e.file_paths, None);
                        }
                    }
                    // What couldn't go back is used where it is.
                    Err(failed) => {
                        for f in failed.stuck.iter().filter_map(|&i| files.get(i)) {
                            e.files.set_stray(f.file as usize, Some(&f.to));
                        }
                    }
                }
            }
        }
        // The held area is the last to move, so a failed move never moved it.
        let held = if moved.is_ok() && primary {
            new_held
        } else {
            old_held
        };
        let saved = self
            .end_move(key, Some(held.to_string_lossy().into_owned()))
            .await;
        if let Err(e) = saved {
            // The journal still has it, and the next start settles it.
            tracing::error!(torrent = %key, error = %e, "could not record where its files are now");
        }
        if moved.is_ok() {
            let _ =
                tokio::task::spawn_blocking(move || relocate::prune_empty_dirs(&from, &old)).await;
        }
        let resume = resume.map(|r| SwarmResume {
            held_path: held,
            ..r
        });
        self.restart_after_move(key, primary, &others, resume);
        moved.map_err(|f| f.error)
    }

    /// The same torrent's entries in other spaces, oldest first.
    fn other_entries(&self, key: &Key) -> Vec<(Key, i64)> {
        let mut others: Vec<(Key, i64)> = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(k, _)| k.id == key.id && *k != key)
            .map(|(k, x)| (k.clone(), x.added_at))
            .collect();
        others.sort_by_key(|(k, at)| (*at, k.space));
        others
    }

    /// Where an entry saved in `save_path` keeps its held files.
    async fn held_area(
        &self,
        key: &Key,
        save_path: &std::path::Path,
    ) -> Result<PathBuf, CoreError> {
        let k = key.clone();
        if let Some(recorded) = self.db(move |db| db.held_path(&k)).await? {
            return Ok(recorded.into());
        }
        let data_dir = self.inner.config.data_dir.clone();
        let (save, id) = (save_path.to_path_buf(), key.id.clone());
        Ok(
            tokio::task::spawn_blocking(move || held_path_for(&data_dir, &save, &id))
                .await
                .expect("held path probe panicked"),
        )
    }

    /// Stop a swarm's engine torrent so its files can move, and return what it picks up from
    /// when it starts again. `None` while it was being checked: it is checked again then.
    async fn stop_swarm(handle: &TorrentHandle, held_path: PathBuf) -> Option<SwarmResume> {
        let have = handle.have().await;
        let h = handle.clone();
        let placements = tokio::task::spawn_blocking(move || h.placements())
            .await
            .expect("placements task panicked");
        let linked = handle.linked();
        handle.shutdown().await;
        have.map(|have| SwarmResume {
            held_path,
            have: Some(have),
            check_missing: false,
            placements,
            linked,
        })
    }

    /// Start a primary's swarm again after its files moved (or failed to), unless the server
    /// is stopping.
    fn restart_after_move(
        &self,
        key: &Key,
        primary: bool,
        others: &[(Key, i64)],
        resume: Option<SwarmResume>,
    ) {
        if !primary || self.stopping() {
            return;
        }
        let entries: Vec<Key> = std::iter::once(key.clone())
            .chain(others.iter().map(|(k, _)| k.clone()))
            .collect();
        if let Err(e) = self.move_swarm(&key.id, &entries, resume) {
            tracing::error!(torrent = %key, error = %e, "could not start the torrent again after moving it");
        }
    }

    /// Verify the torrent's pieces on disk again. Its swarm is checked as a whole, so the
    /// same torrent in other spaces shows as checking too. A magnet link still fetching
    /// its metadata has nothing to check yet.
    pub async fn recheck(&self, key: &Key) -> Result<(), CoreError> {
        if self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .contains_key(key)
        {
            return Err(CoreError::InvalidRequest(text!(
                "it can be checked once its metadata has arrived"
            )));
        }
        self.handle(key)?.recheck().await;
        Ok(())
    }

    /// Announce to the torrent's trackers now. A tracker that asked for more time since the
    /// last announce gets it: its next one goes as soon as it allows.
    pub async fn announce_now(
        &self,
        key: &Key,
    ) -> Result<apitorrent_types::announce::TorrentAnnounce, CoreError> {
        let fetch = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .get(key)
            .map(|p| p.announce.clone());
        let done = match fetch {
            Some(Some(fetch)) => fetch.announce_now().await,
            Some(None) => Err(apitorrent_engine::AnnounceRefused::NotRunning),
            None => self.handle(key)?.announce_now(key.engine()).await,
        }
        .map_err(|e| CoreError::InvalidRequest(Text::from(e)))?;
        Ok(apitorrent_types::announce::TorrentAnnounce {
            id: key.id.clone(),
            announcing: u32::try_from(done.announcing.len()).unwrap_or(u32::MAX),
            waiting: done
                .waiting
                .iter()
                .map(|(url, at)| apitorrent_types::announce::AnnounceWait {
                    tracker: tracker_hosts(std::iter::once(url.as_str()))
                        .pop()
                        .unwrap_or_default(),
                    at: unix_ms(*at),
                })
                .collect(),
        })
    }

    /// [`Self::announce_now`] for several of a space's torrents.
    pub async fn announce_many(
        &self,
        space: SpaceId,
        ids: &[String],
    ) -> apitorrent_types::announce::AnnounceReport {
        let mut report = apitorrent_types::announce::AnnounceReport::default();
        for id in ids {
            match self.announce_now(&Key::new(space, id.as_str())).await {
                Ok(t) => report.torrents.push(t),
                Err(e) => report.failed.push(BulkFailure {
                    id: id.clone(),
                    code: e.code().to_owned(),
                    message: Text::of(&e),
                }),
            }
        }
        report
    }

    async fn set_paused(&self, key: &Key, paused: bool) -> Result<(), CoreError> {
        if !paused {
            Box::pin(self.ensure_taken_over(key)).await?;
        }
        self.apply_paused(key, paused).await
    }

    /// [`Self::set_paused`], once any other client that had the torrent has stopped it.
    async fn apply_paused(&self, key: &Key, paused: bool) -> Result<(), CoreError> {
        let is_pending = {
            let mut pending = self.inner.pending.write().expect("pending lock poisoned");
            match pending.get_mut(key) {
                Some(p) => {
                    p.paused = paused;
                    if paused {
                        p.forced = false;
                        // Dropping the sender cancels the fetch.
                        p.fetch = None;
                    }
                    true
                }
                None => false,
            }
        };
        if is_pending {
            let k = key.clone();
            self.db(move |db| db.set_paused(&k, paused)).await?;
            if !paused {
                self.start_fetch(key);
            }
            self.refresh();
            return Ok(());
        }
        let handle = self.handle(key)?;
        let k = key.clone();
        self.db(move |db| db.set_paused(&k, paused)).await?;
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.paused = paused;
            e.forced &= !paused;
            e.queued = false;
        }
        if paused {
            handle.pause_entry(key.engine()).await;
        } else {
            handle.resume_entry(key.engine()).await;
        }
        self.apply_queue().await;
        self.refresh();
        Ok(())
    }

    /// Run a torrent whatever the queue says, starting it if it is paused; or, with `on`
    /// false, put it back in the queue's hands. It still takes one of the queue's slots, so
    /// the others make room for it, and it still stops at its seed limits. Pausing it ends
    /// this.
    pub async fn force_start(&self, key: &Key, on: bool) -> Result<(), CoreError> {
        let waiting = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .contains_key(key);
        if !waiting {
            self.handle(key)?;
        }
        if on {
            self.ensure_taken_over(key).await?;
        }
        let k = key.clone();
        self.db(move |db| db.set_forced(&k, on)).await?;
        // Both are looked at: a magnet link may have become a torrent meanwhile.
        let mut stopped = false;
        if let Some(p) = self
            .inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .get_mut(key)
        {
            p.forced = on;
            stopped |= p.paused;
        }
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.forced = on;
            stopped |= e.paused || e.handle.stats().error.is_some();
        }
        if on && stopped {
            return self.apply_paused(key, false).await;
        }
        self.apply_queue().await;
        self.refresh();
        Ok(())
    }

    /// Change the priority of some files; the others keep theirs. Pad entries can't be
    /// changed (they are never downloaded).
    pub async fn set_file_priorities(
        &self,
        key: &Key,
        updates: &[FilePriority],
    ) -> Result<(), CoreError> {
        let prios = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let entry = torrents.get(key).ok_or(CoreError::NotFound)?;
            let files = &entry.torrent.info.files;
            let mut prios = entry.file_priorities.clone();
            for u in updates {
                let i = u.index as usize;
                if files
                    .get(i)
                    .is_none_or(apitorrent_metainfo::FileEntry::is_pad)
                {
                    return Err(CoreError::InvalidRequest(text!(
                        "no file {index}",
                        index = u.index
                    )));
                }
                if u.priority > 7 {
                    return Err(CoreError::InvalidRequest(text!(
                        "priority {priority} is above the maximum of 7",
                        priority = u.priority
                    )));
                }
                prios[i] = u.priority;
            }
            prios
        };
        let k = key.clone();
        let stored = prios.clone();
        self.db(move |db| db.set_file_priorities(&k, &stored))
            .await?;
        let mut changed = false;
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            let before = e.files.skipped.len();
            e.files.skipped.retain(|(f, _)| prios[*f as usize] == 0);
            changed = e.files.skipped.len() != before;
            // Skipping an archive ends the choice among its files.
            let before = e.files.picks.len();
            let on = |file: u32| prios.get(file as usize).is_some_and(|&p| p > 0);
            e.files
                .picks
                .retain(|p| p.parts.iter().any(|(f, _)| on(*f)));
            changed |= e.files.picks.len() != before;
            e.file_priorities.clone_from(&prios);
        }
        if changed {
            self.save_file_options(key).await?;
        }
        self.wanted_changed(&key.id).await;
        Ok(())
    }

    /// Other files, or parts of them, are wanted now.
    pub(crate) async fn wanted_changed(&self, id: &str) {
        self.sync_priorities(id).await;
        // Deselected files leave the file order, selected ones join it.
        self.sync_file_handling(id).await;
        // With fewer files wanted, the torrent may be complete now.
        let core = self.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            if let Some(primary) = core.primary_of_id(&id) {
                core.sweep_moves(Some(&primary), false).await;
            }
        });
    }

    /// Choose what happens to files of this torrent that are deselected from now on. Only
    /// the swarm's primary has deselected files of its own; another space's setting takes
    /// effect if its entry becomes the primary.
    pub async fn set_unwanted_policy(
        &self,
        key: &Key,
        policy: UnwantedPolicy,
    ) -> Result<(), CoreError> {
        let handle = self.handle(key)?;
        let k = key.clone();
        self.db(move |db| db.set_unwanted_policy(&k, policy_to_byte(policy)))
            .await?;
        if let Some(e) = self
            .inner
            .torrents
            .write()
            .expect("torrents lock poisoned")
            .get_mut(key)
        {
            e.unwanted = policy;
        }
        if self.is_primary(key) {
            handle.set_unwanted_policy(engine_policy(policy)).await;
        }
        Ok(())
    }

    /// Delete held copies of deselected files (all of them when `files` is `None`).
    pub async fn release_held(&self, key: &Key, files: Option<Vec<u32>>) -> Result<(), CoreError> {
        let handle = self.handle(key)?;
        if self.is_primary(key) {
            let files = files.map(|f| f.into_iter().map(|i| i as usize).collect());
            handle.release_held(files).await;
        }
        Ok(())
    }

    /// Where each of an entry's files is in its save path, as laid out (before any move).
    fn laid_out_paths(e: &Entry) -> Vec<PathBuf> {
        Self::laid_out_paths_at(e, &e.save_path)
    }

    /// Where each of an entry's files would be laid out with `save_path` as its save path.
    fn laid_out_paths_at(e: &Entry, save_path: &std::path::Path) -> Vec<PathBuf> {
        match &e.file_paths {
            Some(layout) => Self::places(save_path, layout),
            None => Self::places(save_path, &Self::named_layout(&e.torrent, e.naming)),
        }
    }

    /// Where each of an entry's files is on disk: at its place, or where a move that was
    /// cut short left it.
    fn entry_paths(e: &Entry) -> Vec<PathBuf> {
        let mut paths = Self::entry_places(e, &e.save_path);
        for (i, at) in &e.files.strays {
            if let Some(p) = paths.get_mut(*i as usize) {
                *p = PathBuf::from(at);
            }
        }
        paths
    }

    /// Where each of an entry's files belongs with `save_path` as its save path: in there,
    /// or where it was moved when it completed.
    fn entry_places(e: &Entry, save_path: &std::path::Path) -> Vec<PathBuf> {
        let mut paths = Self::laid_out_paths_at(e, save_path);
        for (i, to) in e.files.unfinished.iter().chain(&e.files.moved) {
            if let Some(p) = paths.get_mut(*i as usize) {
                *p = PathBuf::from(to);
            }
        }
        paths
    }

    /// Remove a torrent from its space, and with `delete_files` its downloaded files: to the
    /// trash or for good, whichever the settings say. See [`Self::remove_with`].
    pub async fn remove(&self, key: &Key, delete_files: bool) -> Result<(), CoreError> {
        let files = if delete_files {
            self.default_removal()
        } else {
            RemovedFiles::Keep
        };
        self.remove_with(key, files).await
    }

    /// Remove a torrent from its space, and do what `files` says with its downloaded files.
    /// Only its own are touched: another space's copy of the same torrent keeps its files and
    /// keeps seeding, and a file another torrent uses stays. Held copies and the part store go
    /// with the swarm's last entry. If the files can't go to the trash, the torrent stays.
    pub async fn remove_with(&self, key: &Key, files: RemovedFiles) -> Result<(), CoreError> {
        // On a task of its own: a client that hangs up mustn't stop it halfway.
        let (core, key) = (self.clone(), key.clone());
        tokio::spawn(async move { core.remove_now(&key, files).await })
            .await
            .expect("removing a torrent panicked")
    }

    async fn remove_now(&self, key: &Key, files: RemovedFiles) -> Result<(), CoreError> {
        let pending = self
            .inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .remove(key);
        if pending.is_some() {
            let k = key.clone();
            self.db(move |db| db.remove_torrent(&k)).await?;
            self.show_removed(key);
            tracing::info!(torrent = %key, "magnet link removed");
            return Ok(());
        }
        {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            Self::check_removable(e, files != RemovedFiles::Keep)?;
        }
        self.stop_unpacking(key).await;
        if files == RemovedFiles::Trash {
            self.trash_torrent(key).await?;
        }
        let delete_files = files == RemovedFiles::Delete;
        let (entry, others) = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            if files != RemovedFiles::Trash {
                let e = torrents.get(key).ok_or(CoreError::NotFound)?;
                Self::check_removable(e, delete_files)?;
            }
            let entry = torrents.remove(key).ok_or(CoreError::NotFound)?;
            let mut others: Vec<(Key, i64)> = torrents
                .iter()
                .filter(|(k, _)| k.id == key.id)
                .map(|(k, e)| (k.clone(), e.added_at))
                .collect();
            others.sort_by_key(|(k, at)| (*at, k.space));
            (entry, others)
        };
        let primary = self.is_primary(key);
        let mine = Self::entry_paths(&entry);
        if files == RemovedFiles::Keep {
            // Files left behind under a library folder stay reusable (see `folders`).
            let complete = self
                .complete_files(key, &entry.handle, &entry.torrent, &entry.placed)
                .await;
            self.keep_as_folder_files(&entry.torrent, &mine, &complete)
                .await;
        }
        if delete_files {
            // Before its own files, so the folders above both are empty after those.
            let unpacked = self.unpacked_files(key).await;
            let _ = tokio::task::spawn_blocking(move || unpack::delete(&unpacked)).await;
        }
        // Files another torrent also uses are never deleted: this one in another space that
        // saves to the same folder, or another one of the same content.
        let shared = if delete_files {
            self.used_elsewhere(key, &mine).await
        } else {
            HashSet::new()
        };
        if others.is_empty() {
            entry.handle.shutdown().await;
            self.inner
                .swarms
                .lock()
                .expect("swarms lock poisoned")
                .remove(&key.id);
            self.inner.reuse.forget(&key.id);
            let id = key.id.clone();
            if let Err(e) = self.db(move |db| db.delete_reuse(&id)).await {
                tracing::warn!(torrent = %key, error = %e, "could not delete file reuse records");
            }
            if let Err(e) = entry
                .handle
                .delete_data(delete_files.then_some(shared))
                .await
            {
                tracing::warn!(torrent = %key, error = %e, "could not delete all of the torrent's data");
            }
        } else if primary {
            // The swarm moves to the next entry's files.
            entry.handle.shutdown().await;
            if let Err(e) = entry.handle.delete_data(None).await {
                tracing::warn!(torrent = %key, error = %e, "could not delete the held copies and part store");
            }
            if delete_files {
                Self::delete_paths(&mine, &shared, &entry.save_path).await;
            }
            let next: Vec<Key> = others.iter().map(|(k, _)| k.clone()).collect();
            if let Err(e) = self.move_swarm(&key.id, &next, None) {
                tracing::error!(torrent = %key, error = %e, "could not move the swarm to another space's files");
            }
            self.sync_file_handling(&key.id).await;
        } else {
            entry.handle.remove_entry(key.engine()).await;
            if delete_files {
                Self::delete_paths(&mine, &shared, &entry.save_path).await;
            }
            self.sync_priorities(&key.id).await;
        }
        // Its own folder for unfinished files goes too, if nothing is left in it.
        if let Some(dir) = entry.files.unfinished_dir.clone().map(PathBuf::from) {
            let _ = tokio::task::spawn_blocking(move || unfinished::prune(&dir, &mine)).await;
        }
        let k = key.clone();
        self.db(move |db| db.remove_torrent(&k)).await?;
        self.forget_unpacks(key);
        self.forget_cross_seeds(key);
        self.show_removed(key);
        self.inner
            .seeding
            .lock()
            .expect("seeding lock poisoned")
            .remove(key);
        tracing::info!(torrent = %key, ?files, "torrent removed");
        Ok(())
    }

    /// Delete an entry's own files, but not those `keep` names by their place in `paths`, and
    /// the folders that end up empty below the save path.
    async fn delete_paths(paths: &[PathBuf], keep: &HashSet<usize>, root: &std::path::Path) {
        let paths: Vec<PathBuf> = paths
            .iter()
            .enumerate()
            .filter(|(i, _)| !keep.contains(i))
            .map(|(_, p)| p.clone())
            .collect();
        let root = root.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || {
            for p in &paths {
                match std::fs::remove_file(p) {
                    Ok(()) => {
                        let mut dir = p.parent();
                        while let Some(d) = dir {
                            if d == root || !d.starts_with(&root) || std::fs::remove_dir(d).is_err()
                            {
                                break;
                            }
                            dir = d.parent();
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => tracing::warn!(path = %p.display(), error = %e, "could not delete"),
                }
            }
        })
        .await;
    }

    /// Restart a swarm on the files of the first of `entries` (oldest first), the others
    /// joining it: its primary was removed. The new primary's files are checked, since
    /// it may have only some of them.
    fn move_swarm(
        &self,
        id: &str,
        entries: &[Key],
        resume: Option<SwarmResume>,
    ) -> Result<(), CoreError> {
        let Some((first, rest)) = entries.split_first() else {
            return Ok(());
        };
        let settings = self.settings();
        let (params, mut extra) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(first).ok_or(CoreError::NotFound)?;
            let others = || rest.iter().filter_map(|k| torrents.get(k).map(|x| (k, x)));
            let (merged, file_pieces) = wanted_by(std::iter::once(e).chain(others().map(|o| o.1)));
            let extra: Vec<EntryParams> = others()
                .map(|(k, x)| EntryParams {
                    key: k.engine(),
                    trackers: Some(x.trackers.clone()),
                    limits: engine_limits(x.limits),
                    group: x.group.clone(),
                    space: Some(engine_space(k.space)),
                    via: self.via(x.torrent.info_hashes(), x.network),
                    paused: x.paused || x.queued,
                    certificate: x.certificate.as_deref().cloned(),
                    tracker_session: None,
                })
                .collect();
            let file_paths = match (&e.file_paths, naming_from_byte(e.naming)) {
                (Some(p), _) => Some(p.clone()),
                (None, Naming::Portable) => None,
                (None, other) => e.torrent.info.paths(other).ok(),
            };
            let params = AddTorrent {
                held_path: Some(held_path_for(&self.inner.config.data_dir, &e.save_path, id)),
                parts_path: Some(self.parts_path(id)),
                unwanted: engine_policy(e.unwanted),
                paused: e.paused || e.queued,
                certificate: e.certificate.as_deref().cloned(),
                file_priorities: Some(merged),
                file_pieces,
                limits: engine_limits(e.limits),
                group: settings::group_for(&settings, e.label.as_deref()).map(str::to_owned),
                entry: first.engine(),
                trackers: Some(e.trackers.clone()),
                space: Some(engine_space(first.space)),
                via: self.via(e.torrent.info_hashes(), e.network),
                file_paths,
                file_locations: e.files.locations(e.torrent.info.files.len()),
                hold_downloads: e.held_for_space,
                reserve_space: e.files.reserve,
                ..AddTorrent::new(e.torrent.clone(), e.save_path.clone())
            };
            let params = match resume {
                Some(r) => AddTorrent {
                    held_path: Some(r.held_path),
                    have: r.have,
                    check_missing: r.check_missing,
                    placements: Some(r.placements),
                    linked: r.linked,
                    ..params
                },
                None => params,
            };
            (params, extra)
        };
        let handle = {
            let mut swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            let handle = self
                .inner
                .session
                .add_torrent(AddTorrent {
                    more_entries: std::mem::take(&mut extra),
                    ..params
                })
                .map_err(|_| CoreError::Duplicate)?;
            swarms.insert(
                id.to_owned(),
                Swarm {
                    handle: handle.clone(),
                    primary: first.space,
                },
            );
            handle
        };
        let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
        for k in entries {
            if let Some(e) = torrents.get_mut(k) {
                // The new swarm counts from zero.
                let counted = entry_stats(&e.handle.stats(), k);
                e.downloaded_base += counted.downloaded;
                e.uploaded_base += counted.uploaded;
                e.handle = handle.clone();
                e.stats_seen = Mutex::new(handle.watch());
                e.saved_seen = Mutex::new(handle.watch());
                e.placed.iter_mut().for_each(|p| *p = false);
                if self.via(e.torrent.info_hashes(), e.network) == Via::I2pApart {
                    // Since it was started, perhaps.
                    let (key, handle) = (k.engine(), handle.clone());
                    tokio::spawn(async move { handle.set_apart(key).await });
                }
            }
        }
        tracing::info!(torrent = %first, "the swarm moved to this space's files");
        Ok(())
    }

    /// Give every entry that isn't its swarm's primary the files that are complete and
    /// that it wants, in its own save path: a hard link where the volume allows, else a
    /// copy-on-write clone, else a copy (when the library setting allows copies). A file
    /// already at the path is left alone.
    async fn place_secondaries(&self) {
        let (allow_copy, floor) = {
            let s = self.settings();
            (s.library.allow_copy, s.min_free_space)
        };
        let now = std::time::Instant::now();
        // (secondary, its primary, the swarm, the files still to place)
        let work: Vec<(Key, Key, TorrentHandle, Vec<usize>)> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            // Every swarm has a primary entry, so as many entries as swarms means no
            // secondaries (a removal in progress can blur that for a pass; the next one
            // catches up). Checking each entry costs a lookup per torrent per second.
            if torrents.len() == swarms.len() {
                return;
            }
            torrents
                .iter()
                .filter_map(|(k, e)| {
                    let swarm = swarms.get(&k.id)?;
                    if swarm.primary == k.space
                        || e.moving
                        || e.place_retry.is_some_and(|t| now < t)
                    {
                        return None;
                    }
                    let todo: Vec<usize> = (0..e.placed.len())
                        .filter(|&i| {
                            !e.placed[i]
                                && e.file_priorities.get(i).is_some_and(|&p| p > 0)
                                && !e.torrent.info.files[i].is_pad()
                        })
                        .collect();
                    (!todo.is_empty()).then(|| {
                        (
                            k.clone(),
                            Key::new(swarm.primary, k.id.clone()),
                            swarm.handle.clone(),
                            todo,
                        )
                    })
                })
                .collect()
        };
        for (key, primary, handle, todo) in work {
            // The next pass has those whose files are moving now.
            let lock = self.files_lock(&key.id);
            let Ok(_files) = lock.try_lock() else {
                continue;
            };
            let Some(have) = handle.have().await else {
                continue;
            };
            let placements = handle.placements();
            let pairs: Vec<(usize, PathBuf, PathBuf)> = {
                let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
                let (Some(e), Some(p)) = (torrents.get(&key), torrents.get(&primary)) else {
                    continue;
                };
                let layout = Layout::from_info(&e.torrent.info);
                let (to, from) = (Self::entry_paths(e), Self::entry_paths(p));
                todo.into_iter()
                    .filter(|&i| {
                        placements.get(i) == Some(&Placement::Save)
                            && layout.file_pieces(i).all(|piece| have.get(piece))
                    })
                    .map(|i| (i, from[i].clone(), to[i].clone()))
                    .collect()
            };
            if pairs.is_empty() {
                continue;
            }
            let k = key.clone();
            let results: Vec<(usize, bool)> = tokio::task::spawn_blocking(move || {
                pairs
                    .into_iter()
                    .map(|(i, from, to)| {
                        if from == to || to.exists() {
                            return (i, true);
                        }
                        let copy = allow_copy && {
                            let length = std::fs::metadata(&from).map_or(0, |m| m.len());
                            disk_floor::room_for_copy(&to, length, floor)
                        };
                        let how = library::materialize(&from, &to, true, copy);
                        if let Some(how) = how {
                            tracing::info!(torrent = %k, file = %to.display(), ?how, "placed a file from another space's copy");
                        } else {
                            tracing::warn!(torrent = %k, file = %to.display(), "could not link or copy a file from another space's copy");
                        }
                        (i, how.is_some())
                    })
                    .collect()
            })
            .await
            .unwrap_or_default();
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            if let Some(e) = torrents.get_mut(&key) {
                for (i, ok) in results {
                    if ok {
                        e.placed[i] = true;
                    } else {
                        e.place_retry = Some(now + Duration::from_secs(60));
                    }
                }
            }
        }
    }

    /// Torrents of one space, or of every space (`None`).
    pub fn list(&self, space: Option<SpaceId>) -> Vec<TorrentSummary> {
        self.inner.store.list(space)
    }

    /// Per-space torrent counts and live transfer rates.
    pub fn space_stats(&self) -> HashMap<SpaceId, apitorrent_types::spaces::SpaceStats> {
        self.inner.store.space_stats()
    }

    pub async fn detail(&self, key: &Key) -> Result<TorrentDetail, CoreError> {
        let pending = self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .get(key)
            .map(|p| {
                (
                    p.uri.clone(),
                    p.magnet.trackers.clone(),
                    p.magnet.web_seeds.clone(),
                    p.unwanted,
                    p.naming,
                    p.limits,
                    p.files.clone(),
                    p.own_name(&key.id).to_owned(),
                )
            });
        if let Some((
            uri,
            trackers,
            web_seeds,
            unwanted_policy,
            naming,
            limits,
            file_options,
            own_name,
        )) = pending
        {
            let summary = self.inner.store.get(key).ok_or(CoreError::NotFound)?;
            let settings = self.settings();
            let seed_state = self
                .inner
                .seeding
                .lock()
                .expect("seeding lock poisoned")
                .get(key)
                .copied()
                .unwrap_or_default();
            let effective_seed_limits =
                crate::seeding::effective(&settings, summary.group.as_deref(), seed_state.limits);
            let effective_file_order = crate::files::effective_order(
                &settings,
                summary.group.as_deref(),
                file_options.order.as_ref(),
            );
            let effective_move_completed = crate::files::effective_move(
                &settings,
                self.space_moves().get(&key.space),
                summary.group.as_deref(),
                file_options.move_completed.as_ref(),
            );
            let effective_unpack = unpack::effective(
                &settings,
                summary.group.as_deref(),
                file_options.unpack.as_ref(),
            );
            return Ok(TorrentDetail {
                original_name: file_options.name.is_some().then_some(own_name),
                top_folder_clash: None,
                summary,
                files: Vec::new(),
                trackers: trackers.into_iter().map(|t| vec![t]).collect(),
                web_seeds,
                comment: None,
                created_by: None,
                creation_date: None,
                piece_length: 0,
                magnet: uri,
                unwanted_policy,
                limits,
                naming: policy_of(naming),
                peers: Vec::new(),
                countries_from: None,
                tracker_status: Vec::new(),
                seed_limits: seed_state.limits,
                effective_seed_limits,
                seeding_secs: 0,
                idle_secs: 0,
                seed_limit_reached: false,
                library_bytes: 0,
                file_order: file_options.order,
                effective_file_order,
                move_completed: file_options.move_completed,
                effective_move_completed,
                unpack: file_options.unpack,
                effective_unpack,
                archives: Vec::new(),
                first_last: file_options.first_last,
                super_seed: file_options.super_seed,
                ssl: None,
            });
        }
        let (torrent, handle, prios, unwanted_policy, limits, naming, trackers) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            (
                e.torrent.clone(),
                e.handle.clone(),
                e.file_priorities.clone(),
                e.unwanted,
                e.limits,
                e.naming,
                e.trackers.clone(),
            )
        };
        let (ssl, file_options, move_errors, names, for_now) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            (
                certificates::status(&torrent.info, e.certificate.as_deref()),
                e.files.clone(),
                e.move_errors.clone(),
                Self::shown_paths(e),
                Self::unfinished_paths(e),
            )
        };
        let primary = self.is_primary(key);
        let placements = {
            let h = handle.clone();
            tokio::task::spawn_blocking(move || h.placements())
                .await
                .expect("placements task panicked")
        };
        let summary = self.inner.store.get(key).ok_or(CoreError::NotFound)?;
        let have = handle
            .have()
            .await
            .unwrap_or_else(|| Bitfield::new(summary.pieces_total));
        let layout = Layout::from_info(&torrent.info);
        let reuse = self.inner.reuse.of(&key.id);
        let library_bytes = reuse.values().map(|r| r.bytes).sum();
        let files = torrent
            .info
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_pad())
            .map(|(i, f)| {
                let pieces = layout.file_pieces(i);
                let total = pieces.len();
                let done = pieces.filter(|&p| have.get(p)).count();
                let priority = prios.get(i).copied().unwrap_or(4);
                TorrentFile {
                    index: u32::try_from(i).expect("fits"),
                    path: names.now[i].clone(),
                    original_path: names.original(i),
                    length: f.length,
                    priority,
                    progress: if total == 0 { 1.0 } else { ratio(done, total) },
                    // Another space's entry has its wanted files in its save path only.
                    placement: match placements.get(i) {
                        _ if !primary && priority == 0 => FilePlacement::Parts,
                        _ if !primary => FilePlacement::Save,
                        Some(Placement::Held) => FilePlacement::Held,
                        Some(Placement::Parts) => FilePlacement::Parts,
                        _ => FilePlacement::Save,
                    },
                    reused: reuse.get(&i).cloned(),
                    sequential: file_options.is_sequential(i),
                    moved_to: file_options.moved_to(i).map(str::to_owned),
                    unfinished_path: for_now.get(i).cloned().flatten(),
                    move_error: move_errors.get(&i).cloned(),
                    skipped_by: file_options.skipped_by(i).map(str::to_owned),
                }
            })
            .collect();
        let mut magnet = Magnet::new(torrent.info.info_hashes());
        magnet.display_name = Some(torrent.info.name.clone());
        magnet.trackers = trackers.iter().flatten().cloned().collect();
        let seed = self.seed_state(key);
        let group = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .get(key)
            .and_then(|e| e.group.clone());
        let settings = self.settings();
        let effective_seed_limits = seeding::effective(&settings, group.as_deref(), seed.limits);
        let effective_file_order =
            crate::files::effective_order(&settings, group.as_deref(), file_options.order.as_ref());
        let effective_move_completed = crate::files::effective_move(
            &settings,
            self.space_moves().get(&key.space),
            group.as_deref(),
            file_options.move_completed.as_ref(),
        );
        let effective_unpack =
            unpack::effective(&settings, group.as_deref(), file_options.unpack.as_ref());
        let entry = key.engine();
        let peers: Vec<_> = handle
            .peers()
            .await
            .into_iter()
            .filter(|p| p.entry == entry)
            .collect();
        let countries = self.countries_for(peers.iter().map(|p| p.addr.ip()));
        Ok(TorrentDetail {
            top_folder_clash: file_options.top_folder_clash.clone(),
            original_name: file_options
                .name
                .is_some()
                .then(|| torrent.info.name.clone()),
            file_order: file_options.order.clone(),
            effective_file_order,
            move_completed: file_options.move_completed.clone(),
            effective_move_completed,
            unpack: file_options.unpack.clone(),
            effective_unpack,
            archives: self.archives(key),
            first_last: file_options.first_last,
            super_seed: file_options.super_seed,
            ssl,
            seed_limits: seed.limits,
            effective_seed_limits,
            seeding_secs: seed.seed_ms / 1000,
            idle_secs: seed.idle_ms / 1000,
            seed_limit_reached: seed.reached,
            library_bytes,
            summary,
            files,
            trackers,
            web_seeds: torrent.web_seeds.clone(),
            comment: torrent.comment.clone(),
            created_by: torrent.created_by.clone(),
            creation_date: torrent.creation_date,
            piece_length: torrent.info.piece_length,
            magnet: magnet.to_uri(),
            unwanted_policy,
            limits,
            naming: policy_of(naming),
            peers: peers
                .into_iter()
                .map(|p| peer_info(p, countries.as_deref()))
                .collect(),
            countries_from: countries.as_deref().map(countries::Countries::from),
            tracker_status: handle
                .trackers_of(Some(entry))
                .await
                .into_iter()
                .map(|t| apitorrent_types::TrackerInfo {
                    url: t.url,
                    tier: u32::try_from(t.tier).unwrap_or(u32::MAX),
                    peers: t.peers,
                    seeders: t.seeders,
                    leechers: t.leechers,
                    error: t.error,
                    warning: t.warning,
                    notes: t.quirks.iter().copied().map(tracker_note).collect(),
                    next_announce_at: t.next.map(unix_ms),
                    unused: t.unused,
                })
                .collect(),
        })
    }

    fn seed_state(&self, key: &Key) -> seeding::SeedState {
        self.inner
            .seeding
            .lock()
            .expect("seeding lock poisoned")
            .get(key)
            .copied()
            .unwrap_or_default()
    }

    /// Set a torrent's own seed limits (`None` follows its group's or the instance's). A
    /// change lets the new limits act, even if earlier ones already did.
    pub async fn set_seed_limits(
        &self,
        key: &Key,
        limits: Option<apitorrent_types::SeedLimits>,
    ) -> Result<(), CoreError> {
        self.handle(key)?;
        if let Some(l) = limits
            && (!l.ratio.is_finite() || l.ratio < 0.0)
        {
            return Err(CoreError::InvalidRequest(text!(
                "the ratio must be a number, 0 or more"
            )));
        }
        let state = {
            let mut map = self.inner.seeding.lock().expect("seeding lock poisoned");
            let s = map.entry(key.clone()).or_default();
            s.limits = limits;
            s.reached = false;
            *s
        };
        let k = key.clone();
        self.db(move |db| db.save_seed_states(&[(k, state)]))
            .await?;
        self.seed_limits_changed();
        Ok(())
    }

    /// There may be a seed limit to reach: count seeding time at the next refresh.
    fn seed_limits_changed(&self) {
        let mut clock = self.inner.seed_clock.lock().expect("seed clock poisoned");
        clock.limited = true;
    }

    /// Count seeding time, and act on torrents that reached their seed limits. Called every
    /// refresh, though without limits it only counts every [`COUNT_SEEDING_EVERY`]. Only
    /// torrents seeding right now count time: not paused, not queued. Each space's entry counts
    /// its own ratio: its own peers' traffic only.
    async fn apply_seed_limits(&self) {
        let elapsed = {
            let mut clock = self.inner.seed_clock.lock().expect("seed clock poisoned");
            let now = std::time::Instant::now();
            let e = now.duration_since(clock.counted);
            if !clock.limited && e < COUNT_SEEDING_EVERY {
                return;
            }
            clock.counted = now;
            clock.limited = false;
            u64::try_from(e.as_millis()).unwrap_or(u64::MAX)
        };
        let settings = self.settings();
        let mut limited = false;
        let mut due: Vec<(Key, apitorrent_types::SeedLimitAction)> = Vec::new();
        {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let mut seeding = self.inner.seeding.lock().expect("seeding lock poisoned");
            let mut resummarize = self
                .inner
                .resummarize
                .lock()
                .expect("resummarize lock poisoned");
            // Often, and over every torrent: no copies until a torrent has limits to check.
            for (key, e) in torrents.iter() {
                if e.paused || e.queued {
                    continue;
                }
                let (state, uploaded) = e.handle.state_and_uploaded(key.engine());
                if state != EngineState::Seeding {
                    continue;
                }
                let s = if let Some(s) = seeding.get_mut(key) {
                    s
                } else {
                    seeding.entry(key.clone()).or_default()
                };
                let minute = s.seed_ms / 60_000;
                s.count(elapsed, e.uploaded_base + uploaded);
                // Summaries show whole minutes (see `summarize`).
                if s.seed_ms / 60_000 != minute {
                    resummarize.insert(key.clone());
                }
                if s.reached {
                    continue;
                }
                let limits = seeding::effective(&settings, e.group.as_deref(), s.limits);
                if !limits.active() {
                    continue;
                }
                limited = true;
                let stats = e.handle.stats();
                let mine = entry_stats(&stats, key);
                let size: u64 = e
                    .torrent
                    .info
                    .files
                    .iter()
                    .filter(|f| !f.is_pad())
                    .map(|f| f.length)
                    .sum();
                let ratio = seeding::ratio(
                    e.uploaded_base + mine.uploaded,
                    e.downloaded_base + mine.downloaded,
                    size,
                );
                if seeding::reached(&limits, ratio, s) {
                    s.reached = true;
                    due.push((key.clone(), limits.action));
                }
            }
        }
        if limited {
            self.seed_limits_changed();
        }
        for (key, action) in due {
            use apitorrent_types::SeedLimitAction as A;
            tracing::info!(torrent = %key, ?action, "seed limits reached");
            let result = match action {
                A::Pause => self.pause(&key).await,
                A::Remove => self.remove(&key, false).await,
                A::RemoveWithData => self.remove(&key, true).await,
            };
            if let Err(e) = result {
                tracing::warn!(torrent = %key, error = %e, "could not act on the seed limits");
            }
            if action == A::Pause {
                let state = self.seed_state(&key);
                let k = key.clone();
                let _ = self.db(move |db| db.save_seed_states(&[(k, state)])).await;
            }
        }
    }

    /// Session-wide numbers for a status bar. The peer port, the port forward, the DHT, and the
    /// reachability are of the network interfaces `space` uses.
    pub fn session_stats(&self, space: SpaceId) -> apitorrent_types::SessionStats {
        let s = &self.inner.session;
        let settings = self.settings();
        let uplinks = s.uplinks(Some(&engine_space(space)));
        let main = uplinks.iter().find(|u| u.single).or(uplinks.first());
        let dht = dht_detail(&uplinks);
        let dht_nodes = dht
            .as_ref()
            .map(|d| d.ipv4.iter().chain(&d.ipv6).map(|t| t.nodes).sum());
        let dht_off_reason = dht.is_none().then(|| {
            if s.forced() || settings::forces_proxy(&settings) {
                apitorrent_types::DhtOffReason::ForceProxy
            } else if s.dht_enabled() {
                apitorrent_types::DhtOffReason::Offline
            } else {
                apitorrent_types::DhtOffReason::Disabled
            }
        });

        let (
            mut seeds,
            mut leechers,
            mut incoming,
            mut outgoing,
            mut utp_peers,
            mut webrtc_peers,
            mut tcp_peers,
            mut encrypted,
        ) = (0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
        {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            for (key, entry) in torrents.iter() {
                let stats = entry.handle.stats();
                let es = entry_stats(&stats, key);
                seeds = seeds.saturating_add(es.seeds);
                leechers = leechers.saturating_add(es.peers.saturating_sub(es.seeds));
                incoming = incoming.saturating_add(es.incoming);
                outgoing = outgoing.saturating_add(es.peers.saturating_sub(es.incoming));
                utp_peers = utp_peers.saturating_add(es.utp);
                webrtc_peers = webrtc_peers.saturating_add(es.webrtc);
                tcp_peers = tcp_peers.saturating_add(es.peers.saturating_sub(es.utp + es.webrtc));
                encrypted = encrypted.saturating_add(es.encrypted);
            }
        }
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let space_conns = s.space_connections(&engine_space(space));
        let proxy_peers = s.proxy().is_some_and(|p| p.peers || p.force);
        let connection_stats = Some(apitorrent_types::ConnectionStats {
            max: count(s.max_connections()),
            slots: count(s.connection_slots()),
            half_open: count(s.half_open()),
            max_half_open: count(s.max_half_open()),
            connect_rate: u32::try_from(s.connect_rate()).unwrap_or(u32::MAX),
            space: Some(count(space_conns.established)),
            space_slots: Some(count(space_conns.slots)),
            space_max: count(space_conns.limit),
            seeds,
            leechers,
            incoming,
            outgoing,
            utp_peers,
            webrtc_peers,
            tcp_peers,
            encrypted,
            utp: s.utp_enabled(),
            webrtc: s.webrtc_active(),
            encryption: settings.encryption,
            proxy_peers,
            force_proxy: s.forced(),
        });

        apitorrent_types::SessionStats {
            connections: u32::try_from(s.connections()).unwrap_or(u32::MAX),
            memory_used: s.memory_used(),
            memory_limit: s.memory_limit(),
            banned: u32::try_from(s.bans().len()).unwrap_or(u32::MAX),
            peer_port: main.map_or_else(|| s.listen_port(), |u| u.peer_port),
            dht_nodes,
            port_forward: main.and_then(|u| u.port_mapping.clone()).map(port_forward),
            reachability: main
                .map(|u| reachability(&u.reachability))
                .unwrap_or_default(),
            library_bytes: self.inner.reuse.total(),
            alt_speeds: self.alt_speeds_status(),
            networks: settings::network_statuses(uplinks),
            i2p: i2p::status(s.i2p()),
            connection_stats,
            dht,
            dht_off_reason,
        }
    }

    /// Ask a public service to connect back to the TCP peer port, from the daemon, once
    /// per network interface of `space`'s and family it listens on. The answers also show in
    /// [`Core::session_stats`].
    pub async fn check_port(
        &self,
        service: apitorrent_types::PortCheckService,
        space: SpaceId,
    ) -> Result<apitorrent_types::PortCheckResponse, CoreError> {
        use apitorrent_engine::port_check::PortCheckError;
        let checker = match service {
            apitorrent_types::PortCheckService::Transmission => PortChecker::Transmission,
            apitorrent_types::PortCheckService::Ifconfig => PortChecker::Ifconfig,
        };
        let answers = self
            .inner
            .session
            .check_port(checker, Some(&engine_space(space)))
            .await
            .map_err(|e| match e {
                PortCheckError::TooSoon { .. } => CoreError::Busy(Text::from(e)),
                PortCheckError::ForceProxy | PortCheckError::NotListening => {
                    CoreError::InvalidRequest(Text::from(e))
                }
            })?;
        let answer = |a: Option<Result<bool, Text>>| {
            a.map(|a| match a {
                Ok(open) => apitorrent_types::PortCheckAnswer {
                    open: Some(open),
                    error: None,
                },
                Err(e) => apitorrent_types::PortCheckAnswer {
                    open: None,
                    error: Some(e),
                },
            })
        };
        let interfaces = answers.into_iter().map(|a| {
            let [ipv4, ipv6] = a.families;
            apitorrent_types::InterfacePortCheck {
                interface: a.interface,
                ipv4: answer(ipv4),
                ipv6: answer(ipv6),
            }
        });
        Ok(apitorrent_types::PortCheckResponse {
            interfaces: interfaces.collect(),
        })
    }

    /// Take a removed torrent off the list, after any refresh that still saw it.
    fn show_removed(&self, key: &Key) {
        let _showing = self.inner.showing.lock().expect("showing lock poisoned");
        self.inner.store.apply(Vec::new(), vec![key.clone()]);
    }

    /// Publish one torrent's summary, when only it changed.
    fn refresh_one(&self, key: &Key) {
        let seed_ms = self.seed_state(key).seed_ms;
        let library_bytes = self.inner.reuse.bytes_of(&key.id);
        let _showing = self.inner.showing.lock().expect("showing lock poisoned");
        let summary = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .get(key)
            .map(|e| summarize(key, e, seed_ms, library_bytes));
        if let Some(s) = summary {
            self.inner.store.apply(vec![s], Vec::new());
        }
    }

    /// Date the torrents that now have every file they want. One whose completion is
    /// unknown counts as not complete once it is seen downloading.
    async fn note_completed(&self) {
        // Those whose files aren't at their final place yet.
        let mut settling: Vec<Key> = Vec::new();
        let mut changed: Vec<(Key, Completed)> = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter_map(|(key, e)| {
                if e.completed.at().is_some() {
                    return None;
                }
                let seen = e.stats_seen.lock().expect("stats lock poisoned");
                let stats = seen.borrow();
                // Its task hasn't looked at its pieces yet: it reads as downloading, with
                // nothing here, whatever it has.
                if stats.entries.is_empty() {
                    return None;
                }
                let next = match e.completed {
                    // With no file chosen there is nothing to complete.
                    Completed::NotYet if stats.finished && stats.wanted_total > 0 => {
                        // Being added, and not in the list yet: it has to be seen there
                        // unfinished first, or nobody is told that it finished (see `events`).
                        self.inner.store.get(key)?;
                        // Finished is when its files are at their final place: what is told
                        // then (a program, say) looks for them there. One that can't get
                        // there doesn't hold it up for good.
                        if e.files.settling(
                            e.file_paths.as_deref(),
                            &e.file_priorities,
                            &e.move_errors,
                        ) {
                            settling.push(key.clone());
                        }
                        // Read here, so that it is never before it got into the list.
                        Completed::At(now_ms())
                    }
                    Completed::Unknown
                        if stats.state == EngineState::Downloading && !stats.finished =>
                    {
                        Completed::NotYet
                    }
                    _ => return None,
                };
                Some((key.clone(), next))
            })
            .collect();
        // Only a primary's files are moved there, so only those are waited for.
        settling.retain(|key| self.is_primary(key));
        changed.retain(|(key, _)| !settling.contains(key));
        if changed.is_empty() {
            return;
        }
        // First, so that a stop in between doesn't lose them; queueing them again does nothing.
        self.unpack_finished(
            changed
                .iter()
                .filter(|(_, next)| next.at().is_some())
                .map(|(key, _)| key.clone())
                .collect(),
        )
        .await;
        let rows = changed.clone();
        if let Err(e) = self.db(move |db| db.set_completed(&rows)).await {
            tracing::warn!(error = %e, "could not record completed torrents; trying again");
            return;
        }
        let (completed, unfinished): (Vec<_>, Vec<_>) =
            changed.iter().partition(|(_, next)| next.at().is_some());
        let keys = |of: Vec<&(Key, Completed)>| -> Vec<Key> {
            of.into_iter().map(|(key, _)| key.clone()).collect()
        };
        let (completed, unfinished) = (keys(completed), keys(unfinished));
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            for (key, completed) in changed {
                if let Some(e) = torrents.get_mut(&key) {
                    e.completed = completed;
                }
            }
        }
        self.leave_unmoved(&completed).await;
        self.forget_stays(&unfinished).await;
    }

    /// Rebuild every summary from the engine and publish the changes.
    /// Only summaries that may have changed are rebuilt: all of them after a write to the
    /// torrents map, otherwise those whose engine stats changed. With nothing happening, a
    /// pass over 10,000 torrents builds nothing.
    fn refresh(&self) {
        use std::sync::atomic::Ordering;
        let _showing = self.inner.showing.lock().expect("showing lock poisoned");
        // Read before the lock: a write after this is caught by the next pass.
        let writes = self.inner.torrents.writes();
        let all = self.inner.refreshed_writes.swap(writes, Ordering::SeqCst) != writes;
        // Changes the engine doesn't see: seeding time (shown in whole minutes) and bytes
        // from the content library.
        let marked = std::mem::take(
            &mut *self
                .inner
                .resummarize
                .lock()
                .expect("resummarize lock poisoned"),
        );
        let reused = self.inner.reuse.take_changed();
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let picked: Vec<(&Key, &Entry)> = torrents
            .iter()
            .filter(|(k, e)| {
                let mut seen = e.stats_seen.lock().expect("stats lock poisoned");
                // Marked before summarizing, so a change after this shows next time.
                let changed = take_change(&mut seen);
                all || changed
                    || (!marked.is_empty() && marked.contains(*k))
                    || (!reused.is_empty() && reused.contains(&k.id))
            })
            .collect();
        let seeding = self.inner.seeding.lock().expect("seeding lock poisoned");
        let mut summaries: Vec<TorrentSummary> = picked
            .into_iter()
            .map(|(k, e)| {
                let seed_ms = seeding.get(k).map_or(0, |s| s.seed_ms);
                summarize(k, e, seed_ms, self.inner.reuse.bytes_of(&k.id))
            })
            .collect();
        drop(seeding);
        drop(torrents);
        let pending = self.inner.pending.read().expect("pending lock poisoned");
        summaries.extend(pending.iter().map(|(k, p)| summarize_pending(k, p)));
        drop(pending);
        self.inner.store.apply(summaries, Vec::new());
    }

    /// Save how long torrents have seeded.
    async fn save_seeding(&self) -> Result<(), CoreError> {
        let seeding: Vec<(Key, seeding::SeedState)> = self
            .inner
            .seeding
            .lock()
            .expect("seeding lock poisoned")
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        self.db(move |db| db.save_seed_states(&seeding)).await
    }

    /// Save resume state. Only a swarm's primary has pieces and placements of its own; the
    /// others save their totals.
    /// Only torrents whose resume state may have changed are saved: all of them after a
    /// write to the torrents map or a failed save, otherwise those whose engine stats
    /// changed. Saving all 10,000 every 30 s asked each one for its pieces and placements.
    /// Save resume state. `finals` holds the pieces of torrents that have stopped, by
    /// torrent id; the others are asked, after they flush.
    async fn save_resume(
        &self,
        finals: Option<&HashMap<TorrentId, Bitfield>>,
    ) -> Result<(), CoreError> {
        use std::sync::atomic::Ordering;
        let writes = self.inner.torrents.writes();
        let all = self.inner.saved_writes.swap(writes, Ordering::SeqCst) != writes;
        let result = self.save_resume_rows(all, finals).await;
        if result.is_err() {
            // What it marked as seen wasn't saved: save everything next time.
            self.inner.saved_writes.store(u64::MAX, Ordering::SeqCst);
        }
        result
    }

    async fn save_resume_rows(
        &self,
        all: bool,
        finals: Option<&HashMap<TorrentId, Bitfield>>,
    ) -> Result<(), CoreError> {
        let entries: Vec<(Key, TorrentHandle, u64, u64)> = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(_, e)| {
                let mut seen = e.saved_seen.lock().expect("stats lock poisoned");
                let changed = take_change(&mut seen);
                all || changed
            })
            .map(|(k, e)| {
                (
                    k.clone(),
                    e.handle.clone(),
                    e.downloaded_base,
                    e.uploaded_base,
                )
            })
            .collect();
        let mut rows = Vec::with_capacity(entries.len());
        // The rows of primaries, whose files are looked at together at the end.
        let mut primaries = Vec::new();
        for (key, handle, down, up) in entries {
            let stats = handle.stats();
            let mine = entry_stats(&stats, &key);
            // A torrent still checking has no pieces yet: saving none makes the next start
            // check again, where an empty bitfield would trust that nothing is there.
            if !self.is_primary(&key) || stats.state == EngineState::Checking {
                rows.push(ResumeRow {
                    key,
                    have: Vec::new(),
                    placements: Vec::new(),
                    linked: Vec::new(),
                    downloaded_total: down + mine.downloaded,
                    uploaded_total: up + mine.uploaded,
                });
                continue;
            }
            // Only pieces flushed to disk: after a power cut, resume data must not claim
            // a piece whose bytes never got there.
            let have = match finals {
                Some(f) => f.get(&key.id).cloned(),
                None => handle.have_flushed().await,
            };
            if let Some(have) = have {
                primaries.push((rows.len(), handle));
                rows.push(ResumeRow {
                    key,
                    have: have.as_bytes().to_vec(),
                    placements: Vec::new(),
                    linked: Vec::new(),
                    downloaded_total: down + mine.downloaded,
                    uploaded_total: up + mine.uploaded,
                });
            }
        }
        // On another thread, as it can wait for a move. In one go, as going there and back for
        // each of thousands of torrents was most of what an idle server did.
        let rows = tokio::task::spawn_blocking(move || {
            for (at, handle) in primaries {
                let placements = handle.placements();
                rows[at].placements = placements.into_iter().map(placement_to_byte).collect();
                rows[at].linked = pack_indices(&handle.linked());
            }
            rows
        })
        .await
        .expect("placements task panicked");
        self.db(move |db| db.save_resume(&rows)).await?;
        if let Some(state) = self.inner.session.dht_state().await {
            let encoded = base64::engine::general_purpose::STANDARD.encode(state);
            self.db(move |db| db.set_meta(DHT_STATE_KEY, &encoded))
                .await?;
        }
        Ok(())
    }

    async fn background(self) {
        let mut refresh = tokio::time::interval(REFRESH);
        let mut save = tokio::time::interval(SAVE_EVERY);
        save.tick().await;
        let mut save_seeding = tokio::time::interval(SAVE_SEEDING_EVERY);
        save_seeding.tick().await;
        let mut retire = tokio::time::interval(RETIRE_EVERY);
        retire.tick().await;
        loop {
            tokio::select! {
                _ = refresh.tick() => {
                    self.follow_speed_schedule();
                    // Torrents that finish move from the download limit to the seed limit.
                    self.apply_queue().await;
                    self.settle_supersedes().await;
                    self.settle_reuse().await;
                    self.start_cross_seeds().await;
                    self.apply_seed_limits().await;
                    self.place_secondaries().await;
                    self.notice_finished();
                    self.note_completed().await;
                    self.refresh();
                    self.inner.piece_maps.tidy();
                    self.count_transfer();
                    self.look_at_downloads();
                    self.rest_news_servers();
                }
                _ = save.tick() => {
                    if let Err(e) = self.save_resume(None).await {
                        tracing::error!(error = %e, "saving resume state failed");
                    }
                    if let Err(e) = self.save_transfer().await {
                        tracing::error!(error = %e, "saving what was transferred failed");
                    }
                    if let Err(e) = self.save_downloads().await {
                        tracing::error!(error = %e, "saving how far downloads are failed");
                    }
                }
                _ = save_seeding.tick() => {
                    if let Err(e) = self.save_seeding().await {
                        tracing::error!(error = %e, "saving seeding times failed");
                    }
                }
                _ = retire.tick() => self.retire_superseded().await,
                () = self.inner.stop.notified() => break,
            }
        }
    }

    /// Stop every torrent and save resume state. Torrents stop together: each drops its
    /// peers at once, finishes the piece writes under way, saves the pieces it had
    /// started, and flushes, within [`SHUTDOWN_GRACE`]. Resume state is saved from what
    /// they had once stopped.
    pub async fn shutdown(&self) -> Result<(), CoreError> {
        self.inner
            .stopping
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.inner.stop.notify_waiters();
        self.forget_staged(None);
        self.stop_moves();
        self.close_insides();
        self.close_media_cache().await;
        self.stop_downloads().await;
        for p in self
            .inner
            .pending
            .write()
            .expect("pending lock poisoned")
            .values_mut()
        {
            p.fetch = None;
        }
        let swarms: Vec<(TorrentId, TorrentHandle)> = self
            .inner
            .swarms
            .lock()
            .expect("swarms lock poisoned")
            .iter()
            .map(|(id, s)| (id.clone(), s.handle.clone()))
            .collect();
        let count = swarms.len();
        let mut stopping = tokio::task::JoinSet::new();
        for (id, h) in swarms {
            h.stop_moves();
            stopping.spawn(async move { (id, h.shutdown().await) });
        }
        let deadline = tokio::time::Instant::now() + SHUTDOWN_GRACE;
        let mut finals = HashMap::with_capacity(count);
        let mut stopped = 0usize;
        while let Ok(Some(done)) = tokio::time::timeout_at(deadline, stopping.join_next()).await {
            stopped += 1;
            if let Ok((id, Some(have))) = done {
                finals.insert(id, have);
            }
        }
        if stopped < count {
            tracing::warn!(
                still_busy = count - stopped,
                "torrents didn't stop in time; the pieces they hadn't saved download again"
            );
            stopping.abort_all();
        }
        if tokio::time::timeout_at(deadline, self.unpacking_ended())
            .await
            .is_err()
        {
            tracing::warn!("an archive is still being unpacked; it starts again next time");
        }
        // Moves stop by themselves; the record of the last one closes after it.
        if tokio::time::timeout_at(deadline, self.inner.recording.write())
            .await
            .is_err()
        {
            tracing::warn!("a file move didn't stop in time; the next start finishes it");
        }
        self.save_resume(Some(&finals)).await?;
        self.save_seeding().await?;
        self.save_transfer().await?;
        self.flush_reuse().await;
        self.inner.session.stop().await;
        tracing::info!("core stopped");
        Ok(())
    }
}

/// The DHT on the interfaces that are in use: each one's tables, and what they did together.
/// `None` when it runs on none.
fn dht_detail(uplinks: &[apitorrent_engine::UplinkReport]) -> Option<apitorrent_types::DhtDetail> {
    use apitorrent_types::{DhtDetail, DhtTableStats};
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let mut out: Option<DhtDetail> = None;
    for u in uplinks.iter().filter(|u| u.in_use) {
        let Some(dht) = &u.dht else { continue };
        let d = &dht.stats;
        let table =
            |t: apitorrent_dht::TableStats, port, ip: Option<std::net::IpAddr>| DhtTableStats {
                interface: u.interface.clone(),
                nodes: count(t.nodes),
                good: count(t.good),
                buckets: count(t.buckets),
                port,
                external_ip: ip.map(|ip| ip.to_string()),
            };
        let all = out.get_or_insert_default();
        all.read_only |= d.read_only;
        let [v4, v6] = dht.ports;
        all.ipv4
            .extend(d.ipv4.map(|t| table(t, v4, d.external_ipv4)));
        all.ipv6
            .extend(d.ipv6.map(|t| table(t, v6, d.external_ipv6)));
        all.active_lookups += count(d.active_lookups);
        all.pending_queries += count(d.pending_queries);
        all.stored_info_hashes += count(d.stored_info_hashes);
        all.stored_peers += count(d.stored_peers);
        all.queries_sent += d.queries_sent;
        all.responses_received += d.responses_received;
        all.timeouts += d.timeouts;
        all.queries_received += d.queries_received;
        all.errors_received += d.errors_received;
        all.rate_limited += d.rate_limited;
    }
    out
}

/// An entry's own share of its swarm's statistics.
fn entry_stats(stats: &apitorrent_engine::TorrentStats, key: &Key) -> EntryStats {
    let k = key.engine();
    stats
        .entries
        .iter()
        .find(|e| e.key == k)
        .cloned()
        .unwrap_or(EntryStats {
            key: k,
            paused: true,
            certificate: None,
            downloaded: 0,
            uploaded: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            incoming: 0,
            utp: 0,
            webrtc: 0,
            encrypted: 0,
            tracker_seeds: None,
            tracker_leechers: None,
        })
}

/// Unique lowercase tracker hostnames in order of first appearance.
fn tracker_hosts<'a>(urls: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out = Vec::new();
    for url in urls {
        if let Some(host) = client_import::tracker_host(url)
            && !out.contains(&host)
        {
            out.push(host);
        }
    }
    out
}

/// Whether there is something new to see, which then counts as seen. Marked only when there is:
/// a change right after the look would be marked too, and nobody would hear of it.
fn take_change<T>(seen: &mut tokio::sync::watch::Receiver<T>) -> bool {
    let changed = seen.has_changed().unwrap_or(true);
    if changed {
        seen.mark_unchanged();
    }
    changed
}

fn summarize(key: &Key, e: &Entry, seed_ms: u64, library_bytes: u64) -> TorrentSummary {
    let stats = e.handle.stats();
    let mine = entry_stats(&stats, key);
    let info = &e.torrent.info;
    let hashes = info.info_hashes();
    let state = match stats.state {
        EngineState::Checking => TorrentState::Checking,
        EngineState::Downloading => TorrentState::Downloading,
        EngineState::Seeding => TorrentState::Seeding,
        EngineState::Paused => TorrentState::Paused,
        EngineState::Error => TorrentState::Error,
    };
    TorrentSummary {
        id: key.id.clone(),
        space: key.space,
        name: e.name().to_owned(),
        root: e.root(),
        low_space_on: (e.low_space && state == TorrentState::Downloading && !stats.finished).then(
            || {
                let dir = e.files.downloads_to(&e.save_path);
                dir.to_string_lossy().into_owned()
            },
        ),
        reservation: match stats.space {
            SpaceState::Reserving if state == TorrentState::Downloading => {
                Some(Reservation::Reserving)
            }
            SpaceState::Reserved => Some(Reservation::Reserved),
            SpaceState::Unsupported => Some(Reservation::Unsupported),
            SpaceState::None | SpaceState::Reserving | SpaceState::NoRoom => None,
        },
        all_skipped: skip::nothing_left(&e.torrent, &e.file_priorities, &e.files.skipped),
        unfinished_dir: e
            .files
            .unfinished_dir
            .clone()
            .filter(|_| !e.files.unfinished.is_empty()),
        info_hash_v1: hashes.get_v1().map(|h| h.to_hex()),
        info_hash_v2: hashes.get_v2().map(|h| h.to_hex()),
        state: if e.moving {
            TorrentState::Moving
        } else if e.paused {
            TorrentState::Paused
        } else if mine.certificate.is_some() && state != TorrentState::Checking {
            TorrentState::Error
        } else if e.queued && stats.error.is_none() {
            TorrentState::Queued
        } else {
            state
        },
        progress: if stats.wanted_total == 0 {
            1.0
        } else {
            ratio(stats.wanted_have as usize, stats.wanted_total as usize)
        },
        size: info.content_length(),
        pieces_have: stats.pieces_have,
        pieces_total: stats.pieces_total,
        downloaded: e.downloaded_base + mine.downloaded,
        uploaded: e.uploaded_base + mine.uploaded,
        download_rate: mine.download_rate,
        upload_rate: mine.upload_rate,
        peers: mine.peers,
        seeds: mine.seeds,
        added_at: e.added_at,
        completed_at: e.completed.at(),
        imported_at: e.imported_at,
        label: e.label.clone(),
        tags: e.tags.clone(),
        save_path: e.save_path.to_string_lossy().into_owned(),
        private: info.private,
        network: e.network,
        error: stats
            .error
            .or_else(|| mine.certificate.map(|p| p.text()))
            .or_else(|| e.move_error.clone()),
        certificate_problem: mine.certificate.map(certificates::problem),
        queue_position: e.queue_position,
        forced: e.forced,
        group: e.group.clone(),
        superseded_by: e.superseded.target().cloned(),
        superseded_by_update: matches!(e.superseded, adapters::Link::Update(_)),
        waiting_in: e.waiting_in.clone(),
        leftover_in: e.leftover_in.clone(),
        trackers: tracker_hosts(e.trackers.iter().flatten().map(String::as_str)),
        tracker_seeds: mine.tracker_seeds,
        tracker_leechers: mine.tracker_leechers,
        download_limit: e.limits.download_rate,
        upload_limit: e.limits.upload_rate,
        seeding_secs: (seed_ms / 60_000) * 60,
        library_bytes,
    }
}

fn summarize_pending(key: &Key, p: &Pending) -> TorrentSummary {
    let id = key.id.as_str();
    let status = p
        .fetch
        .as_ref()
        .map(|(w, _)| w.borrow().clone())
        .unwrap_or_default();
    let hashes = p.magnet.info_hashes;
    TorrentSummary {
        id: id.to_owned(),
        space: key.space,
        name: p.name(id).to_owned(),
        root: None,
        unfinished_dir: None,
        low_space_on: None,
        reservation: None,
        all_skipped: false,
        info_hash_v1: hashes.get_v1().map(|h| h.to_hex()),
        info_hash_v2: hashes.get_v2().map(|h| h.to_hex()),
        state: if p.paused {
            TorrentState::Paused
        } else {
            TorrentState::Metadata
        },
        progress: 0.0,
        size: 0,
        pieces_have: 0,
        pieces_total: 0,
        downloaded: 0,
        uploaded: 0,
        download_rate: 0,
        upload_rate: 0,
        peers: status.peers,
        seeds: 0,
        added_at: p.added_at,
        completed_at: None,
        imported_at: p.imported_at,
        label: p.label.clone(),
        tags: p.tags.clone(),
        save_path: p.save_path.to_string_lossy().into_owned(),
        private: false,
        network: p.network,
        error: status.last_error,
        certificate_problem: None,
        queue_position: p.queue_position,
        forced: p.forced,
        group: None,
        superseded_by: None,
        superseded_by_update: false,
        waiting_in: None,
        leftover_in: None,
        trackers: tracker_hosts(p.magnet.trackers.iter().map(String::as_str)),
        tracker_seeds: None,
        tracker_leechers: None,
        download_limit: 0,
        upload_limit: 0,
        seeding_secs: 0,
        library_bytes: 0,
    }
}

/// Every tracker of a torrent's own.
pub(crate) fn tracker_urls(torrent: &Torrent) -> impl Iterator<Item = &str> {
    torrent.trackers.iter().flatten().map(String::as_str)
}

/// File priorities from a magnet link's `so` selection (BEP 53). Its indices count the
/// torrent's real files, skipping pad entries.
fn select_only_priorities(
    torrent: &Torrent,
    select: Option<&[std::ops::RangeInclusive<usize>]>,
) -> Vec<u8> {
    let files = &torrent.info.files;
    let Some(select) = select else {
        return vec![4; files.len()];
    };
    let mut real = 0usize;
    files
        .iter()
        .map(|f| {
            if f.is_pad() {
                return 0;
            }
            let chosen = select.iter().any(|r| r.contains(&real));
            real += 1;
            if chosen { 4 } else { 0 }
        })
        .collect()
}

fn peer_info(
    p: apitorrent_engine::PeerInfo,
    countries: Option<&countries::Countries>,
) -> apitorrent_types::PeerInfo {
    use apitorrent_engine::Transport;
    let mut flags = String::new();
    for (on, c) in [
        (p.outbound, 'O'),
        (p.am_choking, 'C'),
        (p.am_interested, 'I'),
        (p.peer_choking, 'c'),
        (p.peer_interested, 'i'),
        (p.on_parole, 'P'),
        (p.transport == Transport::Utp, 'U'),
        (p.transport == Transport::WebRtc, 'W'),
        (p.encrypted, 'E'),
    ] {
        if on {
            flags.push(c);
        }
    }
    apitorrent_types::PeerInfo {
        address: p.addr.to_string(),
        client: p.client,
        progress: p.progress,
        download_rate: p.download_rate,
        upload_rate: p.upload_rate,
        downloaded: p.downloaded,
        uploaded: p.uploaded,
        flags,
        country: countries.zip(p.addr.ip()).and_then(|(c, ip)| c.of(ip)),
    }
}

fn engine_limits(l: TorrentLimits) -> apitorrent_engine::limits::TorrentLimits {
    apitorrent_engine::limits::TorrentLimits {
        download_rate: l.download_rate,
        upload_rate: l.upload_rate,
        max_connections: l.max_connections.map(|n| n as usize),
        memory: None,
        upload_slots: l.upload_slots.map(|n| n as usize),
    }
}

#[allow(clippy::cast_precision_loss)]
fn ratio(a: usize, b: usize) -> f64 {
    a as f64 / b as f64
}

/// The router's port forwards, for the API.
fn port_forward(p: apitorrent_portmap::Status) -> apitorrent_types::PortForwardStatus {
    apitorrent_types::PortForwardStatus {
        method: p.method.map(|m| {
            match m {
                apitorrent_portmap::Method::NatPmp => "natPmp",
                apitorrent_portmap::Method::Upnp => "upnp",
            }
            .to_owned()
        }),
        external_ip: p.external_ip.map(|ip| ip.to_string()),
        error: p.error,
    }
}

/// The engine's reachability report, for the API.
fn reachability(
    r: &apitorrent_engine::reachability::ReachabilityReport,
) -> apitorrent_types::Reachability {
    use apitorrent_engine::reachability::{FamilyReport, PortReport, PortState};
    let (now, wall) = (std::time::Instant::now(), now_ms());
    let ms = |t: std::time::Instant| {
        wall - i64::try_from(now.saturating_duration_since(t).as_millis()).unwrap_or(i64::MAX)
    };
    let port = |p: &PortReport| apitorrent_types::PortReachability {
        port: p.port,
        state: match p.state {
            PortState::Open => apitorrent_types::PortState::Open,
            PortState::Waiting => apitorrent_types::PortState::Waiting,
            PortState::ProbablyClosed => apitorrent_types::PortState::ProbablyClosed,
            PortState::Closed => apitorrent_types::PortState::Closed,
        },
        incoming: p.incoming,
        last_incoming: p.last_incoming.map(ms),
        waiting_since: p.waiting_since.map(ms),
        check: p.check.map(|c| apitorrent_types::PortCheckResult {
            service: match c.checker {
                PortChecker::Transmission => apitorrent_types::PortCheckService::Transmission,
                PortChecker::Ifconfig => apitorrent_types::PortCheckService::Ifconfig,
            },
            open: c.open,
            at: ms(c.at),
        }),
    };
    let ip = |ip: Option<std::net::IpAddr>| ip.map(|ip| ip.to_string());
    let family = |f: &FamilyReport| apitorrent_types::FamilyReachability {
        external_ip: ip(f.external_ip),
        from_dht: ip(f.from_dht),
        from_peers: ip(f.from_peers),
        from_tracker: ip(f.from_tracker),
        from_router: ip(f.from_router),
        double_nat: f.double_nat,
        tcp: f.tcp.as_ref().map(port),
        utp: f.utp.as_ref().map(port),
        dht: f.dht.as_ref().map(port),
    };
    apitorrent_types::Reachability {
        ipv4: family(&r.ipv4),
        ipv6: family(&r.ipv6),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The wall-clock time of an instant, in Unix milliseconds.
fn unix_ms(at: std::time::Instant) -> i64 {
    let now = std::time::Instant::now();
    let ahead = at.saturating_duration_since(now).as_millis();
    let ago = now.saturating_duration_since(at).as_millis();
    let ms = |v: u128| i64::try_from(v).unwrap_or(i64::MAX);
    now_ms().saturating_add(ms(ahead)).saturating_sub(ms(ago))
}

fn pack_indices(indices: &[usize]) -> Vec<u8> {
    indices
        .iter()
        .flat_map(|&i| u32::try_from(i).unwrap_or(u32::MAX).to_le_bytes())
        .collect()
}

fn unpack_indices(bytes: &[u8]) -> Vec<usize> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c) as usize)
        .collect()
}

fn naming_from_byte(b: u8) -> Naming {
    match b {
        1 => Naming::Native {
            case_insensitive: false,
        },
        2 => Naming::Native {
            case_insensitive: true,
        },
        _ => Naming::Portable,
    }
}

fn policy_of(naming: u8) -> apitorrent_types::NamingPolicy {
    if naming == 0 {
        apitorrent_types::NamingPolicy::Portable
    } else {
        apitorrent_types::NamingPolicy::Native
    }
}

/// What a filesystem allows, found by trying it.
struct FsTraits {
    /// Names Windows forbids (`:` and a trailing `.`) can be created and read back.
    native_names: bool,
    case_insensitive: bool,
}

/// Try the filesystem under `dir`: create a scratch directory, a file with a name only
/// POSIX filesystems accept, and check whether names differing in case collide. A real
/// test is the only check that works for every OS, mount, junction and network share.
fn probe_filesystem(dir: &std::path::Path) -> std::io::Result<FsTraits> {
    std::fs::create_dir_all(dir)?;
    let scratch = dir.join(format!(".apitorrent-probe-{:08x}", rand_u32()));
    std::fs::create_dir(&scratch)?;
    let result = (|| {
        let odd = "probe:name.";
        let native_names = std::fs::write(scratch.join(odd), b"").is_ok()
            && std::fs::read_dir(&scratch)?
                .filter_map(Result::ok)
                .any(|e| e.file_name() == odd);
        std::fs::write(scratch.join("CaseProbe"), b"")?;
        let case_insensitive = scratch.join("CASEPROBE").exists();
        Ok(FsTraits {
            native_names,
            case_insensitive,
        })
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

fn rand_u32() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    nanos ^ std::process::id()
}

fn placement_to_byte(p: Placement) -> u8 {
    match p {
        Placement::Save => 0,
        Placement::Held => 1,
        Placement::Parts => 2,
    }
}

fn placement_from_byte(b: u8) -> Placement {
    match b {
        1 => Placement::Held,
        2 => Placement::Parts,
        _ => Placement::Save,
    }
}

fn policy_to_byte(p: UnwantedPolicy) -> u8 {
    match p {
        UnwantedPolicy::Hold => 0,
        UnwantedPolicy::Delete => 1,
    }
}

fn policy_from_byte(b: u8) -> UnwantedPolicy {
    if b == 1 {
        UnwantedPolicy::Delete
    } else {
        UnwantedPolicy::Hold
    }
}

fn engine_policy(p: UnwantedPolicy) -> EnginePolicy {
    match p {
        UnwantedPolicy::Hold => EnginePolicy::Hold,
        UnwantedPolicy::Delete => EnginePolicy::Delete,
    }
}

/// Choose a torrent's held area: inside the data directory when that is on the same volume
/// as the save path (holding a file is then a rename), otherwise a hidden directory in the
/// save path. The volume test is a real rename, which is the only check that works the same
/// on every platform and filesystem (mount points, junctions, network shares).
fn held_path_for(data_dir: &std::path::Path, save_path: &std::path::Path, id: &str) -> PathBuf {
    held_dir_for(data_dir, save_path).join(id)
}

/// The folder a torrent saved under `save_path` keeps held files in: under the data
/// directory when that is on the same volume (so a rename moves them), else beside the data.
fn held_dir_for(data_dir: &std::path::Path, save_path: &std::path::Path) -> PathBuf {
    let preferred = data_dir.join("held");
    let fallback = save_path.join(".apitorrent-held");
    let probe = || -> std::io::Result<bool> {
        std::fs::create_dir_all(data_dir.join("held"))?;
        std::fs::create_dir_all(save_path)?;
        let name = format!(
            ".apitorrent-probe-{}-{}",
            std::process::id(),
            PROBE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let from = save_path.join(&name);
        let to = data_dir.join("held").join(&name);
        std::fs::write(&from, b"")?;
        let moved = std::fs::rename(&from, &to).is_ok();
        let _ = std::fs::remove_file(if moved { &to } else { &from });
        Ok(moved)
    };
    match probe() {
        Ok(true) => preferred,
        Ok(false) => fallback,
        Err(e) => {
            tracing::warn!(error = %e, "could not probe the save path's volume");
            fallback
        }
    }
}

fn set_webrtc(session: &Session, settings: apitorrent_engine::WebRtc) {
    if let Err(e) = session.set_webrtc(settings) {
        tracing::error!(error = %e, "the WebRTC setting doesn't apply");
    }
}

/// Makes concurrent probes' file names unique.
static PROBE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Most trackers one entry may list.
const MAX_TRACKERS: usize = 200;

/// Announce tiers as given by a user: trimmed, empty tiers dropped, each URL `http`,
/// `https`, `udp`, `ws`, or `wss` and listed once.
fn clean_tiers(tiers: Vec<Vec<String>>) -> Result<Vec<Vec<String>>, CoreError> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for tier in tiers {
        let mut urls = Vec::new();
        for raw in tier {
            let url = raw.trim().to_owned();
            if url.is_empty() {
                continue;
            }
            let ok = url.len() <= 2048
                && url::Url::parse(&url).is_ok_and(|u| {
                    matches!(u.scheme(), "http" | "https" | "udp" | "ws" | "wss")
                        && u.host().is_some()
                });
            if !ok {
                return Err(CoreError::InvalidRequest(text!(
                    "\"{url}\" is not an http, https, udp, ws, or wss tracker URL",
                    url
                )));
            }
            if !seen.insert(url.clone()) {
                return Err(CoreError::InvalidRequest(text!(
                    "{url} is listed twice",
                    url
                )));
            }
            urls.push(url);
        }
        if !urls.is_empty() {
            out.push(urls);
        }
    }
    if seen.len() > MAX_TRACKERS {
        return Err(CoreError::InvalidRequest(text!(
            "at most {most} trackers",
            most = MAX_TRACKERS
        )));
    }
    Ok(out)
}

/// `own` with the trackers in `extra` that it doesn't have, in tiers after its own; `None`
/// if that adds nothing.
fn add_trackers(own: &[Vec<String>], extra: &[Vec<String>]) -> Option<Vec<Vec<String>>> {
    let mut tiers = own.to_vec();
    for tier in extra {
        let room = MAX_TRACKERS.saturating_sub(tiers.iter().map(Vec::len).sum());
        let more: Vec<String> = tier
            .iter()
            .filter(|url| !own.iter().flatten().any(|o| o == *url))
            .take(room)
            .cloned()
            .collect();
        if !more.is_empty() {
            tiers.push(more);
        }
    }
    (tiers.len() > own.len()).then_some(tiers)
}

/// How the API describes a tracker response quirk the engine worked around.
fn tracker_note(q: apitorrent_tracker::ResponseQuirk) -> apitorrent_types::TrackerNote {
    match q {
        apitorrent_tracker::ResponseQuirk::TrailingData { bytes } => {
            apitorrent_types::TrackerNote::TrailingData {
                bytes: u32::try_from(bytes).unwrap_or(u32::MAX),
            }
        }
    }
}

#[cfg(test)]
mod tracker_list_tests {
    use super::*;

    fn tiers(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|t| t.iter().map(|&u| u.to_owned()).collect())
            .collect()
    }

    #[test]
    fn trackers_are_added_after_a_torrents_own() {
        let own = tiers(&[&["http://a/announce"], &["http://b/announce"]]);
        let extra = tiers(&[
            &["http://b/announce"],
            &["udp://c:1", "http://a/announce", "udp://d:1"],
        ]);
        assert_eq!(
            add_trackers(&own, &extra).unwrap(),
            tiers(&[
                &["http://a/announce"],
                &["http://b/announce"],
                &["udp://c:1", "udp://d:1"]
            ])
        );
        assert_eq!(add_trackers(&own, &own), None);
        assert_eq!(add_trackers(&own, &[]), None);
        // A torrent that already has as many as may be listed keeps just those.
        let full = vec![(0..MAX_TRACKERS).map(|i| format!("udp://t{i}:1")).collect()];
        assert_eq!(add_trackers(&full, &extra), None);
    }

    #[test]
    fn tracker_lists_are_cleaned() {
        assert_eq!(
            clean_tiers(tiers(&[
                &[" http://a/announce ", ""],
                &[],
                &["udp://b:80", "https://c/x"]
            ]))
            .unwrap(),
            tiers(&[&["http://a/announce"], &["udp://b:80", "https://c/x"]])
        );
        assert!(clean_tiers(Vec::new()).unwrap().is_empty());
        for bad in [
            tiers(&[&["http://a"], &["http://a"]]),
            tiers(&[&["ftp://a"]]),
            tiers(&[&["not a url"]]),
            tiers(&[&["http://"]]),
        ] {
            assert!(clean_tiers(bad.clone()).is_err(), "{bad:?}");
        }
    }
}

#[cfg(test)]
mod take_over_tests {
    use super::{db::There, started_by_user};

    #[test]
    fn what_ran_there_starts_here() {
        for there in [
            There::Unknown,
            There::Stopped,
            There::Running,
            There::AskedToStop,
        ] {
            // Running now, whatever it did at the import.
            assert!(started_by_user(there, Some(true), None));
            assert!(started_by_user(there, None, Some(true)));
            // Stopped now: by the user, unless an earlier try to take it over did it.
            let ours = there == There::AskedToStop;
            assert_eq!(started_by_user(there, Some(false), None), ours);
            assert_eq!(started_by_user(there, None, Some(false)), ours);
        }
        // Nothing can be read there any more.
        assert!(started_by_user(There::Running, None, None));
        assert!(started_by_user(There::AskedToStop, None, None));
        assert!(!started_by_user(There::Stopped, None, None));
        assert!(!started_by_user(There::Unknown, None, None));
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
    use std::sync::Barrier;

    /// Several refreshes at once, and a change between them: whichever is done last, the list
    /// shows the change. And one that still saw a torrent doesn't bring it back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_list_never_keeps_an_older_state() {
        const OTHERS: usize = 3;
        const ROUNDS: u64 = 3000;
        let root = tempfile::tempdir().unwrap();
        let core = Core::start(CoreConfig {
            data_dir: root.path().join("data"),
            download_dir: root.path().join("downloads"),
            session: SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..SessionConfig::default()
            },
        })
        .await
        .unwrap();
        let torrent = TorrentBuilder::new("a.bin", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&["a.bin"], vec![1; 1000]))
            .build()
            .unwrap();
        let mut req = AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(&torrent),
        });
        req.paused = true;
        let id = core.add(DEFAULT_SPACE, req).await.unwrap();
        let key = Key::new(DEFAULT_SPACE, id);

        let (start, end) = (Barrier::new(OTHERS + 1), Barrier::new(OTHERS + 1));
        let older = std::thread::scope(|s| {
            for _ in 0..OTHERS {
                s.spawn(|| {
                    for _ in 0..ROUNDS {
                        start.wait();
                        core.refresh_one(&key);
                        end.wait();
                    }
                });
            }
            // Counted, not asserted: the others would wait for ever.
            let mut older = 0;
            for round in 1..=ROUNDS {
                start.wait();
                let mut torrents = core.inner.torrents.write().unwrap();
                torrents.get_mut(&key).unwrap().limits.download_rate = round;
                drop(torrents);
                core.refresh();
                end.wait();
                let shown = core.store().get(&key).unwrap().download_limit;
                older += u64::from(shown != round);
            }
            older
        });
        assert_eq!(older, 0, "of {ROUNDS} changes, shown as before");

        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    core.refresh_one(&key);
                }
            });
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(core.remove(&key, false))
            })
            .unwrap();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        assert_eq!(core.store().get(&key), None);
        core.shutdown().await.unwrap();
    }

    /// One whose data is already there can be checked before it gets into the list. It is
    /// shown unfinished first: a finish is told from the change.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_not_in_the_list_yet_does_not_finish() {
        let root = tempfile::tempdir().unwrap();
        let core = Core::start(CoreConfig {
            data_dir: root.path().join("data"),
            download_dir: root.path().join("downloads"),
            session: SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..SessionConfig::default()
            },
        })
        .await
        .unwrap();
        // This test looks at the torrents in place of the background loop. That one hears
        // this only between two rounds, so it is told more than once.
        for _ in 0..50 {
            core.inner.stop.notify_waiters();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        let data = vec![1; 1000];
        std::fs::write(root.path().join("downloads").join("a.bin"), &data).unwrap();
        let torrent = TorrentBuilder::new("a.bin", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], data))
            .build()
            .unwrap();
        let req = AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(&torrent),
        });
        let id = core.add(DEFAULT_SPACE, req).await.unwrap();
        let key = Key::new(DEFAULT_SPACE, id);
        let completed = || {
            core.inner
                .torrents
                .read()
                .unwrap()
                .get(&key)
                .unwrap()
                .completed
        };
        let checked = || {
            let torrents = core.inner.torrents.read().unwrap();
            let stats = torrents.get(&key).unwrap().handle.stats();
            stats.finished && !stats.entries.is_empty()
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            while !checked() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("its data is there");

        // As it is until `add` gets to showing it.
        core.show_removed(&key);
        core.note_completed().await;
        assert_eq!(completed(), Completed::NotYet);

        core.refresh_one(&key);
        assert_eq!(core.store().get(&key).unwrap().completed_at, None);
        core.note_completed().await;
        assert!(completed().at().is_some());
        core.refresh_one(&key);
        assert!(core.store().get(&key).unwrap().completed_at.is_some());
        core.shutdown().await.unwrap();
    }
}
