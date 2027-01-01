//! The per-torrent actor: owns the picker, the peer states and the piece buffers, and makes
//! every protocol decision for one torrent.

mod readers;
mod to_tcp;

use apitorrent_text::{Text, text};
pub use readers::{CantRead, FileReader};

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use tokio::sync::{mpsc, oneshot, watch};

use apitorrent_i2p::DestHash;
use apitorrent_metainfo::{InfoHashes, Keep, RawInfo, Sha1Hash, Sha256Hash, Torrent};
use apitorrent_tracker::ws::is_websocket;
use apitorrent_wire::extended::{
    self, ExtensionHandshake, HolepunchError, HolepunchMessage, I2pPexMessage, METADATA_PIECE_LEN,
    MetadataMessage, PexFlags, PexMessage, names,
};
use apitorrent_wire::{BlockRef, Decoder, Handshake, HashRequest, MAX_BLOCK_LEN, Message, PeerId};

use crate::address::{PeerAddr, PeerHost, Transport};
use crate::announce::{AnnounceNow, AnnounceRefused, Job, Totals, TrackerStatus};
use crate::ban::BanReason;
use crate::ban::Blocked;
use crate::bitfield::Bitfield;
use crate::foreign_parts::ForeignParts;
use crate::hashreq::LayerShape;
use crate::held_back::{self, HeldBack};
use crate::i2p::HALF_OPEN_EACH;
use crate::layout::{BLOCK_LEN, Layout};
use crate::limits::{Counter, Slot, Throttle, TorrentLimits};
use crate::metadata::{Carried, TrackerSession};
use crate::partial::{self, Started};
use crate::peer::{self, PeerCmd, PeerEvent};
use crate::picker::{PeerKey, Picker, PieceMap, Received};
use crate::reputation::Reputation;
use crate::reserve::{self, Reservation};
use crate::route::{Lease, Route, Routes, Tenant, Via};
use crate::session::{CameIn, Claim, Claims, Shared};
use crate::ssl::{Access, CertificateProblem, PeerCertificate, Tls};
use crate::storage::{AdoptMode, Adopted, FileStorage, Placement, Storage, StoragePaths};
use crate::uplink::{Uplink, is_overlay};
use crate::verify::{PieceHashes, Verdict};
use crate::voices::{Heard, Outgoing, VoiceId, Voices};
use crate::webrtc::{self, Met, Post, Seeking, Target};
use crate::webseed::{self, WebSeedEvent, WebSeedTorrent};

/// How often a torrent with something to do ticks: counts rates, chokes, announces and
/// connects more peers.
pub(crate) const TICK: Duration = Duration::from_secs(1);
/// How long a torrent without room to reserve its space waits before it looks again.
const RESERVE_AGAIN: Duration = Duration::from_secs(5);
/// How often a torrent with nothing to do ticks (see [`TorrentActor::next_tick`]).
const IDLE_TICK: Duration = Duration::from_secs(30);

/// How long the info dictionary stays in memory after a peer asked for a piece of it. Peers
/// ask for one piece after another, and each would read the whole of it again.
const INFO_LINGERS: Duration = Duration::from_secs(60);

/// How many requests for the info dictionary wait while it is read; more are refused.
const INFO_WAITING: usize = 256;

/// `at`, rounded up to the next whole second since the first call in this process.
fn on_grid(at: Instant) -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let epoch = *EPOCH.get_or_init(Instant::now);
    let Some(since) = at.checked_duration_since(epoch) else {
        return at;
    };
    let secs = since.as_secs() + u64::from(since.subsec_nanos() > 0);
    epoch + Duration::from_secs(secs)
}
/// At most this many PEX uTP hints are kept per torrent (each PEX message adds up to 50).
const MAX_UTP_HINTS: usize = 2000;
/// Peers on I2P a torrent keeps track of. An address there costs nothing to make up, and takes
/// over a minute to find out about.
const MOST_ON_I2P: usize = 1000;
/// Peer exchange adds to them only while there are fewer than this, which leaves room for what
/// trackers and people name.
const MOST_BY_I2P_PEX: usize = 200;
/// New ones taken from one message of peer exchange.
const MOST_IN_I2P_PEX: usize = 50;
const CHOKE_EVERY: u32 = 10;
/// Pieces a super-seed offers each peer at once (BEP 16). libtorrent offers two, so a
/// peer that hasn't passed one on yet still has another to fetch.
const SUPERSEED_OFFERS: usize = 2;
const OPTIMISTIC_EVERY: u32 = 3;
/// How long to wait before reconnecting to a peer whose connection ended normally.
const RECONNECT_AFTER: Duration = Duration::from_secs(10);
/// How long to wait before retrying a peer we failed to reach.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// How long to wait for a hash request to be answered before asking another peer.
const HASH_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// A web seed failing this many times in a row, or sending this many bad pieces, is
/// dropped.
const WEBSEED_MAX_FAILURES: u32 = 10;
const WEBSEED_MAX_BAD_PIECES: u32 = 3;

/// Our view of one web seed.
struct WebSeed {
    url: String,
    /// The piece it is fetching.
    piece: Option<u32>,
    failures: u32,
    bad_pieces: u32,
    disabled: bool,
    /// The uplink its piece comes over, by its id.
    uplink: u32,
}

/// A piece layer being fetched from peers (BEP 52).
struct LayerFetch {
    file: usize,
    shape: LayerShape,
    chunks: Vec<Option<Vec<Sha256Hash>>>,
    asked: HashMap<u32, (PeerKey, Instant)>,
    /// Peers that refused or answered wrongly; not asked again.
    refused: HashSet<PeerKey>,
}

/// Our extension ids, sent in the extension handshake. libtorrent's extensions get the ids
/// libtorrent gives them.
const OUR_UT_METADATA: u8 = 1;
const OUR_UT_PEX: u8 = 2;
const OUR_UPLOAD_ONLY: u8 = 3;
const OUR_UT_HOLEPUNCH: u8 = 4;
const OUR_LT_DONTHAVE: u8 = 7;
const OUR_I2P_PEX: u8 = 8;
/// The `reqq` we tell peers: how many requests one may have queued with us at once
/// (libtorrent's `max_allowed_in_request_queue`).
pub(crate) const OUR_REQQ: u32 = 2000;
/// How many peers an announce asks for while downloading.
pub(crate) const NUM_WANT: u32 = 50;
/// A peer's send budget, piece bytes being read or waiting to go out: half a second of its
/// upload rate, within these bounds (libtorrent: 50% of the rate, at most 500 KiB). The
/// socket's own send buffer holds what's in flight on the wire, so this only has to cover
/// a disk read. At 4 MiB a peer, seeding 3 torrents to 8 peers held ~100 MiB.
const SEND_BUDGET_MIN: u64 = 256 * 1024;
const SEND_BUDGET_MAX: u64 = 1024 * 1024;
/// Most bytes read from disk in one go: queued requests for consecutive blocks of a piece
/// are read together.
const READ_RUN_MAX: u32 = 256 * 1024;
/// Requests we keep outstanding to a peer: at least the session's `request_queue`, and up
/// to this many seconds of its download rate (libtorrent's `request_queue_time`), within
/// what the peer takes.
const REQUEST_QUEUE_SECS: u64 = 3;
/// The same while someone reads a file that is still downloading. What a peer was asked for
/// before arrives first, so this is about how long a player waits after a jump.
const READING_QUEUE_SECS: u64 = 1;
/// The fewest requests to a peer meanwhile, whatever the session's `request_queue`.
const READING_QUEUE: usize = 16;
/// The most requests outstanding to one peer, and what we assume a peer takes when its
/// handshake doesn't say (libtorrent's defaults, `max_out_request_queue` and 250).
const MAX_REQUEST_QUEUE: usize = 500;
const DEFAULT_PEER_REQQ: usize = 250;
/// Most bookend pieces started from disk and not yet finished, per torrent. Each holds a
/// piece buffer until peers send the rest.
const MAX_PREFILLED: usize = 4;

/// What the outside world sees of a torrent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TorrentState {
    Checking,
    Downloading,
    Seeding,
    Paused,
    Error,
}

/// What becomes of a peer added by hand (see [`TorrentHandle::add_peers_by_hand`]).
#[derive(Debug)]
pub enum ByHand {
    /// Being dialed, or next in line. Says how that ends: connected, or why not. A peer that
    /// can't be reached is tried again later, like any other.
    Dialing(oneshot::Receiver<Result<(), Text>>),
    AlreadyConnected,
    /// Kept for when the torrent runs: it is paused, being checked, or stopped by an error.
    NotRunning,
    /// Kept for when a connection closes: the torrent, its group or space, or the session has
    /// as many as it may.
    NoSlot,
    /// Kept for when an interface it may use is up and has an address of the peer's kind.
    NoNetwork,
    /// Refused, and forgotten.
    Blocked(Blocked),
    /// Refused: the entry isn't on the network this kind of address is on.
    OtherNetwork,
}

/// Whether the files of a torrent that reserves its space have it (see
/// [`AddTorrent::reserve_space`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpaceState {
    /// It doesn't reserve, or not yet, or has nothing left to download.
    #[default]
    None,
    /// Being reserved. It asks for no data until that is done.
    Reserving,
    /// Every file it downloads has its whole space.
    Reserved,
    /// The file system can't, so files grow as they are written.
    Unsupported,
    /// There is no room above the floor (see [`crate::Session::set_min_free_space`]). It asks
    /// for no data, and tries again now and then. Paused, it still looks whether there is.
    NoRoom,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentStats {
    pub state: TorrentState,
    pub pieces_have: u32,
    pub pieces_total: u32,
    /// Pieces of the files the user wants (priority above 0), and how many of those we
    /// have. Progress means `wanted_have / wanted_total`.
    pub wanted_total: u32,
    pub wanted_have: u32,
    /// Every wanted piece is here. Stays accurate while paused.
    pub finished: bool,
    /// Payload bytes received and sent in this session.
    pub downloaded: u64,
    pub uploaded: u64,
    /// Bytes per second over the last tick.
    pub download_rate: u64,
    pub upload_rate: u64,
    pub peers: u32,
    pub seeds: u32,
    pub error: Option<Text>,
    pub space: SpaceState,
    /// Each entry's own share, oldest first (see [`EntryParams`]).
    pub entries: Vec<EntryStats>,
}

/// Which entry of a torrent something belongs to. A torrent has one entry per space that
/// holds it, so most have exactly one.
pub type EntryKey = u64;

/// One entry of a torrent: a space's claim on the swarm. The swarm, the pieces and the
/// storage are shared; each entry has its own trackers, limits, pause state and transfer
/// counts. Every peer connection belongs to exactly one entry, whose limits it draws from and
/// whose counts it adds to:
///
/// - a peer a tracker returned belongs to the entry that announced to that tracker;
/// - DHT, PEX, LSD, web seed and incoming peers belong to the oldest running entry.
///
/// An entry reports to its trackers only its own peers' traffic, so data another entry
/// brought in is never claimed as downloaded (or uploaded) twice. An announce URL that
/// several running entries list is announced by the oldest of them only.
#[derive(Debug, Clone)]
pub struct EntryParams {
    pub key: EntryKey,
    /// Announce tiers; `None` uses the torrent's own.
    pub trackers: Option<Vec<Vec<String>>>,
    pub limits: TorrentLimits,
    /// The group whose shared limits apply too (see [`crate::Session::set_group`]).
    pub group: Option<String>,
    /// The space whose shared limits apply too (see [`crate::Session::set_space`]).
    pub space: Option<String>,
    /// The networks it is on.
    pub via: Via,
    pub paused: bool,
    /// What it shows the peers of an SSL torrent (see [`TorrentHandle::set_certificate`]).
    pub certificate: Option<PeerCertificate>,
    /// The tracker sessions of the magnet link's metadata fetch, for the entry to carry on
    /// (see [`TrackerSession`]).
    pub tracker_session: Option<TrackerSession>,
}

impl EntryParams {
    pub fn new(key: EntryKey) -> Self {
        Self {
            key,
            trackers: None,
            limits: TorrentLimits::default(),
            group: None,
            space: None,
            via: Via::default(),
            paused: false,
            certificate: None,
            tracker_session: None,
        }
    }
}

/// One entry's statistics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryStats {
    pub key: EntryKey,
    /// It doesn't run: it was paused, or see `certificate`.
    pub paused: bool,
    /// Why it can't meet the peers of an SSL torrent, for which it doesn't run.
    pub certificate: Option<CertificateProblem>,
    /// Payload bytes this entry's peers sent us and we sent them, in this session.
    pub downloaded: u64,
    pub uploaded: u64,
    pub download_rate: u64,
    pub upload_rate: u64,
    pub peers: u32,
    pub seeds: u32,
    pub incoming: u32,
    pub utp: u32,
    pub webrtc: u32,
    pub encrypted: u32,
    pub tracker_seeds: Option<u32>,
    pub tracker_leechers: Option<u32>,
}

/// One connected peer, for display. The flags are the protocol's own state.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub struct PeerInfo {
    pub addr: PeerAddr,
    /// The client, from its peer id or its extension handshake.
    pub client: String,
    /// Fraction of the torrent it has, 0 to 1.
    pub progress: f64,
    /// Bytes per second over the last tick.
    pub download_rate: u64,
    pub upload_rate: u64,
    pub downloaded: u64,
    pub uploaded: u64,
    /// We connected to it (rather than it to us).
    pub outbound: bool,
    pub am_choking: bool,
    pub am_interested: bool,
    pub peer_choking: bool,
    pub peer_interested: bool,
    /// Suspected of sending bad data: only given whole pieces of its own.
    pub on_parole: bool,
    pub transport: Transport,
    /// The payload is encrypted: MSE with RC4, or a transport that encrypts by itself.
    pub encrypted: bool,
    /// The entry the connection belongs to.
    pub entry: EntryKey,
}

/// A piece a torrent verified and wrote, from [`crate::Session::piece_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PieceEvent {
    pub torrent: InfoHashes,
    pub piece: u32,
    pub origin: PieceOrigin,
}

/// A file whose every piece is now verified and written, from
/// [`crate::Session::file_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileEvent {
    pub torrent: InfoHashes,
    pub file: usize,
}

/// Where a verified piece's bytes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceOrigin {
    /// From peers or web seeds.
    Downloaded,
    /// A bookend: `from_disk` of its bytes were read from files the content library
    /// supplied (see [`TorrentHandle::set_reused`]), the rest downloaded.
    Bookend { from_disk: u32 },
    /// Handed over by [`TorrentHandle::offer_piece`].
    Offered,
    /// Found on re-hashing a file put in place by [`TorrentHandle::adopt_file`].
    Adopted,
}

/// The answer to [`TorrentHandle::offer_piece`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offered {
    /// It verified and was written: the torrent has the piece now.
    Taken,
    /// It doesn't match this torrent's hash.
    Mismatch,
    /// Not needed: had, not wanted, already in progress, the wrong size, or the torrent
    /// isn't running (checking, or gone).
    NotNeeded,
    /// It verified, but writing it failed.
    Failed(Text),
}

/// Why [`TorrentHandle::adopt_file`] didn't replace a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdoptRefused {
    /// The torrent has (or is downloading) a piece touching the file, so the file holds
    /// verified bytes; or the file isn't wanted; or the torrent is still checking.
    InUse,
    /// The link, clone or copy failed.
    Io(Text),
}

/// What [`TorrentHandle::adopt_file`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adoption {
    pub how: Adopted,
    /// Pieces touching the file that verified afterwards and weren't had before.
    pub gained: Vec<u32>,
}

/// What happens to a file that is deselected after some of it was downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnwantedPolicy {
    /// Move it to the torrent's held area, so selecting it again needs no download.
    #[default]
    Hold,
    /// Delete it, keeping only the boundary bytes the torrent's wanted files still need.
    Delete,
}

/// Parameters for adding a torrent. Start from [`AddTorrent::new`].
#[allow(clippy::struct_excessive_bools, reason = "independent switches")]
#[derive(Debug, Clone)]
pub struct AddTorrent {
    pub torrent: Arc<Torrent>,
    pub save_path: PathBuf,
    /// The torrent's held area. Defaults to `.apitorrent/held/<id>` in the save path.
    pub held_path: Option<PathBuf>,
    /// The torrent's part store. Defaults to `.apitorrent/<id>.parts` in the save path.
    pub parts_path: Option<PathBuf>,
    /// Pieces known to be on disk (resume data). `None` means check the files.
    pub have: Option<Bitfield>,
    /// Check the files for the pieces `have` lacks: there may be more on disk than it says.
    pub check_missing: bool,
    /// Each file's placement (resume data). `None` derives them from the priorities:
    /// files with priority 0 live in the part store, the rest in the save path.
    pub placements: Option<Vec<Placement>>,
    pub unwanted: UnwantedPolicy,
    pub paused: bool,
    /// Peers to try straight away.
    pub peers: Vec<PeerAddr>,
    /// One priority per file; `None` downloads everything at the default priority.
    pub file_priorities: Option<Vec<u8>>,
    /// See [`TorrentHandle::set_files_wanted`].
    pub file_pieces: FilePieces,
    /// The first entry's key (see [`EntryParams`]). `paused`, `limits` and `group` are the
    /// first entry's too.
    pub entry: EntryKey,
    /// The first entry's announce tiers; `None` uses the torrent's own.
    pub trackers: Option<Vec<Vec<String>>>,
    /// The first entry's space (see [`crate::Session::set_space`]).
    pub space: Option<String>,
    /// What the first entry shows the peers of an SSL torrent (see
    /// [`TorrentHandle::set_certificate`]).
    pub certificate: Option<PeerCertificate>,
    /// The networks the first entry is on.
    pub via: Via,
    /// More entries, after the first, oldest first.
    pub more_entries: Vec<EntryParams>,
    /// This torrent's own rate, connection and memory limits.
    pub limits: TorrentLimits,
    /// The group whose shared limits apply too (see [`crate::Session::set_group`]).
    pub group: Option<String>,
    /// Each file's path under the save path, overriding the torrent's own (portable)
    /// paths. Used for native naming. Must have one entry per file.
    pub file_paths: Option<Vec<Vec<String>>>,
    /// Files that are hard links to another torrent's copy (the content library). Writes
    /// that would change them give this torrent its own copy first.
    pub linked: Vec<usize>,
    /// Files whose bytes on disk came from the content library (see
    /// [`TorrentHandle::set_reused`]).
    pub reused: Vec<usize>,
    /// Files relocated earlier by [`TorrentHandle::relocate_file`] (resume data): one
    /// entry per file, `Some` where the file lives at that path instead of under the save
    /// path.
    pub file_locations: Option<Vec<Option<PathBuf>>>,
    /// The file order (see [`TorrentHandle::set_file_order`]).
    pub file_order: Option<Vec<usize>>,
    /// Files read while they download, each with the byte its reader needs next (see
    /// [`TorrentHandle::set_stream`]).
    pub streams: Vec<(usize, u64)>,
    /// Each file's first and last piece first (see [`TorrentHandle::set_first_last`]).
    pub first_last: bool,
    /// Super-seeding (see [`TorrentHandle::set_super_seed`]).
    pub super_seed: bool,
    /// Ask for no data for now (see [`TorrentHandle::hold_downloads`]).
    pub hold_downloads: bool,
    /// Take the files' whole space on disk before they download, where the file system can.
    /// Files selected later get theirs then. Nothing is asked for until that is done.
    pub reserve_space: bool,
    /// The first entry's tracker sessions from the magnet link's metadata fetch
    /// ([`crate::metadata::Fetched::trackers`]), so trackers see one client from the
    /// fetch's first announce on. Without, the torrent starts its own.
    pub tracker_session: Option<TrackerSession>,
}

impl AddTorrent {
    pub fn new(torrent: Arc<Torrent>, save_path: impl Into<PathBuf>) -> Self {
        Self {
            torrent,
            save_path: save_path.into(),
            held_path: None,
            parts_path: None,
            have: None,
            check_missing: false,
            placements: None,
            unwanted: UnwantedPolicy::default(),
            paused: false,
            peers: Vec::new(),
            file_priorities: None,
            file_pieces: FilePieces::new(),
            entry: 0,
            trackers: None,
            space: None,
            certificate: None,
            via: Via::default(),
            more_entries: Vec::new(),
            limits: TorrentLimits::default(),
            group: None,
            file_paths: None,
            linked: Vec::new(),
            reused: Vec::new(),
            file_locations: None,
            file_order: None,
            streams: Vec::new(),
            first_last: false,
            super_seed: false,
            hold_downloads: false,
            reserve_space: false,
            tracker_session: None,
        }
    }

    /// The first entry, from the fields that describe it.
    fn first_entry(&self) -> EntryParams {
        EntryParams {
            key: self.entry,
            trackers: self.trackers.clone(),
            limits: self.limits,
            group: self.group.clone(),
            space: self.space.clone(),
            via: self.via,
            paused: self.paused,
            certificate: self.certificate.clone(),
            tracker_session: self.tracker_session.clone(),
        }
    }
}

pub(crate) enum Command {
    #[cfg(test)]
    Test(Box<dyn FnOnce(&mut TorrentActor) + Send>),
    AddPeers(Vec<PeerAddr>),
    AddByHand {
        entry: EntryKey,
        peers: Vec<PeerAddr>,
        reply: oneshot::Sender<Vec<ByHand>>,
    },
    /// The pieces we have right now, for resume data.
    Have(oneshot::Sender<Bitfield>),
    /// The trackers of one entry, or of every entry.
    Trackers(Option<EntryKey>, oneshot::Sender<Vec<TrackerStatus>>),
    /// Announce to one entry's trackers as soon as they allow.
    AnnounceNow(
        EntryKey,
        oneshot::Sender<Result<AnnounceNow, AnnounceRefused>>,
    ),
    Peers(oneshot::Sender<Vec<PeerInfo>>),
    PieceMap(oneshot::Sender<PieceMap>),
    /// One priority per file (0 = skip, up to [`crate::picker::MAX_PRIORITY`]).
    FilePriorities(Vec<u8>, FilePieces),
    FileOrder(Option<Vec<usize>>),
    Stream(usize, Option<u64>),
    /// Someone reads a file (see [`FileReader`]).
    Read(readers::Ask),
    FirstLast(bool),
    SuperSeed(bool),
    HoldDownloads(bool),
    SetUnwantedPolicy(UnwantedPolicy),
    SetLimits(EntryKey, TorrentLimits),
    SetGroup(EntryKey, Option<String>),
    SetSpace(EntryKey, Option<String>),
    SetCertificate(EntryKey, Option<Box<PeerCertificate>>),
    SetVia(EntryKey, Via),
    SetApart(EntryKey),
    SetTrackers(EntryKey, Vec<Vec<String>>),
    AddEntry(Box<EntryParams>),
    RemoveEntry(EntryKey),
    PauseEntry(EntryKey),
    ResumeEntry(EntryKey),
    /// Delete the held copies of these files.
    ReleaseHeld(Vec<usize>),
    OfferPiece(u32, Vec<u8>, oneshot::Sender<Offered>),
    AdoptFile(
        usize,
        PathBuf,
        AdoptMode,
        oneshot::Sender<Result<Adoption, AdoptRefused>>,
    ),
    SetReused(Vec<usize>),
    /// Verify every piece on disk again, as on a first start.
    Recheck,
    Pause,
    Resume,
    /// Stop: finish the writes under way, save the pieces started, flush, and answer with
    /// the pieces had (`None` while checking, or if the flush failed).
    Shutdown(oneshot::Sender<Option<Bitfield>>),
    /// The pieces had, once everything written so far is flushed: what resume data may
    /// record. No answer if the flush fails.
    HaveFlushed(oneshot::Sender<Bitfield>),
}

/// To a torrent's task. Its queue has room for [`QUEUE_ROOM`] of them from the start, in every
/// torrent, so the large ones are boxed.
pub(crate) enum ActorMsg {
    Command(Command),
    Incoming(Box<Incoming>),
    /// A tracker introduced a peer: is it wanted?
    Introduced {
        entry: EntryKey,
        peer: PeerId,
        reply: oneshot::Sender<bool>,
    },
    /// The TCP connection to move a peer to is open, or why not.
    TcpOpened {
        peer: PeerKey,
        result: Result<Box<to_tcp::OpenTcp>, Text>,
    },
    /// The check of the files on disk: the pieces that verified, or why it couldn't run.
    Checked(Result<Bitfield, Text>),
    /// The pieces started before the last stop, read back.
    StartedLoaded(Vec<Started>),
    PieceWritten {
        piece: u32,
        result: Result<Verdict, Text>,
        /// SHA-1 of each block, when asked for or when the piece failed.
        digests: Option<Vec<Sha1Hash>>,
    },
    /// Consecutive blocks of one piece, read in one go.
    BlocksRead {
        peer: PeerKey,
        blocks: Vec<BlockRef>,
        result: Result<Bytes, Text>,
    },
    Announced {
        entry: EntryKey,
        voice: VoiceId,
        answer: Box<(Job, Heard)>,
    },
    /// A batch of placement changes finished.
    Moved {
        files: Vec<usize>,
        result: Result<(), Text>,
    },
    /// An offered piece was hashed (and written, if it verified).
    OfferWritten {
        piece: u32,
        result: Result<Verdict, Text>,
        reply: oneshot::Sender<Offered>,
    },
    /// A file was adopted (or not), and the pieces touching it re-hashed.
    FileAdopted {
        file: usize,
        result: Result<(Adopted, Vec<u32>), Text>,
        reply: oneshot::Sender<Result<Adoption, AdoptRefused>>,
    },
    /// The files' space was reserved, or not. `round` is the [`TorrentActor::space_round`] it
    /// was for.
    SpaceReserved {
        round: u32,
        /// It only looked for room, for a paused torrent.
        look: bool,
        result: std::io::Result<Reservation>,
    },
    /// A bookend piece's blocks were read from the library's files.
    Prefilled {
        piece: u32,
        result: Result<Vec<(u32, Vec<u8>)>, Text>,
    },
    /// The info dictionary was read back, for the peers in [`TorrentActor::info_wanted`].
    InfoRead(Result<Arc<RawInfo>, Text>),
}

const _: () = assert!(size_of::<ActorMsg>() <= 96);

/// A connection someone made to us.
pub(crate) struct Incoming {
    pub(crate) stream: peer::BoxIo,
    pub(crate) handshake: Handshake,
    pub(crate) link: peer::Link,
    /// How it was met, for an SSL torrent.
    pub(crate) tls: Option<Arc<Tls>>,
    pub(crate) addr: PeerAddr,
    /// The uplink it came in on.
    pub(crate) way: CameIn,
    /// For one a tracker introduced (see [`crate::webrtc`]).
    pub(crate) met: Option<Met>,
}

/// How many messages a tokio queue has room for from the start.
const QUEUE_ROOM: usize = 32;

/// What every torrent's task and its queues take, whatever it does.
const TASK_BYTES: usize = size_of::<TorrentActor>()
    + QUEUE_ROOM
        * (size_of::<ActorMsg>()
            + size_of::<(PeerKey, PeerEvent)>()
            + size_of::<Box<WebSeedEvent>>()
            + size_of::<Vec<usize>>());

/// Handle to a running torrent.
#[derive(Debug, Clone)]
pub struct TorrentHandle {
    pub(crate) info_hashes: InfoHashes,
    pub(crate) tx: mpsc::Sender<ActorMsg>,
    pub(crate) stats: watch::Receiver<TorrentStats>,
    /// The pieces the starting check (or the validated resume data) found.
    pub(crate) checked: watch::Receiver<Option<Bitfield>>,
    pub(crate) storage: Arc<dyn Storage>,
    /// Bytes of piece data the torrent holds in memory.
    pub(crate) memory: Arc<AtomicU64>,
    pub(crate) heap: Arc<HeapCounters>,
}

/// What a torrent holds on the heap besides its metadata. Its task writes it about once a
/// tick; the handles read it.
#[derive(Debug, Default)]
pub(crate) struct HeapCounters {
    pieces: AtomicU64,
    state: AtomicU64,
    connections: AtomicU64,
}

/// A torrent's heap memory besides its metadata (see [`TorrentHandle::heap`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TorrentHeap {
    /// Pieces partly here or being written. Less than [`TorrentHandle::memory_used`], which
    /// counts a piece from when it is first asked for.
    pub pieces: u64,
    /// Its live state: the piece picker, hashes, file table, trackers, and the peers it
    /// knows of but isn't connected to.
    pub state: u64,
    /// Its connections: what it keeps for each, and their read and write buffers.
    pub connections: u64,
}

impl TorrentHandle {
    /// Bytes set aside for the pieces this torrent has started: its share of
    /// [`crate::Session::memory_used`]. A piece takes up memory once its first block is here.
    pub fn memory_used(&self) -> u64 {
        self.memory.load(Ordering::Relaxed)
    }

    /// Heap memory the torrent holds besides its metadata, as of its last tick
    /// (every second while active, every 30 while idle).
    pub fn heap(&self) -> TorrentHeap {
        TorrentHeap {
            // What is set aside is always current: nothing is held once it is 0.
            pieces: (self.heap.pieces.load(Ordering::Relaxed)).min(self.memory_used()),
            state: self.heap.state.load(Ordering::Relaxed),
            connections: self.heap.connections.load(Ordering::Relaxed),
        }
    }

    pub fn info_hashes(&self) -> InfoHashes {
        self.info_hashes
    }

    pub fn stats(&self) -> TorrentStats {
        self.stats.borrow().clone()
    }

    /// Just the state, without copying the stats: for passes over every torrent.
    pub fn state(&self) -> TorrentState {
        self.stats.borrow().state
    }

    /// Just the state and what one entry has uploaded, likewise.
    pub fn state_and_uploaded(&self, entry: EntryKey) -> (TorrentState, u64) {
        let stats = self.stats.borrow();
        let mine = stats.entries.iter().find(|e| e.key == entry);
        (stats.state, mine.map_or(0, |e| e.uploaded))
    }

    /// The pieces the torrent's starting check found (or its validated resume data), once
    /// the check is done: what was on disk before anything was downloaded.
    pub fn checked(&self) -> Option<Bitfield> {
        self.checked.borrow().clone()
    }

    /// A receiver that changes whenever the stats are refreshed.
    pub fn watch(&self) -> watch::Receiver<TorrentStats> {
        self.stats.clone()
    }

    /// Try these peers for `entry` now, before all others, and say what becomes of each, in
    /// their order. They get no exemption from bans, limits or the network settings. The
    /// caller has to leave private torrents alone. `None` when the torrent is stopping.
    pub async fn add_peers_by_hand(
        &self,
        entry: EntryKey,
        peers: impl IntoIterator<Item = impl Into<PeerAddr>>,
    ) -> Option<Vec<ByHand>> {
        let peers = peers.into_iter().map(Into::into).collect();
        let (reply, rx) = oneshot::channel();
        let command = Command::AddByHand {
            entry,
            peers,
            reply,
        };
        self.tx.send(ActorMsg::Command(command)).await.ok()?;
        rx.await.ok()
    }

    pub async fn add_peers(&self, peers: impl IntoIterator<Item = impl Into<PeerAddr>>) {
        let peers = peers.into_iter().map(Into::into).collect();
        let _ = self
            .tx
            .send(ActorMsg::Command(Command::AddPeers(peers)))
            .await;
    }

    pub async fn pause(&self) {
        let _ = self.tx.send(ActorMsg::Command(Command::Pause)).await;
    }

    /// Verify every piece on disk again. The torrent shows as checking meanwhile, and
    /// carries on (or stays paused) with what is found.
    pub async fn recheck(&self) {
        let _ = self.tx.send(ActorMsg::Command(Command::Recheck)).await;
    }

    pub async fn resume(&self) {
        let _ = self.tx.send(ActorMsg::Command(Command::Resume)).await;
    }

    /// The pieces downloaded and verified so far.
    pub async fn have(&self) -> Option<Bitfield> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorMsg::Command(Command::Have(tx)))
            .await
            .ok()?;
        rx.await.ok()
    }

    /// Where every piece stands. `None` while its files are being checked.
    pub async fn piece_map(&self) -> Option<PieceMap> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorMsg::Command(Command::PieceMap(tx)))
            .await
            .ok()?;
        rx.await.ok()
    }

    /// The status of each tracker, of every entry.
    pub async fn trackers(&self) -> Vec<TrackerStatus> {
        self.trackers_of(None).await
    }

    /// The status of each tracker one entry announces to (or every entry's, with `None`).
    /// A URL an older running entry also lists shows that entry's status.
    pub async fn trackers_of(&self, entry: Option<EntryKey>) -> Vec<TrackerStatus> {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::Command(Command::Trackers(entry, tx)))
            .await
            .is_err()
        {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }

    /// Announce to an entry's trackers now, or as soon as each one allows (see
    /// [`AnnounceNow`]).
    pub async fn announce_now(&self, entry: EntryKey) -> Result<AnnounceNow, AnnounceRefused> {
        let (tx, rx) = oneshot::channel();
        self.command(Command::AnnounceNow(entry, tx)).await;
        rx.await.unwrap_or(Err(AnnounceRefused::NotRunning))
    }

    /// Add an entry (see [`EntryParams`]). An entry with a key already present is ignored.
    pub async fn add_entry(&self, entry: EntryParams) {
        self.command(Command::AddEntry(Box::new(entry))).await;
    }

    /// Remove an entry: its peers are disconnected and its trackers told `stopped`. The
    /// torrent keeps running for its other entries; without any, it stays idle.
    pub async fn remove_entry(&self, key: EntryKey) {
        self.command(Command::RemoveEntry(key)).await;
    }

    /// Pause one entry. The torrent runs while any entry does.
    pub async fn pause_entry(&self, key: EntryKey) {
        self.command(Command::PauseEntry(key)).await;
    }

    pub async fn resume_entry(&self, key: EntryKey) {
        self.command(Command::ResumeEntry(key)).await;
    }

    async fn command(&self, cmd: Command) {
        let _ = self.tx.send(ActorMsg::Command(cmd)).await;
    }

    /// Set a download priority per file: 0 skips the file, higher values are fetched first.
    /// A piece shared by several files takes the highest priority among them.
    pub async fn set_file_priorities(&self, priorities: Vec<u8>) {
        self.set_files_wanted(priorities, FilePieces::new()).await;
    }

    /// The same, but of the files in `pieces` only the pieces there are downloaded. Such a file
    /// is in the save path as any wanted one, with gaps, and never completes. The torrent does
    /// once it has every piece it wants.
    pub async fn set_files_wanted(&self, priorities: Vec<u8>, pieces: FilePieces) {
        self.command(Command::FilePriorities(priorities, pieces))
            .await;
    }

    /// Prefer downloading files in this order (first first): among pieces of the same
    /// priority, the first unfinished file's go first. A preference, not a rule: peers
    /// without those pieces still supply later files. `None` turns it off.
    pub async fn set_file_order(&self, order: Option<Vec<usize>>) {
        self.command(Command::FileOrder(order)).await;
    }

    /// Read file `file` while it downloads, needing byte `from` next: its pieces come in
    /// read order (its start and end first, for a player's header and index), and the
    /// piece the reader waits for is finished first. Call again with a new `from` when
    /// the reader seeks. `None` stops.
    pub async fn set_stream(&self, file: usize, from: Option<u64>) {
        self.command(Command::Stream(file, from)).await;
    }

    /// Fetch each wanted file's first and last piece before the rest of its priority, so
    /// files can be previewed before they complete.
    pub async fn set_first_last(&self, on: bool) {
        self.command(Command::FirstLast(on)).await;
    }

    /// Super-seeding (BEP 16), for the first seed of a new torrent: once it has every
    /// piece, peers are shown one or two pieces at a time instead of everything, each one
    /// they lack and the rarest, and get another once they have one they were shown. Fewer
    /// bytes leave this seed before the swarm holds a full copy.
    /// It applies to peers that connect afterwards; turning it off shows every peer
    /// everything.
    pub async fn set_super_seed(&self, on: bool) {
        self.command(Command::SuperSeed(on)).await;
    }

    /// Ask nobody for data until told otherwise: no requests to peers or web seeds, and
    /// offered pieces aren't taken. What was asked for before still arrives. The torrent
    /// stays connected, announces, and uploads what it has.
    pub async fn hold_downloads(&self, on: bool) {
        self.command(Command::HoldDownloads(on)).await;
    }

    /// Move file `file` out of the save directory to `to` and keep seeding it from there
    /// (see `Storage::relocate`). The file must be in the save directory, and nothing
    /// may exist at `to`.
    pub async fn relocate_file(&self, file: usize, to: PathBuf) -> std::io::Result<()> {
        let storage = self.storage.clone();
        tokio::task::spawn_blocking(move || storage.relocate(file, &to))
            .await
            .map_err(std::io::Error::other)?
    }

    /// Give file `file` another name and keep using it (see `Storage::rename`): `save` is
    /// its path in the save directory (or where it was relocated), `held` its path in the
    /// held area.
    pub async fn rename_file(
        &self,
        file: usize,
        save: PathBuf,
        held: PathBuf,
    ) -> std::io::Result<()> {
        let storage = self.storage.clone();
        tokio::task::spawn_blocking(move || storage.rename(file, &save, &held))
            .await
            .map_err(std::io::Error::other)?
    }

    /// Where a file is, or would be, in the held area.
    pub fn held_path(&self, file: usize) -> Option<PathBuf> {
        self.storage.held_path(file)
    }

    /// Where each file is now: `None` for files kept only in the part store.
    pub fn file_paths(&self) -> Vec<Option<PathBuf>> {
        (0..self.storage.placements().len())
            .map(|f| self.storage.file_path(f))
            .collect()
    }

    /// Where each file's bytes are (for resume data). Waits for a move in progress.
    pub fn placements(&self) -> Vec<Placement> {
        self.storage.placements()
    }

    /// The files still linked to another torrent's copy (for resume data).
    pub fn linked(&self) -> Vec<usize> {
        self.storage
            .linked()
            .iter()
            .enumerate()
            .filter_map(|(i, &l)| l.then_some(i))
            .collect()
    }

    /// Mark files as shared with another torrent's copy (see [`Self::linked`]): writes that
    /// would change them give this torrent a private copy first.
    pub fn mark_linked(&self, files: &[usize]) {
        self.storage.mark_linked(files);
    }

    /// Replace file `file` on disk with no other I/O on it running (see
    /// `Storage::replace_file`). On success it is marked linked. Blocking: call it off the
    /// async runtime.
    pub fn replace_file(
        &self,
        file: usize,
        swap: &mut dyn FnMut(&std::path::Path) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.storage.replace_file(file, swap)
    }

    /// Change one entry's own limits.
    pub async fn set_limits(&self, entry: EntryKey, limits: TorrentLimits) {
        self.command(Command::SetLimits(entry, limits)).await;
    }

    /// Put an entry in a group (or none, with `None`). An unknown group name means no group.
    pub async fn set_group(&self, entry: EntryKey, group: Option<String>) {
        self.command(Command::SetGroup(entry, group)).await;
    }

    /// Put an entry in a space's limits (or none). An unknown name means none.
    pub async fn set_space(&self, entry: EntryKey, space: Option<String>) {
        self.command(Command::SetSpace(entry, space)).await;
    }

    /// Show the peers of an SSL torrent this certificate, or none. Without one that is good for
    /// the torrent now, an entry of an SSL torrent doesn't run (see
    /// [`EntryStats::certificate`]), and it goes on by itself once it has one. Connections made
    /// with another certificate close.
    pub async fn set_certificate(&self, entry: EntryKey, certificate: Option<PeerCertificate>) {
        self.command(Command::SetCertificate(entry, certificate.map(Box::new)))
            .await;
    }

    /// Move an entry to other networks. What it has open on those it leaves is closed.
    pub async fn set_via(&self, entry: EntryKey, via: Via) {
        self.command(Command::SetVia(entry, via)).await;
    }

    /// The torrent is on the ordinary network somewhere else: if the entry is
    /// [`Via::I2p`], make it [`Via::I2pApart`].
    pub async fn set_apart(&self, entry: EntryKey) {
        self.command(Command::SetApart(entry)).await;
    }

    /// Replace one entry's announce tiers. Trackers it keeps carry on where they were (no
    /// `stopped` and `started` again); trackers it drops are told `stopped`. A URL an older
    /// running entry lists is still announced by that entry only.
    pub async fn set_trackers(&self, entry: EntryKey, tiers: Vec<Vec<String>>) {
        self.command(Command::SetTrackers(entry, tiers)).await;
    }

    /// Choose what happens to files deselected from now on.
    pub async fn set_unwanted_policy(&self, policy: UnwantedPolicy) {
        let _ = self
            .tx
            .send(ActorMsg::Command(Command::SetUnwantedPolicy(policy)))
            .await;
    }

    /// Delete the held copies of these files (all held files when `None`). Their boundary
    /// bytes stay in the part store while wanted files need them.
    pub async fn release_held(&self, files: Option<Vec<usize>>) {
        let files = files.unwrap_or_else(|| {
            let p = self.storage.placements();
            (0..p.len()).filter(|&i| p[i] == Placement::Held).collect()
        });
        let _ = self
            .tx
            .send(ActorMsg::Command(Command::ReleaseHeld(files)))
            .await;
    }

    /// Offer a piece's bytes from elsewhere (another torrent with the same file). They are
    /// verified against this torrent's hash and written through its storage like a
    /// downloaded piece, so nothing unverified is ever written.
    pub async fn offer_piece(&self, piece: u32, data: Vec<u8>) -> Offered {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::Command(Command::OfferPiece(piece, data, tx)))
            .await
            .is_err()
        {
            return Offered::NotNeeded;
        }
        rx.await.unwrap_or(Offered::NotNeeded)
    }

    /// Replace file `file` with another file's bytes (see [`Storage::adopt`]), then
    /// re-hash the pieces touching it. Refused while any of those pieces is had or in
    /// progress: the file may hold verified bytes, or a write may be on its way.
    pub async fn adopt_file(
        &self,
        file: usize,
        from: PathBuf,
        mode: AdoptMode,
    ) -> Result<Adoption, AdoptRefused> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorMsg::Command(Command::AdoptFile(file, from, mode, tx)))
            .await
            .map_err(|_| AdoptRefused::InUse)?;
        rx.await.unwrap_or(Err(AdoptRefused::InUse))
    }

    /// Mark files whose bytes came from the content library. A piece straddling one of
    /// them and a file still to download (a bookend) takes the blocks lying wholly in the
    /// library's file from disk, and only the rest is downloaded. If the piece then fails,
    /// it is downloaded again entirely from peers.
    pub async fn set_reused(&self, files: Vec<usize>) {
        self.command(Command::SetReused(files)).await;
    }

    /// Delete the torrent's held copies and part store, and with `save_files` its downloaded
    /// files too, but not those it names. Call it after [`TorrentHandle::shutdown`].
    pub async fn delete_data(&self, save_files: Option<HashSet<usize>>) -> std::io::Result<()> {
        let storage = self.storage.clone();
        tokio::task::spawn_blocking(move || storage.delete(save_files.as_ref()))
            .await
            .map_err(std::io::Error::other)?
    }

    /// The connected peers.
    pub async fn peers(&self) -> Vec<PeerInfo> {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::Command(Command::Peers(tx)))
            .await
            .is_err()
        {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }

    /// Stop the torrent: it drops its peers at once, finishes the piece writes under
    /// way, saves the pieces it had started (the next start picks them up), and flushes.
    /// Returns the pieces it had, for resume data; `None` while it was checking, or if
    /// the flush failed.
    pub async fn shutdown(&self) -> Option<Bitfield> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorMsg::Command(Command::Shutdown(tx)))
            .await
            .ok()?;
        rx.await.ok().flatten()
    }

    /// Stop a copy of one of its files to another volume that is under way, and start no
    /// more: the torrent is about to stop. The file stays where it was.
    pub fn stop_moves(&self) {
        self.storage.stop_moves();
    }

    /// The pieces had, after flushing everything written so far, so that resume data
    /// never records a piece a power cut could still lose. `None` while checking, or if
    /// the flush fails.
    pub async fn have_flushed(&self) -> Option<Bitfield> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(ActorMsg::Command(Command::HaveFlushed(tx)))
            .await
            .ok()?;
        rx.await.ok()
    }

    /// Wait until every wanted piece is downloaded and verified.
    pub async fn wait_finished(&self) -> TorrentStats {
        let mut rx = self.stats.clone();
        let stats = rx
            .wait_for(|s| s.state == TorrentState::Seeding)
            .await
            .map(|s| s.clone());
        stats.unwrap_or_else(|_| self.stats())
    }
}

/// Where a connection is, and who we are there.
struct On {
    uplink: Arc<Uplink>,
    our_id: PeerId,
}

/// Our view of one connection. The four choke/interest flags are the protocol's own state.
#[allow(clippy::struct_excessive_bools)]
struct Peer {
    addr: PeerAddr,
    outbound: bool,
    /// Dialed for a holepunch, which only uTP gets through.
    holepunched: bool,
    /// Moved here from uTP, or tried to: it isn't moved again.
    moved: bool,
    /// Compares TCP with what uTP did before the move.
    trial: Option<to_tcp::Trial>,
    /// The entry this connection belongs to.
    entry: EntryKey,
    on: On,
    /// The task that runs it.
    task: Option<tokio::task::AbortHandle>,
    tx: Option<mpsc::UnboundedSender<PeerCmd>>,
    peer_id: Option<PeerId>,
    fast: bool,
    /// The peer set the v2 bit in its handshake, so it can answer hash requests.
    v2: bool,
    extensions: Option<ExtensionHandshake>,
    /// Addresses we last told this peer about by PEX.
    pex_sent: HashSet<PeerAddr>,
    /// The transport and encryption, once connected.
    link: peer::Link,
    /// Watches a uTP download that could move to TCP, until it says so once.
    watch: Option<Box<held_back::Watch>>,
    has: Bitfield,
    is_seed: bool,
    /// The peer said it downloads nothing more (BEP 21 `upload_only`).
    upload_only: bool,
    /// How many pieces the peer has that we still want.
    wanted: u32,
    am_choking: bool,
    am_interested: bool,
    peer_choking: bool,
    peer_interested: bool,
    /// Our outstanding requests to the peer. A set: a fast peer has hundreds, and each
    /// block that arrives is looked up.
    requests: HashSet<BlockRef>,
    /// The `reqq` we told the peer: the most requests it may have with us at once. Queued
    /// requests cost a few bytes each: they are read from disk only as the peer's send
    /// budget allows (see [`send_budget`]).
    our_reqq: u32,
    /// The peer's requests we took and haven't started reading, oldest first.
    upload_queue: VecDeque<BlockRef>,
    /// Blocks being read for the peer, and their bytes.
    reading: usize,
    reading_bytes: u64,
    /// Piece bytes handed to the connection and not yet written to the socket.
    unsent: u64,
    /// Requests the peer cancelled while their read was in flight: not sent when it ends.
    cancelled: HashSet<BlockRef>,
    downloaded: u64,
    uploaded: u64,
    rate_down: u64,
    rate_up: u64,
    last_down: u64,
    last_up: u64,
    optimistic: bool,
    /// Super-seeding: the pieces this peer was shown and hasn't had yet (see
    /// [`SUPERSEED_OFFERS`]).
    offered: Vec<u32>,
    /// Super-seeding: every piece this peer was ever shown, so none is shown twice.
    shown: HashSet<u32>,
    /// Units of the session's and group's connection counters, held while connected.
    slots: Vec<Slot>,
    /// A half-open unit, held until the handshake completes.
    half_open: Option<Slot>,
    /// The connection task's buffers, once connected.
    buffers: Option<Arc<peer::Buffers>>,
    /// Units of the session's and space's established counters, held from the handshake on.
    established: Vec<Slot>,
}

impl Peer {
    fn new(
        addr: PeerAddr,
        entry: EntryKey,
        on: On,
        pieces: u32,
        outbound: bool,
        slots: Vec<Slot>,
    ) -> Self {
        Self {
            addr,
            outbound,
            holepunched: false,
            moved: false,
            trial: None,
            entry,
            on,
            task: None,
            tx: None,
            peer_id: None,
            fast: false,
            v2: false,
            extensions: None,
            pex_sent: HashSet::new(),
            link: peer::Link::default(),
            watch: None,
            has: Bitfield::new(pieces),
            is_seed: false,
            upload_only: false,
            wanted: 0,
            am_choking: true,
            am_interested: false,
            peer_choking: true,
            peer_interested: false,
            requests: HashSet::new(),
            our_reqq: OUR_REQQ,
            upload_queue: VecDeque::new(),
            reading: 0,
            reading_bytes: 0,
            unsent: 0,
            cancelled: HashSet::new(),
            downloaded: 0,
            uploaded: 0,
            rate_down: 0,
            rate_up: 0,
            last_down: 0,
            last_up: 0,
            optimistic: false,
            offered: Vec::new(),
            shown: HashSet::new(),
            slots,
            half_open: None,
            buffers: None,
            established: Vec::new(),
        }
    }

    /// Heap bytes this connection holds: our state for it and its task's buffers.
    fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        let extensions = self.extensions.as_ref().map_or(0, |e| {
            heap::btree_map(&e.extensions)
                + e.extensions.keys().map(heap::string).sum::<u64>()
                + e.client.as_ref().map_or(0, heap::string)
        });
        heap::set(&self.pex_sent)
            + extensions
            + self.has.heap_bytes()
            + heap::set(&self.requests)
            + heap::deque(&self.upload_queue)
            + heap::set(&self.cancelled)
            + heap::vec(&self.offered)
            + heap::set(&self.shown)
            + self
                .watch
                .as_ref()
                .map_or(0, |w| size_of_val::<held_back::Watch>(w) as u64)
            + self.buffers.as_ref().map_or(0, |b| b.bytes())
    }

    fn send(&self, m: Message) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(PeerCmd::Send(m));
        }
    }

    fn close(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(PeerCmd::Close);
        }
    }
}

/// An entry's running state (see [`EntryParams`]).
struct Entry {
    key: EntryKey,
    /// It doesn't run: it wasn't asked to, or can't meet its peers now.
    paused: bool,
    asked_to_run: bool,
    /// How it meets its peers.
    access: Access,
    /// Every announce URL the entry lists, to tell which an older entry covers.
    urls: HashSet<String>,
    voices: Voices,
    /// Where the peers that WebSocket trackers introduce go. `None` without such trackers.
    post: Option<Post>,
    /// The space it is in, whose network interfaces it uses, and the networks it is on.
    tenant: Arc<Tenant>,
    /// What that uses, when the entry last looked.
    route: Arc<Route>,
    /// What went over each uplink, by its id.
    over: Vec<(u32, Totals)>,
    throttle: Arc<Throttle>,
    limits: TorrentLimits,
    downloaded: u64,
    uploaded: u64,
    last_downloaded: u64,
    last_uploaded: u64,
}

impl Entry {
    fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        heap::set(&self.urls)
            + self.urls.iter().map(heap::string).sum::<u64>()
            + self.voices.heap_bytes()
            + heap::vec(&self.over)
    }

    fn new(params: EntryParams, torrent: &Torrent, keys: &[Sha1Hash], shared: &Shared) -> Self {
        let trackers = params.trackers.unwrap_or_else(|| torrent.trackers.clone());
        let tenant = Tenant::new(params.space.as_deref(), params.via);
        let route = tenant.route(&shared.routes()).clone();
        let access = Access::of(&torrent.info, params.certificate.as_ref());
        Self {
            tenant,
            key: params.key,
            paused: params.paused || access.problem(SystemTime::now()).is_some(),
            asked_to_run: !params.paused,
            access,
            urls: trackers.iter().flatten().cloned().collect(),
            voices: Voices::new(
                trackers,
                keys.to_vec(),
                torrent.info.private,
                torrent.info.ssl_cert.is_some(),
                &route,
                Instant::now(),
            ),
            post: None,
            route,
            over: Vec::new(),
            throttle: Arc::new(Throttle::new(
                shared.download.clone(),
                shared.upload.clone(),
                params.space.as_deref().and_then(|s| shared.space(s)),
                params.group.as_deref().and_then(|g| shared.group(g)),
                params.limits,
            )),
            limits: params.limits,
            downloaded: 0,
            uploaded: 0,
            last_downloaded: 0,
            last_uploaded: 0,
        }
    }

    /// Run from now on, or as soon as it can meet its peers.
    fn resume(&mut self) {
        self.asked_to_run = true;
        self.paused = self.access.problem(SystemTime::now()).is_some();
    }

    /// What a voice reports: everything for the account's, else what went over its uplink.
    fn totals(&self) -> impl Fn(VoiceId) -> Totals + use<> {
        // The account's trackers don't hear of an overlay, nor of what went over it.
        let mut all = Totals {
            uploaded: self.uploaded,
            downloaded: self.downloaded,
        };
        for (_, t) in self.over.iter().filter(|(u, _)| is_overlay(*u)) {
            all.uploaded -= t.uploaded;
            all.downloaded -= t.downloaded;
        }
        let over = self.over.clone();
        move |voice| match voice {
            None => all,
            Some(id) => over
                .iter()
                .find(|(u, _)| *u == id)
                .map_or(Totals::default(), |(_, t)| *t),
        }
    }

    /// Count bytes that went over `uplink`.
    fn count(&mut self, uplink: u32, downloaded: u64, uploaded: u64) {
        self.downloaded += downloaded;
        self.uploaded += uploaded;
        let at = self.over.iter().position(|(u, _)| *u == uplink);
        let at = at.unwrap_or_else(|| {
            self.over.push((uplink, Totals::default()));
            self.over.len() - 1
        });
        let t = &mut self.over[at].1;
        t.downloaded += downloaded;
        t.uploaded += uploaded;
        if let Some(space) = self.throttle.space() {
            space.count(downloaded, uploaded);
        }
    }
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent per-torrent switches"
)]
pub(crate) struct TorrentActor {
    info_hashes: InfoHashes,
    short_hash: Sha1Hash,
    torrent: Arc<Torrent>,
    layout: Layout,
    hashes: Arc<PieceHashes>,
    storage: Arc<dyn Storage>,
    picker: Option<Picker>,
    shared: Arc<Shared>,
    rx: mpsc::Receiver<ActorMsg>,
    tx: mpsc::Sender<ActorMsg>,
    peer_tx: peer::EventTx,
    peer_rx: mpsc::Receiver<(PeerKey, PeerEvent)>,
    peers: HashMap<PeerKey, Peer>,
    buffers: HashMap<u32, Vec<u8>>,
    /// Addresses to dial, with the entry whose tracker named them (`None`: found by DHT,
    /// PEX or LSD, so the oldest running entry's).
    candidates: VecDeque<(PeerAddr, Option<EntryKey>)>,
    /// Who wants to know how dialing a peer added by hand ends.
    by_hand: HashMap<PeerAddr, oneshot::Sender<Result<(), Text>>>,
    /// The peer that moves from uTP to TCP now.
    to_tcp: Option<to_tcp::Move>,
    /// How moving to TCP went, so that each address is tried once.
    tcp_tries: HashMap<PeerAddr, to_tcp::Outcome>,
    /// What PEX said about candidates' uTP support, until they are dialed.
    utp_hints: HashMap<SocketAddr, peer::UtpHint>,
    /// Candidates to dial on one uplink, by its id: a holepunch works only from the address the
    /// other end was told.
    dial_on: HashMap<SocketAddr, u32>,
    /// Holepunch-capable candidates (PEX flag `0x08`) and the peer that told us of each,
    /// which can introduce us if dialing fails (BEP 55).
    introducers: HashMap<SocketAddr, PeerKey>,
    /// Addresses we asked an introducer for, so each is asked once.
    punched: HashSet<SocketAddr>,
    /// Candidates we shouldn't dial before the given time.
    retry_at: HashMap<PeerAddr, Instant>,
    /// Changes when some space uses other network interfaces, or an interface changes.
    routes: watch::Receiver<Option<Arc<Routes>>>,
    /// The spaces of the entries that run, for the session to know where it may be found.
    claims: Claims,
    /// Addresses of seeds, and of peers that wanted nothing more when we had finished. They
    /// aren't dialled while we have everything we want.
    seed_addrs: HashSet<PeerAddr>,
    known: HashSet<PeerAddr>,
    stats: watch::Sender<TorrentStats>,
    checked: watch::Sender<Option<Bitfield>>,
    /// Oldest first. The torrent runs while any of them does.
    entries: Vec<Entry>,
    /// The wire info-hashes the torrent is announced under.
    keys: Vec<Sha1Hash>,
    error: Option<Text>,
    downloaded: u64,
    uploaded: u64,
    last_downloaded: u64,
    last_uploaded: u64,
    ticks: u32,
    max_message: u32,
    file_priorities: Option<Vec<u8>>,
    file_pieces: FilePieces,
    file_order: Option<Vec<usize>>,
    streams: Vec<(usize, u64)>,
    /// Who reads its files right now.
    readers: Vec<readers::Reader>,
    first_last: bool,
    super_seed: bool,
    /// Asking for no data (see [`TorrentHandle::hold_downloads`]).
    holding: bool,
    /// See [`AddTorrent::reserve_space`].
    reserve_space: bool,
    space: SpaceState,
    /// Every file that downloads now had its turn at being reserved.
    space_settled: bool,
    /// Counts the times that had to begin anew: other files are wanted, or a check ran.
    space_round: u32,
    /// Reserving, on a disk thread.
    reserving: bool,
    /// Not before then, after there was no room.
    reserve_at: Option<Instant>,
    unwanted: UnwantedPolicy,
    /// Files whose placement change is in flight.
    moving: HashSet<usize>,
    /// Bytes this torrent has counted against the session's memory budget. Only the actor
    /// writes it; the handles read it.
    memory_held: Arc<AtomicU64>,
    /// What it holds on the heap besides pieces and metadata (see [`Self::sync_heap`]).
    heap: Arc<HeapCounters>,
    /// Pieces verified and being written.
    writing: usize,
    /// Set by a shutdown, which finishes once the writes under way are done.
    stopping: Option<oneshot::Sender<Option<Bitfield>>>,
    /// Where the pieces started at a stop are kept (see [`crate::partial`]).
    started_path: std::path::PathBuf,
    /// Who sent each block of each piece in progress.
    block_from: HashMap<u32, Vec<Option<PeerHost>>>,
    reputation: Reputation,
    /// Piece layers still to fetch, by `pieces root`.
    layer_fetches: HashMap<Sha256Hash, LayerFetch>,
    webseeds: HashMap<PeerKey, WebSeed>,
    /// Which web seed supplied each piece being verified.
    webseed_pieces: HashMap<u32, PeerKey>,
    webseed_tx: mpsc::Sender<Box<WebSeedEvent>>,
    webseed_rx: mpsc::Receiver<Box<WebSeedEvent>>,
    /// Whether the download was already finished; finishing sends `completed` once.
    finished: bool,
    /// What peers were last told of our `upload_only` (BEP 21: nothing left we want).
    told_upload_only: bool,
    /// Pieces handed over by `offer_piece`, being hashed and written.
    offered: HashSet<u32>,
    /// Pieces held back while a file they touch is being adopted.
    adopting: HashSet<u32>,
    /// Files whose bytes came from the content library.
    reused: Vec<bool>,
    /// Bookend pieces (see [`TorrentHandle::set_reused`]) and their blocks lying wholly in
    /// reused files.
    bookends: Vec<(u32, Vec<u32>)>,
    /// The pieces of `bookends`.
    bookend_pieces: HashSet<u32>,
    /// Bookend pieces whose blocks are being read from disk.
    prefilling: HashSet<u32>,
    /// Bookend pieces started with blocks from disk, and how many bytes those were.
    prefilled: HashMap<u32, u32>,
    /// Bookend pieces that failed once: downloaded whole from now on.
    no_prefill: HashSet<u32>,
    /// A recheck asked for while files were moving or pieces were being taken in; it
    /// starts once they are done.
    recheck_pending: bool,
    /// Keeps the info dictionary in memory while its hashes are needed all the time (see
    /// [`Self::sync_info`]).
    info_kept: Option<Keep>,
    /// When a peer last asked for the info dictionary.
    info_asked: Option<Instant>,
    /// Requests for pieces of the info dictionary, waiting for it to be read. Not empty only
    /// while a read is under way.
    info_wanted: Vec<(PeerKey, u32)>,
    /// What to flush, for [`spawn_flusher`].
    flusher: mpsc::UnboundedSender<Flush>,
}

/// What [`spawn_flusher`] is asked to flush.
#[derive(Debug)]
enum Flush {
    /// Files just completed.
    Files(Vec<usize>),
    /// Everything written: the download finished.
    All,
}

/// Flushes completed files to disk off the torrent's task, in the order they completed,
/// and sends each one's [`FileEvent`] once it is flushed, so nobody moves a file whose
/// bytes are only in the OS's cache. On the torrent's task, each flush stalled every
/// peer of the torrent, and a finished download took seconds to say so. Ends when the
/// torrent drops its sender.
fn spawn_flusher(
    storage: Arc<dyn Storage>,
    events: tokio::sync::broadcast::Sender<FileEvent>,
    torrent: InfoHashes,
) -> mpsc::UnboundedSender<Flush> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Flush>();
    tokio::spawn(async move {
        while let Some(first) = rx.recv().await {
            let mut files = Vec::new();
            let mut all = false;
            // What was asked for during the last flush goes in this one.
            let mut next = Some(first);
            while let Some(flush) = next {
                match flush {
                    Flush::Files(more) => files.extend(more),
                    Flush::All => all = true,
                }
                next = rx.try_recv().ok();
            }
            let storage = storage.clone();
            let these = files.clone();
            let flushed = tokio::task::spawn_blocking(move || {
                if all {
                    storage.sync()
                } else {
                    storage.sync_files(&these)
                }
            });
            match flushed.await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(error = %e, "could not flush the download"),
                Err(e) => tracing::warn!(error = %e, "flushing the download failed"),
            }
            for file in files {
                let _ = events.send(FileEvent { torrent, file });
            }
        }
    });
    tx
}

impl TorrentActor {
    pub(crate) fn spawn(
        params: AddTorrent,
        shared: Arc<Shared>,
        claims: Claims,
    ) -> (TorrentHandle, Vec<Sha1Hash>) {
        let torrent = params.torrent.clone();
        let info = &torrent.info;
        let info_hashes = info.info_hashes();
        let layout = Layout::from_info(info);
        let relative: Vec<Vec<String>> = params
            .file_paths
            .clone()
            .filter(|p| p.len() == info.files.len())
            .unwrap_or_else(|| info.files.iter().map(|f| f.path.clone()).collect());
        let id = info_hashes.id_string();
        let internal = params.save_path.join(".apitorrent");
        let paths = StoragePaths {
            save: params.save_path.clone(),
            held: params
                .held_path
                .clone()
                .unwrap_or_else(|| internal.join("held").join(&id)),
            parts: params
                .parts_path
                .clone()
                .unwrap_or_else(|| internal.join(format!("{id}.parts"))),
        };
        let placements = params.placements.clone().unwrap_or_else(|| {
            (0..info.files.len())
                .map(|i| match &params.file_priorities {
                    Some(p) if p.get(i) == Some(&0) => Placement::Parts,
                    _ => Placement::Save,
                })
                .collect()
        });
        let mut file_storage = FileStorage::new(
            &paths,
            layout.clone(),
            &relative,
            Some(&placements),
            shared.open_files.clone(),
        );
        file_storage.set_linked(&params.linked);
        file_storage.set_reserves(params.reserve_space);
        let folder = relative.first().filter(|p| p.len() > 1);
        file_storage.set_foreign_parts(ForeignParts::of(
            &params.save_path,
            folder.map(|p| p[0].as_str()),
            &info_hashes,
            &layout,
        ));
        if let Some(locations) = &params.file_locations {
            file_storage.set_locations(locations);
        }
        let storage: Arc<dyn Storage> = Arc::new(file_storage);
        let hashes = Arc::new(PieceHashes::new(&torrent));
        let (tx, rx) = mpsc::channel(1024);
        let (peer_tx, peer_rx) = mpsc::channel(4096);
        let initial = TorrentStats {
            state: if params.have.is_some() && !params.check_missing {
                TorrentState::Downloading
            } else {
                TorrentState::Checking
            },
            pieces_have: 0,
            pieces_total: layout.piece_count(),
            wanted_total: layout.piece_count(),
            wanted_have: 0,
            finished: false,
            downloaded: 0,
            uploaded: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            error: None,
            space: SpaceState::None,
            entries: Vec::new(),
        };
        let (stats_tx, stats_rx) = watch::channel(initial);
        let (checked_tx, checked_rx) = watch::channel(None);
        let keys = announce_hashes(&info_hashes);
        let max_message = Decoder::max_len_for(u64::from(layout.piece_count()));
        let (webseed_tx, webseed_rx) = mpsc::channel(64);
        let mut entries: Vec<Entry> = Vec::new();
        for e in std::iter::once(params.first_entry()).chain(params.more_entries.clone()) {
            if entries.iter().all(|x| x.key != e.key) {
                entries.push(Entry::new(e, &torrent, &keys, &shared));
            }
        }
        let flusher = spawn_flusher(storage.clone(), shared.files.clone(), info_hashes);
        let memory = Arc::new(AtomicU64::new(0));
        let heap = Arc::new(HeapCounters::default());
        let mut actor = TorrentActor {
            info_hashes,
            short_hash: info_hashes.primary_short(),
            torrent: torrent.clone(),
            layout,
            hashes,
            storage,
            picker: None,
            routes: shared.routes.subscribe(),
            claims,
            shared,
            rx,
            tx: tx.clone(),
            peer_tx,
            peer_rx,
            peers: HashMap::new(),
            buffers: HashMap::new(),
            candidates: VecDeque::new(),
            by_hand: HashMap::new(),
            to_tcp: None,
            tcp_tries: HashMap::new(),
            utp_hints: HashMap::new(),
            dial_on: HashMap::new(),
            introducers: HashMap::new(),
            punched: HashSet::new(),
            retry_at: HashMap::new(),
            seed_addrs: HashSet::new(),
            known: HashSet::new(),
            stats: stats_tx,
            checked: checked_tx,
            entries,
            keys: keys.clone(),
            error: None,
            downloaded: 0,
            uploaded: 0,
            last_downloaded: 0,
            last_uploaded: 0,
            ticks: 0,
            max_message,
            file_priorities: params.file_priorities,
            file_pieces: params.file_pieces,
            file_order: params.file_order,
            streams: params.streams,
            readers: Vec::new(),
            first_last: params.first_last,
            super_seed: params.super_seed,
            holding: params.hold_downloads,
            reserve_space: params.reserve_space,
            space: SpaceState::None,
            space_settled: false,
            space_round: 0,
            reserving: false,
            reserve_at: None,
            unwanted: params.unwanted,
            moving: HashSet::new(),
            memory_held: memory.clone(),
            heap: heap.clone(),
            writing: 0,
            stopping: None,
            started_path: partial::path_for(&paths.parts),
            block_from: HashMap::new(),
            reputation: Reputation::default(),
            layer_fetches: HashMap::new(),
            webseeds: HashMap::new(),
            webseed_pieces: HashMap::new(),
            webseed_tx,
            webseed_rx,
            finished: false,
            told_upload_only: false,
            offered: HashSet::new(),
            adopting: HashSet::new(),
            reused: {
                let mut r = vec![false; info.files.len()];
                for &f in &params.reused {
                    if let Some(x) = r.get_mut(f) {
                        *x = true;
                    }
                }
                r
            },
            bookends: Vec::new(),
            bookend_pieces: HashSet::new(),
            prefilling: HashSet::new(),
            prefilled: HashMap::new(),
            no_prefill: HashSet::new(),
            recheck_pending: false,
            // Until the first tick knows better.
            info_kept: Some(torrent.info.keep()),
            info_asked: None,
            info_wanted: Vec::new(),
            flusher,
        };
        actor.set_bookends();
        actor.claim();
        actor.add_candidates(params.peers, None);
        if let Some(carried) = params
            .tracker_session
            .as_ref()
            .and_then(TrackerSession::take)
        {
            actor.carry_on(params.entry, carried);
        }
        match params.have {
            Some(have) => {
                let claimed = have.clone();
                let have = validate_resume(actor.storage.as_ref(), &actor.layout, have);
                let shared = lost_shared(actor.storage.as_ref(), &actor.layout, &claimed, &have);
                if params.check_missing && !have.is_full() {
                    actor.check_files(Some(have), None);
                } else if !shared.is_empty() {
                    actor.check_files(Some(have), Some(shared));
                    actor.publish_stats();
                } else {
                    actor.start(have);
                    actor.load_started();
                    actor.publish_stats();
                }
            }
            None => actor.check_files(None, None),
        }
        let storage = actor.storage.clone();
        tokio::spawn(Box::new(actor).run());
        (
            TorrentHandle {
                info_hashes,
                tx,
                stats: stats_rx,
                checked: checked_rx,
                storage,
                memory,
                heap,
            },
            keys,
        )
    }

    /// Check every piece on disk, or only those in `pieces`, except those `known` to be
    /// there.
    fn check_files(&self, known: Option<Bitfield>, pieces: Option<Vec<u32>>) {
        let storage = self.storage.clone();
        let hashes = self.hashes.clone();
        let layout = self.layout.clone();
        let tx = self.tx.clone();
        let known = known.unwrap_or_else(|| Bitfield::new(layout.piece_count()));
        tokio::task::spawn_blocking(move || {
            let pieces = pieces.unwrap_or_else(|| (0..layout.piece_count()).collect());
            let have = check_existing(storage.as_ref(), &hashes, &layout, known, &pieces)
                .map_err(|e| text!("could not check the files"; e));
            let _ = tx.blocking_send(ActorMsg::Checked(have));
        });
    }

    /// Forget which pieces we have and verify them all again from disk. Connections close
    /// (peers were told about pieces we may turn out not to have) and reopen once the check
    /// is done; a paused torrent stays paused. Clears a disk error, like resuming.
    fn recheck(&mut self) {
        if self.picker.is_none() && self.error.is_none() {
            return; // Checking already.
        }
        if !self.moving.is_empty() || !self.offered.is_empty() || !self.adopting.is_empty() {
            self.recheck_pending = true;
            return;
        }
        self.recheck_pending = false;
        self.error = None;
        self.shutdown_peers();
        if let Err(e) = self.storage.sync() {
            tracing::warn!(error = %e, "could not flush before rechecking");
        }
        self.picker = None;
        self.buffers.clear();
        self.block_from.clear();
        self.webseed_pieces.clear();
        for ws in self.webseeds.values_mut() {
            ws.piece = None;
        }
        self.prefilling.clear();
        self.prefilled.clear();
        self.sync_memory();
        self.publish_stats();
        self.check_files(None, None);
    }

    /// The last of a stop, once no writes are under way: save the pieces started, flush,
    /// and answer with the pieces had.
    async fn finish_stop(&mut self) {
        let reply = self.stopping.take().expect("stopping");
        let started: Vec<Started> = self
            .picker
            .as_ref()
            .map(Picker::received_blocks)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(piece, blocks)| {
                let data = self.buffers.remove(&piece)?;
                Some(Started {
                    piece,
                    blocks,
                    data,
                })
            })
            .collect();
        let storage = self.storage.clone();
        let layout = self.layout.clone();
        let path = self.started_path.clone();
        let flushed = tokio::task::spawn_blocking(move || {
            if !started.is_empty()
                && let Err(e) = partial::save(&path, &layout, &started)
            {
                tracing::warn!(error = %e, "could not save the pieces started; they download again");
            }
            storage.sync()
        })
        .await
        .map_err(|e| std::io::Error::other(e.to_string()))
        .and_then(|r| r);
        let have = match flushed {
            Ok(()) => self.picker.as_ref().map(|p| p.have().clone()),
            Err(e) => {
                tracing::warn!(error = %e, "could not flush at the stop");
                None
            }
        };
        // Gone from the session before the reply, so the torrent can be added again (on
        // other files) as soon as shutdown returns.
        self.shared.unregister(&self.info_hashes);
        let _ = reply.send(have);
    }

    /// Read back the pieces started before the last stop, if any were saved.
    fn load_started(&self) {
        let path = self.started_path.clone();
        let layout = self.layout.clone();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let pieces = match partial::load(&path, &layout) {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "could not read the pieces started; they download again");
                    return;
                }
            };
            if pieces.is_empty() {
                return;
            }
            // Read once: if the torrent stops again, what is then in progress is saved.
            if let Err(e) = partial::remove(&path) {
                tracing::warn!(path = %path.display(), error = %e, "could not remove the pieces started");
            }
            let _ = tx.blocking_send(ActorMsg::StartedLoaded(pieces));
        });
    }

    fn on_started_loaded(&mut self, pieces: Vec<Started>) {
        let mut complete = Vec::new();
        let mut restored = 0usize;
        for p in pieces {
            if self.busy_elsewhere(p.piece) {
                continue;
            }
            let Some(picker) = self.picker.as_mut() else {
                return; // Rechecking since: they download again.
            };
            if !picker.is_wanted(p.piece) || picker.in_progress(p.piece) {
                continue;
            }
            restored += 1;
            if picker.prefill(p.piece, &p.blocks) {
                complete.push((p.piece, p.data));
            } else {
                self.buffers.insert(p.piece, p.data);
            }
        }
        tracing::debug!(
            torrent = %self.info_hashes.id_string(),
            pieces = restored,
            "picked up the pieces started before the stop"
        );
        for (piece, data) in complete {
            self.verify_and_write(piece, data, false);
        }
        self.sync_memory();
        self.fill_all();
    }

    /// Forget a storage error, as resuming does. A check that failed runs again.
    fn clear_error(&mut self) {
        if self.error.take().is_some() && self.picker.is_none() {
            self.check_files(None, None);
            self.publish_stats();
        }
    }

    /// Start a recheck that waited for moves or offered pieces, once none are left.
    fn recheck_if_pending(&mut self) {
        if self.recheck_pending {
            self.recheck();
        }
    }

    fn start(&mut self, have: Bitfield) {
        self.checked.send_replace(Some(have.clone()));
        let seed = rand::random();
        let mut picker = Picker::new(self.layout.clone(), have, seed);
        self.plan_layer_fetches();
        if let Some(prios) = self.effective_priorities() {
            picker.set_priorities(&prios);
        }
        picker.set_file_order(self.file_order.clone());
        picker.set_first_last(self.first_last);
        for &(file, from) in &self.streams {
            picker.set_stream(file, Some(from));
        }
        self.picker = Some(picker);
        self.unsettle_space();
        self.apply_holds();
        self.finished = self.picker.as_ref().is_some_and(Picker::is_finished);
        self.start_webseeds();
        if let Err(e) = self.storage.create_empty_files() {
            tracing::warn!(error = %e, "could not create empty files");
        }
    }

    fn set_file_priorities(&mut self, prios: &[u8], pieces: FilePieces) {
        if prios.len() != self.layout.files().len() {
            tracing::warn!(
                given = prios.len(),
                files = self.layout.files().len(),
                "ignoring file priorities of the wrong length"
            );
            return;
        }
        self.file_priorities = Some(prios.to_vec());
        self.file_pieces = pieces;
        self.unsettle_space();
        self.place_files();
        self.refresh_priorities();
        // Newly wanted pieces may need the seeds we let go once we had everything.
        if self.picker.as_ref().is_some_and(|p| !p.is_finished()) {
            for addr in &self.seed_addrs {
                self.retry_at.remove(addr);
            }
        }
        self.connect_more();
    }

    /// Piece priorities from the file priorities. `None` when everything is at the default.
    fn effective_priorities(&self) -> Option<Vec<u8>> {
        self.file_priorities
            .as_ref()
            .map(|p| piece_priorities(&self.layout, p, &self.file_pieces))
    }

    /// Hold back pieces that can't be verified yet (their piece layer hasn't arrived), and
    /// release the ones that now can.
    fn apply_holds(&mut self) {
        let held: Vec<bool> = (0..self.layout.piece_count())
            .map(|p| self.held(p))
            .collect();
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        for (piece, held) in (0..).zip(held) {
            picker.set_held(piece, held);
        }
    }

    /// Whether the picker must leave `piece` alone: its hash isn't here yet, it is being
    /// offered or adopted, or it is a bookend waiting for its library blocks.
    fn held(&self, piece: u32) -> bool {
        !self.hashes.can_verify(piece)
            || self.offered.contains(&piece)
            || self.adopting.contains(&piece)
            || (self.bookend_pieces.contains(&piece) && !self.no_prefill.contains(&piece))
    }

    fn refresh_hold(&mut self, piece: u32) {
        let held = self.held(piece);
        if let Some(picker) = self.picker.as_mut() {
            picker.set_held(piece, held);
        }
    }

    /// Push the effective priorities into the picker and update every peer's interest.
    fn refresh_priorities(&mut self) {
        let prios = self.effective_priorities();
        if let Some(prios) = prios
            && let Some(picker) = self.picker.as_mut()
        {
            picker.set_priorities(&prios);
        }
        self.apply_holds();
        if let Some(picker) = self.picker.as_mut() {
            for peer in self.peers.values_mut() {
                peer.wanted = u32::try_from(
                    peer.has
                        .iter_ones()
                        .filter(|&p| picker.is_wanted(p))
                        .count(),
                )
                .expect("fits");
            }
            let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
            for key in keys {
                self.update_interest(key);
            }
            self.publish_stats();
        }
    }

    // ----- web seeds (BEP 19) ------------------------------------------------------------

    fn start_webseeds(&mut self) {
        if self.torrent.web_seeds.is_empty() || !self.webseeds.is_empty() {
            return;
        }
        let info = &self.torrent.info;
        let shape = Arc::new(WebSeedTorrent {
            layout: self.layout.clone(),
            // URLs name the server's files as the torrent does, not our sanitised names.
            paths: info
                .paths(apitorrent_metainfo::sanitize::Naming::Verbatim)
                .unwrap_or_else(|_| info.files.iter().map(|f| f.path.clone()).collect()),
            name: info.name.clone(),
            single_file: info.is_single_file(),
        });
        let Some(throttle) = self.default_entry().map(|e| e.throttle.clone()) else {
            return;
        };
        for url in self.torrent.web_seeds.clone() {
            let key = self.shared.next_key();
            self.webseeds.insert(
                key,
                WebSeed {
                    url: url.clone(),
                    piece: None,
                    failures: 0,
                    bad_pieces: 0,
                    disabled: false,
                    uplink: 0,
                },
            );
            webseed::spawn(
                url,
                key,
                shape.clone(),
                throttle.clone(),
                self.webseed_tx.clone(),
            );
        }
    }

    fn on_webseed(&mut self, event: WebSeedEvent) {
        match event {
            WebSeedEvent::Want { key, reply } => {
                let _ = reply.send(self.webseed_pick(key));
            }
            WebSeedEvent::Piece { key, piece, data } => {
                let mut uplink = 0;
                if let Some(ws) = self.webseeds.get_mut(&key) {
                    ws.piece = None;
                    ws.failures = 0;
                    uplink = ws.uplink;
                }
                self.downloaded += data.len() as u64;
                let entry = self.web_seed_entry().map(|(e, _)| e);
                if let Some(e) = entry.and_then(|e| self.entry_mut(e)) {
                    e.count(uplink, data.len() as u64, 0);
                }
                let blocks = self.layout.blocks_in_piece(piece);
                let size = self.layout.piece_size(piece) as usize;
                let Some(picker) = self.picker.as_mut() else {
                    return;
                };
                let mut complete = false;
                for b in 0..blocks {
                    let block = BlockRef {
                        piece,
                        offset: b * BLOCK_LEN,
                        length: self.layout.block_size(piece, b),
                    };
                    if let Received::New { piece_complete, .. } = picker.block_received(key, &block)
                    {
                        let start = block.offset as usize;
                        let end = start + block.length as usize;
                        let buf = self.buffers.entry(piece).or_insert_with(|| vec![0u8; size]);
                        buf[start..end].copy_from_slice(&data[start..end]);
                        complete |= piece_complete;
                    }
                }
                if complete {
                    let full = self.buffers.remove(&piece).expect("buffer exists");
                    self.webseed_pieces.insert(piece, key);
                    self.verify_and_write(piece, full, false);
                }
            }
            WebSeedEvent::Failed { key, piece, error } => {
                if let Some(picker) = self.picker.as_mut() {
                    picker.peer_gone(key);
                }
                if let Some(ws) = self.webseeds.get_mut(&key) {
                    ws.piece = None;
                    ws.failures += 1;
                    if ws.failures >= WEBSEED_MAX_FAILURES && !ws.disabled {
                        ws.disabled = true;
                        tracing::warn!(url = %ws.url, piece, %error, "giving up on a web seed");
                    }
                }
                self.sync_memory();
            }
        }
    }

    /// The next piece for a web seed to fetch: a whole piece of its own.
    fn webseed_pick(&mut self, key: PeerKey) -> Option<(u32, Lease)> {
        if !self.running() || self.asks_for_nothing() {
            return None;
        }
        let (entry, uplink) = self.web_seed_entry()?;
        if !uplink.net.is_up() {
            return None;
        }
        let ws = self.webseeds.get(&key)?;
        if ws.disabled || ws.piece.is_some() {
            return None;
        }
        let memory_limit = self.memory_limit();
        let picker = self.picker.as_mut()?;
        let max_new = new_piece_room(
            &self.layout,
            picker.pieces_in_progress(),
            self.shared.memory.available(),
            memory_limit,
        )
        .min(1);
        let everything = Bitfield::full(self.layout.piece_count());
        let blocks = picker.pick_exclusive(
            key,
            &everything,
            self.layout.blocks_in_piece(0) as usize,
            max_new,
        );
        let piece = blocks.first()?.piece;
        if let Some(ws) = self.webseeds.get_mut(&key) {
            ws.piece = Some(piece);
            ws.uplink = uplink.id;
        }
        self.sync_memory();
        Some((piece, self.lease(entry, &uplink)))
    }

    /// A piece from a web seed failed verification: count it against the seed.
    fn webseed_piece_failed(&mut self, piece: u32) {
        let Some(key) = self.webseed_pieces.remove(&piece) else {
            return;
        };
        if let Some(ws) = self.webseeds.get_mut(&key) {
            ws.bad_pieces += 1;
            if ws.bad_pieces >= WEBSEED_MAX_BAD_PIECES && !ws.disabled {
                ws.disabled = true;
                tracing::warn!(url = %ws.url, "web seed sent pieces that don't verify; dropped");
            }
        }
    }

    // ----- piece layers (BEP 52) ---------------------------------------------------------

    /// Find the files whose pieces can't be verified until their piece layer arrives.
    fn plan_layer_fetches(&mut self) {
        let info = &self.torrent.info;
        for (file, f) in info.files.iter().enumerate() {
            let Some(root) = f.pieces_root else { continue };
            if f.is_pad() || self.hashes.layer(&root).is_some() {
                continue;
            }
            let Some(shape) = LayerShape::new(root, f.length, info.piece_length) else {
                continue;
            };
            let first = u32::try_from(f.offset / info.piece_length).expect("fits");
            if self.hashes.can_verify(first) {
                continue; // hybrid: the v1 hashes are enough
            }
            self.layer_fetches.insert(
                root,
                LayerFetch {
                    file,
                    shape,
                    chunks: vec![None; shape.chunks() as usize],
                    asked: HashMap::new(),
                    refused: HashSet::new(),
                },
            );
        }
    }

    /// Ask v2-capable peers for the layer chunks nobody is fetching.
    fn request_layers(&mut self) {
        let now = Instant::now();
        let ready: Vec<PeerKey> = self
            .peers
            .iter()
            .filter(|(_, p)| p.tx.is_some() && p.v2)
            .map(|(k, _)| *k)
            .collect();
        if ready.is_empty() {
            return;
        }
        let mut next = 0usize;
        for fetch in self.layer_fetches.values_mut() {
            fetch
                .asked
                .retain(|_, (_, at)| now.duration_since(*at) < HASH_REQUEST_TIMEOUT);
            for chunk in 0..fetch.shape.chunks() {
                if fetch.chunks[chunk as usize].is_some() || fetch.asked.contains_key(&chunk) {
                    continue;
                }
                // Round-robin over the peers that haven't refused this layer.
                let candidates: Vec<PeerKey> = ready
                    .iter()
                    .copied()
                    .filter(|k| !fetch.refused.contains(k))
                    .collect();
                let Some(&key) = candidates.get(next % candidates.len().max(1)) else {
                    break;
                };
                next += 1;
                if let Some(peer) = self.peers.get(&key) {
                    peer.send(Message::HashRequest(fetch.shape.request(chunk)));
                    fetch.asked.insert(chunk, (key, now));
                }
            }
        }
    }

    fn on_hashes(&mut self, key: PeerKey, request: &HashRequest, hashes: &[u8]) {
        let Some(fetch) = self.layer_fetches.get_mut(&request.pieces_root) else {
            return;
        };
        let chunk = request.index / fetch.shape.chunk_len().max(1);
        if fetch.asked.get(&chunk).is_none_or(|(k, _)| *k != key) {
            return; // not something we asked this peer for
        }
        fetch.asked.remove(&chunk);
        let parsed: Vec<Sha256Hash> = hashes
            .as_chunks::<32>()
            .0
            .iter()
            .map(|c| Sha256Hash(*c))
            .collect();
        let Some(good) = fetch.shape.verify(request, &parsed) else {
            tracing::debug!(key, "piece layer hashes didn't prove out");
            fetch.refused.insert(key);
            return;
        };
        fetch.chunks[chunk as usize] = Some(good);
        if fetch.chunks.iter().any(Option::is_none) {
            return;
        }
        let fetch = self
            .layer_fetches
            .remove(&request.pieces_root)
            .expect("present");
        let mut layer: Vec<Sha256Hash> = fetch.chunks.into_iter().flatten().flatten().collect();
        layer.truncate(fetch.shape.pieces as usize);
        if let Err(e) = self.torrent.info.validate_piece_layer(fetch.file, &layer) {
            tracing::warn!(error = %e, "assembled piece layer is wrong; starting over");
            self.plan_layer_fetches();
            return;
        }
        let mut hashes = (*self.hashes).clone();
        hashes.add_layer(fetch.shape.root, layer.into());
        self.hashes = Arc::new(hashes);
        tracing::debug!(file = fetch.file, "piece layer fetched");
        self.refresh_priorities();
    }

    fn on_hash_reject(&mut self, key: PeerKey, request: &HashRequest) {
        if let Some(fetch) = self.layer_fetches.get_mut(&request.pieces_root) {
            let chunk = request.index / fetch.shape.chunk_len().max(1);
            if fetch.asked.get(&chunk).is_some_and(|(k, _)| *k == key) {
                fetch.asked.remove(&chunk);
            }
            fetch.refused.insert(key);
        }
        self.request_layers();
    }

    /// Answer a peer's hash request from the piece layers we have.
    fn on_hash_request(&self, key: PeerKey, request: HashRequest) {
        let Some(peer) = self.peers.get(&key) else {
            return;
        };
        let info = &self.torrent.info;
        let answer = info
            .files
            .iter()
            .find(|f| f.pieces_root == Some(request.pieces_root))
            .and_then(|f| LayerShape::new(request.pieces_root, f.length, info.piece_length))
            .and_then(|shape| {
                let layer = self.hashes.layer(&request.pieces_root)?;
                shape.answer(&request, layer)
            });
        match answer {
            Some(hashes) => {
                let mut bytes = Vec::with_capacity(hashes.len() * 32);
                for h in &hashes {
                    bytes.extend_from_slice(h.as_bytes());
                }
                peer.send(Message::Hashes {
                    request,
                    hashes: Bytes::from(bytes),
                });
            }
            None => peer.send(Message::HashReject(request)),
        }
    }

    /// Bring each file's placement in line with its priority: wanted files go to the save
    /// path, deselected ones to the held area or the part store.
    fn place_files(&mut self) {
        let Some(prios) = self.file_priorities.clone() else {
            return;
        };
        let current = self.storage.placements();
        let sizes = self.storage.file_sizes();
        let mut moves = Vec::new();
        for (i, f) in self.layout.files().iter().enumerate() {
            if f.pad || self.moving.contains(&i) {
                continue;
            }
            let target = match (prios[i], current[i]) {
                (0, Placement::Save) => {
                    let has_data = sizes[i].is_some_and(|n| n > 0)
                        && !(self.reserve_space && self.only_reserved(i));
                    if has_data && self.unwanted == UnwantedPolicy::Hold {
                        Placement::Held
                    } else {
                        Placement::Parts
                    }
                }
                (0, other) => other,
                (_, _) => Placement::Save,
            };
            if target != current[i] {
                moves.push((i, target));
            }
        }
        self.start_moves(moves);
    }

    /// Whether all that is in file `file` is its space, and bytes of pieces it shares with
    /// other files, which know how to keep them.
    fn only_reserved(&self, file: usize) -> bool {
        let Some(picker) = &self.picker else {
            return false;
        };
        let pieces = self.layout.file_pieces(file);
        let own = |piece: u32| {
            self.layout
                .segments(
                    self.layout.piece_offset(piece),
                    self.layout.piece_size(piece) as usize,
                )
                .iter()
                .all(|s| s.file == file || s.pad)
        };
        !pieces.clone().all(|p| picker.have().get(p))
            && !pieces.into_iter().any(|p| picker.have().get(p) && own(p))
    }

    /// The files that download now have to have their space reserved (again).
    fn unsettle_space(&mut self) {
        self.space_round = self.space_round.wrapping_add(1);
        self.reserve_at = None;
        self.settle_space(false);
    }

    fn settle_space(&mut self, on: bool) {
        if std::mem::replace(&mut self.space_settled, on) != on && self.reserve_space {
            self.update_all_interest();
        }
    }

    /// Whether to ask nobody for data now.
    fn asks_for_nothing(&self) -> bool {
        self.holding || (self.reserve_space && !self.space_settled)
    }

    /// Reserve the space of the files that download now, on a disk thread, unless they had
    /// their turn. Not while something else changes the files.
    fn reserve_files(&mut self) {
        if !self.reserve_space
            || self.space_settled
            || self.reserving
            || self.holding
            || self.stopping.is_some()
            || (!self.running() && self.space != SpaceState::NoRoom)
            || !self.moving.is_empty()
            || !self.offered.is_empty()
            || !self.adopting.is_empty()
            || self.reserve_at.is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        let Some(picker) = &self.picker else {
            return;
        };
        let wanted = |i: usize| {
            self.file_priorities
                .as_ref()
                .is_none_or(|p| p.get(i).is_none_or(|&p| p > 0))
        };
        let files: Vec<usize> = (0..self.layout.files().len())
            .filter(|&i| {
                !self.layout.files()[i].pad
                    && wanted(i)
                    && !self
                        .layout
                        .file_pieces(i)
                        .all(|piece| picker.have().get(piece))
            })
            .collect();
        if files.is_empty() {
            self.settle_space(true);
            return;
        }
        self.reserving = true;
        // While it waits for room, looking again is nothing to show.
        if self.space != SpaceState::NoRoom {
            self.space = SpaceState::Reserving;
        }
        self.publish_stats();
        let round = self.space_round;
        let look = !self.running();
        let storage = self.storage.clone();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = storage.reserve(&files, look);
            let _ = tx.blocking_send(ActorMsg::SpaceReserved {
                round,
                look,
                result,
            });
        });
    }

    fn on_space_reserved(&mut self, round: u32, look: bool, result: std::io::Result<Reservation>) {
        self.reserving = false;
        if self.stopping.is_some() {
            return;
        }
        let id = self.info_hashes.id_string();
        if look && !matches!(result, Ok(Reservation::NoRoom { .. })) {
            // It will see for itself once it runs.
            self.space = SpaceState::None;
            self.publish_stats();
            return;
        }
        match result {
            Ok(Reservation::Done) => self.space = SpaceState::Reserved,
            Ok(Reservation::Unsupported) => {
                if self.space != SpaceState::Unsupported {
                    tracing::warn!(torrent = %id, "the file system can't reserve space for the files, so they grow as they download");
                }
                self.space = SpaceState::Unsupported;
            }
            Ok(Reservation::NoRoom {
                needed,
                free,
                floor,
            }) if floor > 0 || look => {
                if self.space != SpaceState::NoRoom {
                    tracing::info!(torrent = %id, needed, free, floor, "no room to reserve space above the floor; waiting");
                }
                self.space = SpaceState::NoRoom;
                self.reserve_at = Some(Instant::now() + RESERVE_AGAIN);
                self.publish_stats();
                return;
            }
            Ok(Reservation::NoRoom { needed, free, .. }) => {
                self.space = SpaceState::None;
                self.fail(text!("not enough free space to reserve the files: they need {needed}, and the disk has {free} free", needed = reserve::size(needed), free = reserve::size(free)));
                return;
            }
            Err(e) => {
                self.space = SpaceState::None;
                self.fail(text!("could not reserve space for the files"; e));
                return;
            }
        }
        if round == self.space_round {
            self.settle_space(true);
            self.fill_all();
        }
        self.publish_stats();
    }

    /// Run placement changes on a disk thread. Pieces whose data is about to be deleted are
    /// dropped first, so nothing tries to read them meanwhile.
    fn start_moves(&mut self, moves: Vec<(usize, Placement)>) {
        if moves.is_empty() {
            return;
        }
        let prios = self.file_priorities.clone();
        let wanted_file = |file: usize| prios.as_ref().is_none_or(|p| p[file] > 0);
        let mut jobs = Vec::new();
        for (file, to) in moves {
            let mut keep = Vec::new();
            if to == Placement::Parts {
                for piece in self.layout.file_pieces(file) {
                    let have = self.picker.as_ref().is_some_and(|p| p.have().get(piece));
                    if !have {
                        continue;
                    }
                    // Another skipped file may have a part of the piece in the store
                    // already. This file's bytes still have to join it.
                    let shared = self.storage.in_parts(piece)
                        || self
                            .layout
                            .segments(
                                self.layout.piece_offset(piece),
                                self.layout.piece_size(piece) as usize,
                            )
                            .iter()
                            .any(|s| s.file != file && !s.pad && wanted_file(s.file));
                    if shared {
                        keep.push(piece);
                    } else if let Some(picker) = self.picker.as_mut() {
                        picker.mark_missing(piece);
                        self.piece_dropped(piece);
                    }
                }
            }
            self.moving.insert(file);
            jobs.push((file, to, keep));
        }
        let storage = self.storage.clone();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let files: Vec<usize> = jobs.iter().map(|j| j.0).collect();
            let result = jobs
                .iter()
                .try_for_each(|(file, to, keep)| storage.set_placement(*file, *to, keep))
                .map_err(|e| text!("the files couldn't be moved"; e));
            let _ = tx.blocking_send(ActorMsg::Moved { files, result });
        });
    }

    fn on_moved(&mut self, files: &[usize], result: Result<(), Text>) {
        for f in files {
            self.moving.remove(f);
        }
        if self.recheck_pending {
            // The check reads every file where it now is.
            if let Err(e) = result {
                tracing::error!(error = %e, "placement change failed");
            }
            self.recheck_if_pending();
            return;
        }
        // A piece that finished while its file was moving may have been written to the
        // old place. Drop any piece whose part-store bytes aren't there.
        let placements = self.storage.placements();
        let mut dropped = Vec::new();
        if let Some(picker) = self.picker.as_mut() {
            for &file in files {
                if placements[file] != Placement::Parts {
                    continue;
                }
                for piece in self.layout.file_pieces(file) {
                    if picker.have().get(piece) && !self.storage.in_parts(piece) {
                        picker.mark_missing(piece);
                        dropped.push(piece);
                    }
                }
            }
        }
        for piece in dropped {
            self.piece_dropped(piece);
        }
        if let Err(e) = result {
            tracing::error!(error = %e, "placement change failed");
            self.fail(e);
            return;
        }
        // Priorities may have changed again while the move ran.
        self.place_files();
        self.publish_stats();
    }

    /// Boxed, because a future keeps room for its argument twice.
    async fn run(mut self: Box<Self>) {
        // The first tick at once, as an interval's would be.
        let tick = tokio::time::sleep(Duration::ZERO);
        tokio::pin!(tick);
        // A message came: tick within a `TICK`, as every torrent once did, so what it changed
        // (a resume, say) is published as promptly as before.
        let mut prompt = false;
        loop {
            // What just happened may want a tick sooner (a peer, a resume, a new tracker).
            let now = Instant::now();
            let mut want = self.next_tick(now);
            if std::mem::take(&mut prompt) {
                want = want.min(now + TICK);
            }
            let want = tokio::time::Instant::from_std(want);
            if tick.deadline() > want {
                tick.as_mut().reset(want);
            }
            tokio::select! {
                msg = self.rx.recv() => {
                    let Some(msg) = msg else { break };
                    match msg {
                        ActorMsg::Command(Command::Shutdown(reply)) => {
                            if self.stopping.is_none() {
                                self.send_stopped();
                                self.shutdown_peers();
                                self.storage.stop_filling();
                                self.stopping = Some(reply);
                            }
                        }
                        // Stopping: only the writes already under way still matter.
                        ActorMsg::PieceWritten { .. }
                        | ActorMsg::OfferWritten { .. }
                        | ActorMsg::SpaceReserved { .. }
                            if self.stopping.is_some() =>
                        {
                            self.handle(msg);
                        }
                        _ if self.stopping.is_some() => {}
                        msg => {
                            self.handle(msg);
                            self.reserve_files();
                            prompt = true;
                        }
                    }
                    if self.stopping.is_some()
                        && self.writing == 0
                        && self.offered.is_empty()
                        && !self.reserving
                    {
                        self.finish_stop().await;
                        break;
                    }
                }
                Some((key, event)) = self.peer_rx.recv(), if self.stopping.is_none() => {
                    self.handle_peer(key, event);
                }
                Some(event) = self.webseed_rx.recv(), if self.stopping.is_none() => {
                    self.on_webseed(*event);
                }
                Ok(()) = self.routes.changed(), if self.stopping.is_none() => {
                    self.follow_routes();
                }
                () = &mut tick, if self.stopping.is_none() => {
                    self.on_tick();
                    let next = self.next_tick(Instant::now());
                    tick.as_mut().reset(tokio::time::Instant::from_std(next));
                }
            }
        }
        self.storage.stop_filling();
        self.shared
            .memory
            .sub(self.memory_held.swap(0, Ordering::Relaxed));
        self.heap.state.store(0, Ordering::Relaxed);
        self.heap.connections.store(0, Ordering::Relaxed);
        self.shared.unregister(&self.info_hashes);
    }

    fn handle(&mut self, msg: ActorMsg) {
        match msg {
            ActorMsg::Command(cmd) => match cmd {
                Command::AddPeers(peers) => {
                    self.add_candidates(peers, None);
                    self.connect_more();
                }
                Command::AddByHand {
                    entry,
                    peers,
                    reply,
                } => {
                    let _ = reply.send(self.add_by_hand(entry, &peers));
                }
                Command::Pause => {
                    let keys: Vec<EntryKey> = self.entries.iter().map(|e| e.key).collect();
                    for key in keys {
                        self.pause_entry(key);
                    }
                    self.publish_stats();
                }
                Command::Resume => {
                    // Resuming is also how the user retries after a disk error.
                    self.clear_error();
                    for e in &mut self.entries {
                        e.resume();
                    }
                    self.claim();
                    self.announce();
                    self.connect_more();
                    self.publish_stats();
                }
                Command::PauseEntry(key) => {
                    self.pause_entry(key);
                    self.publish_stats();
                }
                Command::ResumeEntry(key) => {
                    self.clear_error();
                    if let Some(e) = self.entry_mut(key) {
                        e.resume();
                    }
                    self.claim();
                    self.announce();
                    self.connect_more();
                    self.publish_stats();
                }
                Command::AddEntry(params) => {
                    if self.entry(params.key).is_none() {
                        let carried = params
                            .tracker_session
                            .as_ref()
                            .and_then(TrackerSession::take);
                        let mut entry =
                            Entry::new(*params, &self.torrent, &self.keys, &self.shared);
                        if let Some(carried) = &carried {
                            entry.tenant = carried.tenant(&entry.tenant);
                        }
                        self.entries.push(entry);
                        self.claim();
                        // A magnet link's fetch that finished after another entry had
                        // started this torrent (two spaces fetching the same link at once):
                        // the trackers know this peer, the same peer id and key, from that
                        // entry, so its sessions end without a word.
                        // A WebSocket tracker ends them by itself, and this peer with them, so
                        // the other entry announces there again.
                        if let Some(carried) = carried {
                            let urls = carried.forget();
                            let now = Instant::now();
                            for e in self.entries.iter_mut().filter(|e| !e.paused) {
                                e.voices.come_back(&urls, now);
                            }
                        }
                        self.announce();
                        self.connect_more();
                        self.publish_stats();
                    }
                }
                Command::RemoveEntry(key) => {
                    self.pause_entry(key);
                    self.entries.retain(|e| e.key != key);
                    // Its trackers may now be the next entry's to announce to.
                    self.announce();
                    self.connect_more();
                    self.publish_stats();
                }
                Command::Have(reply) => {
                    // While checking, nothing is known: no answer, rather than an empty
                    // bitfield someone could save as "none of it is there".
                    if let Some(p) = &self.picker {
                        let _ = reply.send(p.have().clone());
                    }
                }
                Command::PieceMap(reply) => {
                    if let Some(p) = &self.picker {
                        let _ = reply.send(p.piece_map());
                    }
                }
                Command::HaveFlushed(reply) => {
                    if let Some(p) = &self.picker {
                        // Every piece had is written; flushing after taking the bitfield
                        // covers them all.
                        let have = p.have().clone();
                        let storage = self.storage.clone();
                        if storage.is_synced() {
                            let _ = reply.send(have);
                        } else {
                            tokio::task::spawn_blocking(move || match storage.sync() {
                                Ok(()) => {
                                    let _ = reply.send(have);
                                }
                                Err(e) => {
                                    tracing::warn!(error = %e, "could not flush the written pieces");
                                }
                            });
                        }
                    }
                }
                Command::Recheck => self.recheck(),
                Command::FilePriorities(prios, pieces) => {
                    self.set_file_priorities(&prios, pieces);
                }
                Command::FileOrder(order) => {
                    self.file_order = order;
                    if let Some(picker) = self.picker.as_mut() {
                        picker.set_file_order(self.file_order.clone());
                    }
                    self.fill_all();
                }
                Command::Stream(file, from) => {
                    if file < self.layout.files().len() {
                        self.streams.retain(|s| s.0 != file);
                        if let Some(from) = from {
                            self.streams.push((file, from));
                        }
                        if let Some(picker) = self.picker.as_mut() {
                            picker.set_stream(file, from);
                        }
                        self.fill_all();
                    }
                }
                Command::Read(ask) => self.on_read(ask),
                Command::FirstLast(on) => {
                    self.first_last = on;
                    if let Some(picker) = self.picker.as_mut() {
                        picker.set_first_last(on);
                    }
                    self.fill_all();
                }
                #[cfg(test)]
                Command::Test(run) => run(self),
                Command::SuperSeed(on) => self.set_super_seed(on),
                Command::HoldDownloads(on) => self.set_holding(on),
                Command::SetUnwantedPolicy(policy) => self.unwanted = policy,
                Command::SetLimits(key, limits) => {
                    if let Some(e) = self.entry_mut(key) {
                        e.throttle.torrent_down.set_rate(limits.download_rate);
                        e.throttle.torrent_up.set_rate(limits.upload_rate);
                        e.limits = limits;
                    }
                    self.connect_more();
                }
                Command::SetGroup(key, name) => {
                    let group = name.as_deref().and_then(|g| self.shared.group(g));
                    if let Some(e) = self.entry(key) {
                        e.throttle.set_group(group);
                    }
                }
                Command::SetSpace(key, name) => {
                    let space = name.as_deref().and_then(|s| self.shared.space(s));
                    if let Some(e) = self.entry_mut(key) {
                        e.throttle.set_space(space);
                        e.tenant.set_space(name.as_deref());
                    }
                    self.claim();
                    // The space may use other network interfaces.
                    self.entries_moved();
                }
                Command::SetCertificate(key, certificate) => {
                    self.set_certificate(key, certificate.as_deref());
                    self.publish_stats();
                }
                Command::SetApart(key) => {
                    let there = |e: &&Entry| e.tenant.via() == Via::I2p;
                    if let Some(e) = self.entry(key).filter(there) {
                        e.tenant.set_via(Via::I2pApart);
                        self.claim();
                        self.entries_moved();
                    }
                }
                Command::SetVia(key, via) => {
                    if let Some(e) = self.entry_mut(key) {
                        let before = e.tenant.via();
                        e.tenant.set_via(via.after(before));
                    }
                    self.claim();
                    self.entries_moved();
                }
                Command::SetTrackers(key, tiers) => {
                    let now = Instant::now();
                    let stops = self.entry_mut(key).map(|e| {
                        e.urls = tiers.iter().flatten().cloned().collect();
                        let totals = e.totals();
                        e.voices.retarget(tiers, &e.route, now, totals)
                    });
                    for out in stops.unwrap_or_default() {
                        self.spawn_announce(key, out);
                    }
                    self.leave_other_trackers(key);
                    self.announce();
                }
                Command::ReleaseHeld(files) => {
                    let placements = self.storage.placements();
                    let moves = files
                        .into_iter()
                        .filter(|&f| {
                            placements.get(f) == Some(&Placement::Held) && !self.moving.contains(&f)
                        })
                        .map(|f| (f, Placement::Parts))
                        .collect();
                    self.start_moves(moves);
                    self.publish_stats();
                }
                Command::Trackers(key, reply) => {
                    let _ = reply.send(self.tracker_status(key));
                }
                Command::AnnounceNow(key, reply) => {
                    let _ = reply.send(self.announce_now(key));
                }
                Command::OfferPiece(piece, data, reply) => self.offer_piece(piece, data, reply),
                Command::AdoptFile(file, from, mode, reply) => {
                    self.adopt_file(file, from, mode, reply);
                }
                Command::SetReused(files) => {
                    for f in files {
                        if let Some(r) = self.reused.get_mut(f) {
                            *r = true;
                        }
                    }
                    self.set_bookends();
                    self.plan_prefills();
                }
                Command::Peers(reply) => {
                    let _ = reply.send(self.peer_infos());
                }
                Command::Shutdown(_) => unreachable!("handled in run"),
            },
            ActorMsg::Introduced { entry, peer, reply } => {
                let _ = reply.send(self.may_meet(entry, peer));
            }
            ActorMsg::Incoming(incoming) => {
                self.accept(*incoming);
            }
            ActorMsg::Checked(Ok(have)) => {
                self.start(have);
                self.load_started();
                self.publish_stats();
                self.connect_more();
            }
            ActorMsg::Checked(Err(e)) => {
                tracing::warn!(torrent = %self.info_hashes.id_string(), error = %e, "the check failed");
                self.fail(e);
            }
            ActorMsg::PieceWritten {
                piece,
                result,
                digests,
            } => {
                self.writing -= 1;
                self.on_piece_written(piece, result, digests.as_deref());
            }
            ActorMsg::StartedLoaded(pieces) => self.on_started_loaded(pieces),
            ActorMsg::InfoRead(result) => self.on_info_read(&result),
            ActorMsg::BlocksRead {
                peer,
                blocks,
                result,
            } => self.on_blocks_read(peer, &blocks, result),
            ActorMsg::Announced {
                entry,
                voice,
                answer,
            } => {
                let (job, result) = *answer;
                self.on_announced(entry, voice, &job, result);
            }
            ActorMsg::Moved { files, result } => self.on_moved(&files, result),
            ActorMsg::TcpOpened { peer, result } => self.on_tcp_opened(peer, result),
            ActorMsg::OfferWritten {
                piece,
                result,
                reply,
            } => {
                self.on_offer_written(piece, result, reply);
                if self.offered.is_empty() && self.adopting.is_empty() {
                    self.recheck_if_pending();
                }
            }
            ActorMsg::FileAdopted {
                file,
                result,
                reply,
            } => {
                self.on_file_adopted(file, result, reply);
                if self.offered.is_empty() && self.adopting.is_empty() {
                    self.recheck_if_pending();
                }
            }
            ActorMsg::Prefilled { piece, result } => self.on_prefilled(piece, result),
            ActorMsg::SpaceReserved {
                round,
                look,
                result,
            } => self.on_space_reserved(round, look, result),
        }
    }

    // ----- trackers -----------------------------------------------------------------------

    /// Carry on the tracker sessions of a magnet link's metadata fetch as entry `key`'s
    /// (see [`TrackerSession`]): its announcers, fitted to the torrent's hashes and the
    /// entry's trackers. Answers to announces still under way come here. A
    /// paused entry tells the trackers `stopped`, as pausing it would.
    fn carry_on(&mut self, key: EntryKey, carried: Carried) {
        let Some(e) = self.entries.iter_mut().find(|e| e.key == key) else {
            return; // dropped: the trackers are told `stopped`
        };
        e.tenant = carried.tenant(&e.tenant);
        let (voices, post, mut answers) = carried.adopt();
        if let Some(post) = post {
            // Offers a tracker passed on for the magnet link are answered here.
            post.redirect(Target::Torrent {
                tx: self.tx.clone(),
                entry: key,
            });
            e.post = Some(post);
        }
        let totals = e.totals();
        let stops = e.voices.carry_on(voices, &e.route, Instant::now(), totals);
        let paused = e.paused;
        for out in stops {
            self.spawn_announce(key, out);
        }
        self.leave_other_trackers(key);
        self.claim();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            while let Some((voice, job, result)) = answers.recv().await {
                let msg = ActorMsg::Announced {
                    entry: key,
                    voice,
                    answer: Box::new((job, result)),
                };
                if tx.send(msg).await.is_err() {
                    return;
                }
            }
        });
        if paused {
            self.send_stopped_for(key);
        }
    }

    fn announce(&mut self) {
        // What is due on a network interface that is down waits for it to come back.
        if self.error.is_some() || self.picker.is_none() {
            return;
        }
        let now = Instant::now();
        let mut jobs = Vec::new();
        // What an older running entry announces to with the same voice is that entry's, while
        // it can.
        let mut covered: HashSet<(String, VoiceId)> = HashSet::new();
        let several = self.entries.len() > 1;
        for e in self.entries.iter_mut().filter(|e| !e.paused) {
            let totals = e.totals();
            let due = e.voices.due_where(now, totals, |url, voice| {
                !several || !covered.contains(&(url.to_owned(), voice))
            });
            jobs.extend(due.into_iter().map(|out| (e.key, out)));
            if several {
                covered.extend(e.voices.urls().map(|(u, v)| (u.to_owned(), v)));
            }
        }
        for (key, out) in jobs {
            self.spawn_announce(key, out);
        }
    }

    /// Announce to `key`'s trackers as soon as they allow. A URL an older running entry also
    /// lists is that entry's to announce to, so it is asked to.
    fn announce_now(&mut self, key: EntryKey) -> Result<AnnounceNow, AnnounceRefused> {
        let entry = self
            .entry(key)
            .filter(|e| !e.paused && self.error.is_none())
            .ok_or(AnnounceRefused::NotRunning)?;
        if entry.urls.is_empty() {
            return Err(AnnounceRefused::NoTrackers);
        }
        if self.picker.is_none() {
            return Err(AnnounceRefused::Checking);
        }
        let mut wanted = entry.urls.clone();
        let now = Instant::now();
        let mut out = AnnounceNow::default();
        for e in self.entries.iter_mut().filter(|e| !e.paused) {
            e.voices
                .announce_now(now, |url| wanted.contains(url), &mut out);
            wanted.retain(|u| !e.urls.contains(u));
        }
        self.announce();
        Ok(out)
    }

    /// Each tracker's status for one entry (or every entry). A URL an older running entry
    /// also lists shows that entry's status, since it is the one announcing there.
    fn tracker_status(&self, key: Option<EntryKey>) -> Vec<TrackerStatus> {
        let mut by_url: HashMap<String, TrackerStatus> = HashMap::new();
        let running = self.entries.iter().filter(|e| !e.paused);
        for e in running.chain(self.entries.iter().filter(|e| e.paused)) {
            for mut s in e.voices.status() {
                if e.paused || self.error.is_some() {
                    s.next = None;
                }
                by_url.entry(s.url.clone()).or_insert(s);
            }
        }
        let mut out: Vec<TrackerStatus> = Vec::new();
        for e in &self.entries {
            if key.is_some_and(|k| k != e.key) {
                continue;
            }
            for s in e.voices.status() {
                let tier = s.tier;
                let shown = by_url.get(&s.url).cloned().unwrap_or(s);
                if !out.iter().any(|o| o.url == shown.url) {
                    out.push(TrackerStatus { tier, ..shown });
                }
            }
        }
        out
    }

    /// See [`Post::only_at`]. After the goodbyes that the voices had to say.
    fn leave_other_trackers(&self, key: EntryKey) {
        if let Some(e) = self.entry(key)
            && let Some(post) = &e.post
        {
            post.only_at(&e.voices);
        }
    }

    fn spawn_announce(&mut self, key: EntryKey, out: Outgoing) {
        let req = announce_request(&out, self.bytes_left(), self.finished);
        let seeking = self.seeking(key, &out);
        let sending = send_announce(&self.shared, &self.tenant(key), out, req, seeking);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let (out, result) = sending.await;
            let _ = tx
                .send(ActorMsg::Announced {
                    entry: key,
                    voice: out.voice,
                    answer: Box::new((out.job, result)),
                })
                .await;
        });
    }

    /// What an announce to a WebSocket tracker needs to meet the peers it brings.
    fn seeking(&mut self, key: EntryKey, out: &Outgoing) -> Option<Seeking> {
        if !is_websocket(&out.job.url) {
            return None;
        }
        let entry = self.entry(key)?;
        let connected = self.peers.values().filter(|p| p.entry == key).count();
        let room = self.max_peers(entry).saturating_sub(connected);
        let tx = self.tx.clone();
        let v2 = self.info_hashes.get_v2();
        let entry = self.entry_mut(key)?;
        let post = entry
            .post
            .get_or_insert_with(|| Post::new(Target::Torrent { tx, entry: key }));
        Some(Seeking {
            wanted: post.note(out),
            post: post.clone(),
            room,
            v2: v2.is_some(),
            upgrade: v2.map(|v2| v2.truncated()),
        })
    }

    /// Whether an entry would have a peer that a tracker introduced.
    fn may_meet(&self, key: EntryKey, peer: PeerId) -> bool {
        self.running()
            && self.picker.is_some()
            && self.has_room(key)
            && (self.entry(key)).is_some_and(|e| e.route.webrtc && e.access.tls().is_none())
            && self.peers.values().all(|p| p.peer_id != Some(peer))
    }

    /// Best-effort `stopped` announces for every entry; their results are not waited for.
    fn send_stopped(&mut self) {
        let keys: Vec<EntryKey> = self.entries.iter().map(|e| e.key).collect();
        for key in keys {
            self.send_stopped_for(key);
        }
    }

    fn send_stopped_for(&mut self, key: EntryKey) {
        let Some(e) = self.entry_mut(key) else {
            return;
        };
        if let Some(post) = &e.post {
            post.stop_all();
        }
        let totals = e.totals();
        // A quick resume's `started` waits for the `stopped` to land.
        let jobs = e.voices.stop(Instant::now(), totals);
        for out in jobs {
            self.spawn_announce(key, out);
        }
    }

    fn on_announced(&mut self, key: EntryKey, voice: VoiceId, job: &Job, result: Heard) {
        let now = Instant::now();
        let goodbye = job.event == apitorrent_tracker::AnnounceEvent::Stopped;
        if goodbye && is_websocket(&job.url) {
            // The tracker knows a peer by its id alone, and another entry that is announced
            // there may be the same one.
            for e in &mut self.entries {
                if e.key != key && !e.paused {
                    e.voices.come_back(std::slice::from_ref(&job.url), now);
                }
            }
        }
        let Some(entry) = self.entry_mut(key) else {
            self.announce();
            return;
        };
        match result {
            None => entry.voices.on_cut_off(voice, job, now),
            Some(Ok(told)) => {
                tracing::debug!(
                    url = %apitorrent_tracker::passkey::redact(&job.url),
                    peers = told.peer_count(),
                    "announced"
                );
                entry.voices.on_success(voice, job, &told, now);
                // A stopped entry's late answer brings no peers, nor does one to a goodbye.
                if !entry.paused && !goodbye {
                    self.add_candidates(told.into_peers(), Some(key));
                    self.connect_more();
                }
            }
            Some(Err(e)) => {
                tracing::debug!(
                    url = %apitorrent_tracker::passkey::redact(&job.url),
                    error = %apitorrent_tracker::passkey::redact_text(&e.to_string()),
                    "announce failed"
                );
                entry.voices.on_failure(voice, job, &e, now);
                // It may be the next tracker's turn.
                self.leave_other_trackers(key);
            }
        }
        // A failure may make the next tracker in the tier due right away.
        self.announce();
    }

    /// Bytes of wanted pieces we don't have yet.
    fn bytes_left(&self) -> u64 {
        let Some(picker) = &self.picker else {
            return self.torrent.info.content_length();
        };
        (0..self.layout.piece_count())
            .filter(|&p| picker.is_wanted(p))
            .map(|p| u64::from(self.layout.piece_size(p)))
            .sum()
    }

    // ----- connections ------------------------------------------------------------------

    /// Addresses to dial; `from` is the entry whose tracker named them.
    fn add_candidates(
        &mut self,
        peers: impl IntoIterator<Item = PeerAddr>,
        from: Option<EntryKey>,
    ) {
        let mut on_i2p = None;
        for addr in peers {
            if addr.is_i2p() {
                let known = on_i2p.get_or_insert_with(|| self.known_on_i2p(MOST_ON_I2P));
                if *known >= MOST_ON_I2P {
                    continue;
                }
                *known += usize::from(!self.known.contains(&addr));
            }
            if self.known.insert(addr.clone()) {
                self.candidates.push_back((addr, from));
            }
        }
    }

    /// How many peers on I2P it keeps track of. From `full` on, it first forgets the ones that
    /// can't be reached, or have left. Those who are still there are named again.
    fn known_on_i2p(&mut self, full: usize) -> usize {
        let on_i2p = |a: &&PeerAddr| a.is_i2p();
        let known = self.known.iter().filter(on_i2p).count();
        if known < full {
            return known;
        }
        let (retry_at, known) = (&mut self.retry_at, &mut self.known);
        self.candidates.retain(|(a, _)| {
            let gone = a.is_i2p() && retry_at.remove(a).is_some();
            if gone {
                known.remove(a);
            }
            !gone
        });
        self.known.iter().filter(on_i2p).count()
    }

    fn add_by_hand(&mut self, entry: EntryKey, peers: &[PeerAddr]) -> Vec<ByHand> {
        let peers: Vec<PeerAddr> = peers.iter().map(PeerAddr::to_canonical).collect();
        self.by_hand.retain(|_, waiting| !waiting.is_closed());
        let mut out = Vec::with_capacity(peers.len());
        let private = self.torrent.info.private;
        for addr in &peers {
            out.push(
                if self
                    .entry(entry)
                    .is_some_and(|e| !e.route.may_speak(addr, private))
                {
                    ByHand::OtherNetwork
                } else if let Some(why) = self.shared.filter.blocked(&addr.host()) {
                    ByHand::Blocked(why)
                } else if self
                    .peers
                    .values()
                    .any(|p| p.addr == *addr && p.tx.is_some())
                {
                    ByHand::AlreadyConnected
                } else {
                    // Whatever was held against it: the user knows better.
                    self.known.insert(addr.clone());
                    self.retry_at.remove(addr);
                    self.seed_addrs.remove(addr);
                    self.candidates.retain(|(a, _)| a != addr);
                    let (tx, rx) = oneshot::channel();
                    self.by_hand.insert(addr.clone(), tx);
                    ByHand::Dialing(rx)
                },
            );
        }
        // In front of the others, the first one first.
        for (addr, _) in peers
            .iter()
            .zip(&out)
            .rev()
            .filter(|(_, o)| matches!(o, ByHand::Dialing(_)))
        {
            self.candidates.push_front((addr.clone(), Some(entry)));
        }
        self.connect_more();
        for (addr, out) in peers.iter().zip(&mut out) {
            if matches!(out, ByHand::Dialing(_))
                && !self.peers.values().any(|p| p.addr == *addr)
                && let Some(why) = self.held_back(entry, addr)
            {
                self.by_hand.remove(addr);
                *out = why;
            }
        }
        out
    }

    /// Why a candidate isn't dialed now. `None` when it is only waiting its turn.
    fn held_back(&self, from: EntryKey, addr: &PeerAddr) -> Option<ByHand> {
        if !self.running() || self.picker.is_none() {
            return Some(ByHand::NotRunning);
        }
        let Some(entry) = self.entry_for(Some(from), addr) else {
            // All it may use are backups, and none is up.
            let runs = self.entry(from).is_some_and(|e| !e.paused);
            return Some(if runs {
                ByHand::NoNetwork
            } else {
                ByHand::NotRunning
            });
        };
        if self.uplink_to(entry, addr).is_none() {
            return Some(ByHand::NoNetwork);
        }
        if !self.has_room(entry) || self.connection_slots(entry).is_none() {
            return Some(ByHand::NoSlot);
        }
        None
    }

    // ----- entries ----------------------------------------------------------------------

    fn entry(&self, key: EntryKey) -> Option<&Entry> {
        self.entries.iter().find(|e| e.key == key)
    }

    fn entry_mut(&mut self, key: EntryKey) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.key == key)
    }

    /// The oldest running entry: DHT, PEX, LSD and incoming peers are its, if it is on their
    /// network.
    fn default_entry(&self) -> Option<&Entry> {
        self.entries.iter().find(|e| !e.paused)
    }

    /// The entry web seeds are used for, and the way to them: the oldest running one that has an
    /// IP address to use, since a web seed is one server. One that is only on I2P has none.
    fn web_seed_entry(&self) -> Option<(EntryKey, Arc<Uplink>)> {
        let mut running = self.entries.iter().filter(|e| !e.paused);
        running.find_map(|e| Some((e.key, e.route.single.clone()?)))
    }

    /// Whether the torrent transfers at all: some entry runs and no disk error stopped it.
    fn running(&self) -> bool {
        self.error.is_none() && self.entries.iter().any(|e| !e.paused)
    }

    fn pause_entry(&mut self, key: EntryKey) {
        if let Some(e) = self.entry_mut(key) {
            e.asked_to_run = false;
        }
        self.stop_entry(key);
    }

    /// Show an SSL torrent's peers another certificate from now on.
    fn set_certificate(&mut self, key: EntryKey, certificate: Option<&PeerCertificate>) {
        let access = Access::of(&self.torrent.info, certificate);
        // It starts again below, if it can.
        self.stop_entry(key);
        if let Some(e) = self.entry_mut(key) {
            e.access = access;
        }
        self.follow_certificates();
    }

    /// In an SSL torrent, stop the entries whose certificate has just expired, and start those
    /// that wait and have a good one now.
    fn follow_certificates(&mut self) {
        let now = SystemTime::now();
        let (mut stop, mut start) = (Vec::new(), false);
        for e in self.entries.iter_mut().filter(|e| e.asked_to_run) {
            match (e.paused, e.access.problem(now)) {
                (false, Some(_)) => stop.push(e.key),
                (true, None) => {
                    e.paused = false;
                    start = true;
                }
                _ => {}
            }
        }
        for key in stop {
            self.stop_entry(key);
        }
        if start {
            self.claim();
            self.announce();
            self.connect_more();
        }
    }

    /// Stop one entry: tell its trackers, and close its connections. Outbound peers stay
    /// candidates for whichever entry runs next.
    fn stop_entry(&mut self, key: EntryKey) {
        let Some(e) = self.entry_mut(key) else {
            return;
        };
        if e.paused {
            return;
        }
        e.paused = true;
        self.claim();
        self.send_stopped_for(key);
        let peers: Vec<PeerKey> = self
            .peers
            .iter()
            .filter(|(_, p)| p.entry == key)
            .map(|(k, _)| *k)
            .collect();
        self.close_peers(&peers);
    }

    /// The torrent's cap on piece data in memory: the tightest any entry sets.
    fn memory_limit(&self) -> Option<u64> {
        self.entries.iter().filter_map(|e| e.limits.memory).min()
    }

    fn max_peers(&self, entry: &Entry) -> usize {
        entry
            .limits
            .max_connections
            .unwrap_or(self.shared.config.max_peers_per_torrent)
    }

    /// Whether an entry runs and may have one more connection.
    fn has_room(&self, key: EntryKey) -> bool {
        self.entry(key).is_some_and(|e| {
            !e.paused && self.peers.values().filter(|p| p.entry == key).count() < self.max_peers(e)
        })
    }

    /// The entry a new connection would belong to: the one whose tracker named the peer if
    /// it runs, else the oldest running entry. Only one on the peer's kind of network will do.
    fn entry_for(&self, from: Option<EntryKey>, addr: &PeerAddr) -> Option<EntryKey> {
        let private = self.torrent.info.private;
        let fits = |e: &&Entry| !e.paused && e.route.speaks(addr, private);
        from.and_then(|k| self.entry(k))
            .filter(fits)
            .or_else(|| self.entries.iter().find(fits))
            .map(|e| e.key)
    }

    /// Take a unit of the session's, space's and group's connection counters, if all have
    /// room.
    fn connection_slots(&self, key: EntryKey) -> Option<Vec<Slot>> {
        let throttle = &self.entry(key)?.throttle;
        let mut slots = vec![self.shared.connections.try_acquire()?];
        for g in [throttle.space(), throttle.group()].into_iter().flatten() {
            slots.push(g.connections.try_acquire()?);
        }
        Some(slots)
    }

    /// Count a finished handshake in the session's and space's established counters, which
    /// have no limit.
    fn established_slots(&self, key: EntryKey) -> Vec<Slot> {
        let space = self.entry(key).and_then(|e| e.throttle.space());
        std::iter::once(&self.shared.established)
            .chain(space.as_ref().map(|s| &s.established))
            .filter_map(Counter::try_acquire)
            .collect()
    }

    fn connect_more(&mut self) {
        if !self.running() || self.picker.is_none() || self.stopping.is_some() {
            return;
        }
        let now = Instant::now();
        let mut deferred = Vec::new();
        let mut full: HashSet<EntryKey> = HashSet::new();
        // Being connected to on I2P, once somebody there is a candidate.
        let mut on_i2p = None;
        while let Some((addr, from)) = self.candidates.pop_front() {
            let ordinary = !addr.is_i2p();
            if !ordinary {
                let opening = |p: &&Peer| p.half_open.is_some() && p.addr.is_i2p();
                let count = || self.peers.values().filter(opening).count();
                if *on_i2p.get_or_insert_with(count) >= HALF_OPEN_EACH {
                    deferred.push((addr, from));
                    continue;
                }
            }
            let Some(entry) = self.entry_for(from, &addr) else {
                // It is on a network no running entry is on.
                deferred.push((addr, from));
                continue;
            };
            if full.contains(&entry) || !self.has_room(entry) {
                full.insert(entry);
                deferred.push((addr, from));
                if self
                    .entries
                    .iter()
                    .all(|e| e.paused || full.contains(&e.key))
                {
                    break;
                }
                continue;
            }
            if self.peers.values().any(|p| p.addr == addr) {
                continue;
            }
            if self.shared.filter.is_blocked(&addr.host()) {
                self.retry_at.insert(addr.clone(), now + RETRY_AFTER);
                deferred.push((addr, from));
                continue;
            }
            // Finished what we want (every piece, or every selected one): seeds and
            // peers that want nothing more have nothing for us.
            let complete = self.picker.as_ref().is_some_and(Picker::is_finished);
            if self.retry_at.get(&addr).is_some_and(|&at| now < at)
                || (complete && self.seed_addrs.contains(&addr))
            {
                deferred.push((addr, from));
                continue;
            }
            // While its network interfaces are down, or have no address of the peer's kind,
            // it waits.
            let Some(uplink) = self.uplink_to(entry, &addr) else {
                self.retry_at.insert(addr.clone(), now + RETRY_AFTER);
                deferred.push((addr, from));
                continue;
            };
            // Room under every connection limit, and the attempt rate allows one more?
            let Some(slots) = self.connection_slots(entry) else {
                self.candidates.push_front((addr, from));
                break;
            };
            let half_open = if ordinary {
                &self.shared.half_open
            } else {
                self.shared.i2p().half_open(&uplink)
            };
            let Some(half_open) = half_open.try_acquire() else {
                if ordinary {
                    self.candidates.push_front((addr, from));
                    break;
                }
                deferred.push((addr, from));
                on_i2p = Some(HALF_OPEN_EACH);
                continue;
            };
            if !self.shared.connect_rate.try_take(1) {
                self.candidates.push_front((addr, from));
                break;
            }
            let e = self.entry(entry).expect("checked");
            let (throttle, tls) = (e.throttle.clone(), e.access.tls().cloned());
            assert_eq!(
                tls.is_some(),
                self.torrent.info.ssl_cert.is_some(),
                "an entry runs only when it can meet its peers"
            );
            let key = self.shared.next_key();
            let on = self.on_uplink(entry, &uplink);
            let ours = self.our_handshake(&on);
            let lease = self.lease(entry, &uplink);
            let pieces = self.layout.piece_count();
            let mut peer = Peer::new(addr.clone(), entry, on, pieces, true, slots);
            peer.half_open = Some(half_open);
            let mut hint = peer::UtpHint::default();
            if let Some(addr) = addr.socket() {
                hint = self.utp_hints.remove(&addr).unwrap_or_default();
                peer.holepunched = hint == peer::UtpHint::Only;
                self.dial_on.remove(&addr);
            }
            // Only for a download: uploads stay on uTP.
            if !complete && hint != peer::UtpHint::Only && self.dials_tcp_first(&addr, &mut peer) {
                hint = peer::UtpHint::No;
            }
            let upgrade = self.info_hashes.get_v2().map(|v2| v2.truncated());
            let task = tokio::spawn(peer::run_outbound(
                addr,
                None,
                hint,
                ours,
                upgrade,
                tls,
                key,
                self.max_message,
                self.peer_tx.clone(),
                throttle,
                lease,
            ));
            peer.task = Some(task.abort_handle());
            self.peers.insert(key, peer);
            if !ordinary {
                on_i2p = on_i2p.map(|n| n + 1);
            }
        }
        self.candidates.extend(deferred);
    }

    /// The uplink to dial `addr` on for an entry: of those that are up and can reach it, the one
    /// with the fewest connections.
    fn uplink_to(&self, entry: EntryKey, addr: &PeerAddr) -> Option<Arc<Uplink>> {
        let private = self.torrent.info.private;
        let only = addr.socket().and_then(|a| self.dial_on.get(&a));
        self.entry(entry)?
            .route
            .uplinks(private)
            .iter()
            .filter(|u| only.is_none_or(|id| *id == u.id) && u.reaches(addr))
            .min_by_key(|u| {
                self.peers
                    .values()
                    .filter(|p| p.on.uplink.id == u.id)
                    .count()
            })
            .cloned()
    }

    fn on_uplink(&self, entry: EntryKey, uplink: &Arc<Uplink>) -> On {
        let private = self.torrent.info.private;
        let route = &self.entry(entry).expect("checked").route;
        On {
            uplink: uplink.clone(),
            our_id: route.identity_on(uplink, private).peer_id,
        }
    }

    /// The right of an entry to use an uplink, as it is now.
    fn lease(&self, entry: EntryKey, uplink: &Arc<Uplink>) -> Lease {
        self.shared
            .lease(uplink, &self.tenant(entry), self.torrent.info.private)
    }

    fn tenant(&self, entry: EntryKey) -> Arc<Tenant> {
        self.entry(entry)
            .map_or_else(Arc::default, |e| e.tenant.clone())
    }

    /// Tell the session where the torrent may be found, now that its entries have changed.
    fn claim(&mut self) {
        // Once one of them gives the torrent away as ours, it is given away for all of them.
        let apart = self.entries.iter().any(|e| e.tenant.via() != Via::I2p);
        let mut moved = false;
        for e in self.entries.iter().filter(|_| apart) {
            if e.tenant.via() == Via::I2p {
                e.tenant.set_via(Via::I2pApart);
                moved = true;
            }
        }
        let claims: Vec<_> = (self.entries.iter().filter(|e| !e.paused))
            .map(|e| Claim {
                tenant: e.tenant.clone(),
                tls: e.access.tls().cloned(),
            })
            .collect();
        for c in &claims {
            self.shared.i2p().want(c.tenant.via());
        }
        *self.claims.lock().expect("claims poisoned") = claims;
        if moved {
            self.entries_moved();
        }
    }

    /// An entry is in another space, or on other networks: end what it has open elsewhere.
    fn entries_moved(&mut self) {
        self.shared.recheck_leases();
        self.follow_routes();
    }

    /// Follow what the entries' spaces use now: close what is on an interface they don't use,
    /// and on a new one look for peers at once. Trackers there don't know our address, and
    /// failing to reach a peer from the old one said nothing about the peer.
    fn follow_routes(&mut self) {
        self.routes.mark_unchanged();
        let routes = self.shared.routes();
        let now = Instant::now();
        let mut goodbyes = Vec::new();
        let mut changed = false;
        for e in &mut self.entries {
            let route = e.tenant.route(&routes);
            if Arc::ptr_eq(route, &e.route) {
                continue;
            }
            changed = true;
            e.route = route.clone();
            let totals = e.totals();
            let out = e.voices.fit(route, now, totals);
            if !e.paused {
                goodbyes.extend(out.into_iter().map(|o| (e.key, o)));
            }
        }
        if !changed {
            return;
        }
        for (key, out) in goodbyes {
            self.spawn_announce(key, out);
        }
        for e in &self.entries {
            self.leave_other_trackers(e.key);
        }
        let private = self.torrent.info.private;
        let stale: Vec<PeerKey> = self
            .peers
            .iter()
            .filter(|(_, p)| {
                self.entry(p.entry)
                    .is_none_or(|e| !e.route.allows(p.on.uplink.id, private))
            })
            .map(|(k, _)| *k)
            .collect();
        self.close_peers(&stale);
        self.retry_at.clear();
        self.dial_on.clear();
        // Another network may do better, or worse.
        self.tcp_tries.clear();
        self.announce();
        self.connect_more();
        self.publish_stats();
    }

    fn our_handshake(&self, on: &On) -> Handshake {
        peer::our_handshake(
            self.short_hash,
            on.our_id,
            self.info_hashes.get_v2().is_some(),
            self.shared.config.dht.is_some() && !on.uplink.is_overlay(),
        )
    }

    fn accept(&mut self, incoming: Incoming) {
        let Incoming {
            stream,
            handshake,
            link,
            tls,
            addr,
            way,
            met: introduced,
        } = incoming;
        if !self.running() || self.picker.is_none() {
            return;
        }
        // An SSL torrent's peer belongs to whoever showed it the certificate, and never came
        // without TLS.
        let met = |e: &Entry| match (e.access.tls(), &tls) {
            (None, None) => true,
            (Some(ours), Some(shown)) => Arc::ptr_eq(ours, shown),
            _ => false,
        };
        // Incoming peers are the oldest running entry's, or the next one with room, of those
        // that use the interface it came in on. One that a tracker introduced is the entry's
        // that announced there.
        let private = self.torrent.info.private;
        let Some(entry) = self
            .entries
            .iter()
            .filter(|e| e.route.allows(way.uplink.id, private) && met(e))
            .filter(|e| introduced.is_none_or(|m| m.entry == Some(e.key) && e.route.webrtc))
            .map(|e| e.key)
            .find(|&k| self.has_room(k))
        else {
            return;
        };
        let Some(slots) = self.connection_slots(entry) else {
            return;
        };
        let throttle = self.entry(entry).expect("has room").throttle.clone();
        let key = self.shared.next_key();
        let mut on = self.on_uplink(entry, &way.uplink);
        let ours = if let Some(met) = introduced {
            on.our_id = met.our_id;
            None
        } else {
            // Answer with the hash the peer asked for: v1, or truncated v2 for a v2 swarm.
            let mut ours = self.our_handshake(&on);
            ours.info_hash = handshake.info_hash;
            Some(ours)
        };
        let lease = Lease {
            generation: way.generation,
            webrtc: introduced.is_some(),
            ..self.lease(entry, &way.uplink)
        };
        let outbound = introduced.is_some_and(|m| m.offered);
        let pieces = self.layout.piece_count();
        let mut peer = Peer::new(addr, entry, on, pieces, outbound, slots);
        let task = tokio::spawn(peer::run_inbound(
            stream,
            handshake,
            link,
            ours,
            key,
            self.max_message,
            self.peer_tx.clone(),
            throttle,
            lease,
        ));
        peer.task = Some(task.abort_handle());
        self.peers.insert(key, peer);
    }

    /// Close every connection. Outbound peers stay candidates, so resuming dials them
    /// again straight away.
    fn shutdown_peers(&mut self) {
        let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
        self.close_peers(&keys);
    }

    /// Close these connections. Outbound peers go back to the candidates (no longer tied
    /// to an entry), so whichever entry runs next can dial them straight away.
    fn close_peers(&mut self, keys: &[PeerKey]) {
        for &key in keys {
            if let Some(p) = self.peers.get(&key) {
                p.close();
                // One still being dialed has nobody to tell.
                if let Some(task) = p.task.as_ref().filter(|_| p.tx.is_none()) {
                    task.abort();
                }
                if p.outbound && p.addr.dialable() {
                    self.retry_at.remove(&p.addr);
                    self.candidates.push_back((p.addr.clone(), None));
                }
            }
            self.drop_peer(key);
        }
    }

    fn drop_peer(&mut self, key: PeerKey) {
        let Some(peer) = self.peers.remove(&key) else {
            return;
        };
        self.to_tcp.take_if(|m| m.key() == key);
        if let Some(picker) = self.picker.as_mut() {
            picker.peer_gone(key);
            if peer.is_seed {
                picker.peer_seed_removed();
            } else {
                picker.peer_bitfield_lost(&peer.has);
            }
        }
    }

    // ----- peer events --------------------------------------------------------------------

    fn handle_peer(&mut self, key: PeerKey, event: PeerEvent) {
        match event {
            PeerEvent::Ready {
                reserved,
                peer_id,
                link,
                tx,
                buffers,
            } => {
                if let Some(p) = self.peers.get_mut(&key) {
                    // An SSL torrent's peers and those behind a NAT stay on what they have.
                    let could_move = self.shared.config.utp_to_tcp
                        && link.utp.is_some()
                        && !p.holepunched
                        && !p.moved
                        && !self.tcp_tries.contains_key(&p.addr)
                        && self.torrent.info.ssl_cert.is_none();
                    p.watch = could_move.then(Box::default);
                    p.link = link;
                    p.buffers = Some(buffers);
                    if let Some(waiting) = self.by_hand.remove(&p.addr) {
                        let _ = waiting.send(Ok(()));
                    }
                }
                self.move_answered(key);
                self.on_ready(key, reserved, peer_id, tx);
            }
            PeerEvent::Message(m) => {
                if let Err(reason) = self.on_message(key, m) {
                    tracing::debug!(key, %reason, "dropping peer");
                    if let Some(p) = self.peers.get(&key) {
                        p.close();
                    }
                    self.drop_peer(key);
                }
                self.continue_move();
            }
            PeerEvent::Sent { bytes } => {
                if let Some(p) = self.peers.get_mut(&key) {
                    p.unsent = p.unsent.saturating_sub(bytes);
                    self.issue_reads(key);
                }
            }
            PeerEvent::Closed { reason } => {
                if self.finish_move(key) {
                    return;
                }
                let refused = self.move_failed(key, &reason);
                if let Some(p) = self.peers.get(&key) {
                    tracing::debug!(key, addr = %p.addr, %reason, "peer closed");
                    if p.outbound && p.addr.dialable() {
                        if let Some(waiting) = self.by_hand.remove(&p.addr) {
                            let _ = waiting.send(Err(reason));
                        }
                        let candidate = (p.addr.clone(), Some(p.entry));
                        if refused {
                            // It was fine with uTP, so no wait.
                            self.retry_at.remove(&p.addr);
                            self.candidates.push_front(candidate);
                        } else {
                            // Never reached: back off longer than after a normal close.
                            let wait = if p.tx.is_none() {
                                RETRY_AFTER
                            } else {
                                RECONNECT_AFTER
                            };
                            self.retry_at.insert(p.addr.clone(), Instant::now() + wait);
                            self.candidates.push_back(candidate);
                        }
                    }
                }
                let unreached = self
                    .peers
                    .get(&key)
                    .filter(|p| p.outbound && p.tx.is_none())
                    .and_then(|p| p.addr.socket());
                self.drop_peer(key);
                if let Some(addr) = unreached {
                    self.ask_introducer(addr);
                }
                self.connect_more();
            }
        }
    }

    /// Whether connection `key`, just ready with `peer_id`, should stay when the same peer
    /// is already connected (a holepunch has both ends dial at once). One of an inbound
    /// and an outbound pair goes: the connection started by the end with the lower peer
    /// id stays, so both ends close the same one. A second connection the same way round
    /// goes. The other one is closed here when this one wins.
    ///
    /// A WebRTC connection costs more than any other, so it is the one that goes. Of two, the
    /// second goes, as in web browsers' clients.
    fn keep_duplicate(&mut self, key: PeerKey, peer_id: PeerId) -> bool {
        let Some(this) = self.peers.get(&key) else {
            return false;
        };
        let (host, outbound) = (this.addr.host(), this.outbound);
        let (our_id, uplink) = (this.on.our_id, this.on.uplink.id);
        let webrtc = this.link.transport == Transport::WebRtc;
        let Some((&other, other_outbound, other_uplink, other_webrtc)) = self
            .peers
            .iter()
            .find(|(k, p)| {
                **k != key && p.tx.is_some() && p.peer_id == Some(peer_id) && p.addr.host() == host
            })
            .map(|(k, p)| {
                let webrtc = p.link.transport == Transport::WebRtc;
                (k, p.outbound, p.on.uplink.id, webrtc)
            })
        else {
            return true;
        };
        // Over two of our addresses, the other end takes us for two peers and closes neither.
        let alike = outbound == other_outbound || uplink != other_uplink;
        if webrtc || (alike && !other_webrtc) {
            return false;
        }
        let keep_ours = our_id.0 < peer_id.0;
        if outbound != keep_ours && !other_webrtc {
            tracing::debug!(key, "closing a second connection to the same peer");
            return false;
        }
        tracing::debug!(key = other, "closing a second connection to the same peer");
        if let Some(p) = self.peers.get(&other) {
            p.close();
        }
        self.drop_peer(other);
        true
    }

    fn on_ready(
        &mut self,
        key: PeerKey,
        reserved: apitorrent_wire::Reserved,
        peer_id: PeerId,
        tx: mpsc::UnboundedSender<PeerCmd>,
    ) {
        if self.picker.is_none() {
            let _ = tx.send(PeerCmd::Close);
            return;
        }
        if !self.keep_duplicate(key, peer_id) {
            // Gone now, so its close isn't taken for a failed dial.
            let _ = tx.send(PeerCmd::Close);
            self.drop_peer(key);
            return;
        }
        // Brought up to date first, so this peer hears the same as the others.
        self.sync_upload_only();
        let have = self.picker.as_ref().expect("checked").have().clone();
        let established = self
            .peers
            .get(&key)
            .map(|p| self.established_slots(p.entry))
            .unwrap_or_default();
        let Some(peer) = self.peers.get_mut(&key) else {
            let _ = tx.send(PeerCmd::Close);
            return;
        };
        peer.tx = Some(tx);
        peer.half_open = None;
        peer.established = established;
        peer.peer_id = Some(peer_id);
        peer.fast = reserved.fast();
        peer.v2 = reserved.v2();
        peer.our_reqq = OUR_REQQ;
        // Tell DHT-capable peers where our DHT listens (BEP 5). Not for private torrents:
        // their peers come only from the tracker.
        if reserved.dht()
            && !self.torrent.info.private
            && let Some(port) = peer
                .on
                .uplink
                .dht()
                .as_ref()
                .and_then(crate::session::dht_port)
        {
            peer.send(Message::Port(port));
        }
        if reserved.extension_protocol() {
            let hidden = peer.on.uplink.is_overlay();
            let mut ext = ExtensionHandshake {
                // Peers on I2P learn no more about us than they need.
                client: (!hidden).then(|| self.shared.config.client_name.clone()),
                request_queue: Some(OUR_REQQ),
                metadata_size: Some(self.torrent.info.raw_len() as u64),
                upload_only: self.told_upload_only,
                listen_port: peer.addr.socket().map(|_| peer.on.uplink.port()),
                your_ip: peer.addr.ip(),
                ..Default::default()
            };
            ext.extensions
                .insert(names::UT_METADATA.to_owned(), OUR_UT_METADATA);
            // No peer exchange for private torrents (BEP 27): peers come from the tracker.
            if !self.torrent.info.private {
                let (name, id) = pex_with(&peer.addr);
                ext.extensions.insert(name.to_owned(), id);
            }
            ext.extensions
                .insert(names::UPLOAD_ONLY.to_owned(), OUR_UPLOAD_ONLY);
            ext.extensions
                .insert(names::LT_DONTHAVE.to_owned(), OUR_LT_DONTHAVE);
            if !hidden {
                ext.extensions
                    .insert(names::UT_HOLEPUNCH.to_owned(), OUR_UT_HOLEPUNCH);
            }
            peer.send(Message::Extended {
                id: 0,
                payload: Bytes::from(ext.encode()),
            });
        }
        let super_seeding = self.super_seed && have.is_full();
        if super_seeding {
            // Nothing yet: the pieces on offer follow as `have`s.
            if peer.fast {
                peer.send(Message::HaveNone);
            }
        } else if peer.fast && have.is_full() {
            peer.send(Message::HaveAll);
        } else if peer.fast && have.none_set() {
            peer.send(Message::HaveNone);
        } else if !have.none_set() {
            peer.send(Message::Bitfield(Bytes::copy_from_slice(have.as_bytes())));
        }
        if super_seeding {
            self.superseed_offer(key);
        }
        self.publish_stats();
    }

    fn on_message(&mut self, key: PeerKey, m: Message) -> Result<(), Text> {
        let n = self.layout.piece_count();
        let Some(picker) = self.picker.as_mut() else {
            return Ok(());
        };
        let Some(peer) = self.peers.get_mut(&key) else {
            return Ok(());
        };
        match m {
            Message::KeepAlive | Message::Suggest(_) | Message::Unknown { .. } => {}
            Message::Bitfield(bytes) => {
                let has =
                    Bitfield::from_bytes(&bytes, n).ok_or_else(|| text!("invalid bitfield"))?;
                set_peer_has(picker, peer, has);
                // Offers made before the bitfield came may be pieces it already had.
                let had = peer.has.clone();
                peer.offered.retain(|&p| !had.get(p));
                self.update_interest(key);
                self.superseed_offer(key);
            }
            Message::HaveAll => {
                if !peer.fast {
                    return Err(text!("have_all without the fast extension"));
                }
                set_peer_has(picker, peer, Bitfield::full(n));
                peer.offered.clear();
                self.update_interest(key);
            }
            Message::HaveNone => {
                if !peer.fast {
                    return Err(text!("have_none without the fast extension"));
                }
            }
            Message::Have(piece) => {
                if piece >= n {
                    return Err(text!(
                        "have for piece {piece} of {pieces}",
                        piece,
                        pieces = n
                    ));
                }
                if !peer.is_seed && peer.has.set(piece) {
                    picker.peer_has(piece);
                    if picker.is_wanted(piece) {
                        peer.wanted += 1;
                    }
                    if peer.has.is_full() {
                        picker.peer_bitfield_lost(&peer.has);
                        picker.peer_seed_added();
                        peer.is_seed = true;
                    }
                }
                self.update_interest(key);
                self.superseed_done(key, piece);
            }
            Message::Choke => {
                peer.peer_choking = true;
                if !peer.fast {
                    for b in peer.requests.drain() {
                        picker.request_failed(key, &b);
                    }
                }
            }
            Message::Unchoke => {
                peer.peer_choking = false;
                self.fill_requests(key);
            }
            Message::Interested => {
                peer.peer_interested = true;
                self.maybe_unchoke(key);
            }
            Message::NotInterested => {
                peer.peer_interested = false;
                // A super-seeded peer that wants nothing more has what it was shown (a
                // client that leaves out `have`s for pieces it thinks we have says so only
                // this way): show it more.
                let had_offers = !peer.offered.is_empty();
                if had_offers && self.super_seeding() {
                    if let Some(p) = self.peers.get_mut(&key) {
                        p.offered.clear();
                    }
                    self.superseed_offer(key);
                }
            }
            Message::Request(block) => self.on_request(key, block)?,
            Message::Cancel(block) => {
                // A queued request is dropped, and a read in flight isn't sent when it
                // ends; anything already handed to the connection is gone. With the Fast
                // extension every request gets an answer (BEP 6): here, a reject.
                if let Some(i) = peer.upload_queue.iter().position(|b| *b == block) {
                    peer.upload_queue.remove(i);
                    if peer.fast {
                        peer.send(Message::Reject(block));
                    }
                } else if peer.reading > 0 && peer.cancelled.len() < peer.reading {
                    peer.cancelled.insert(block);
                }
            }
            Message::Reject(block) => {
                if !peer.fast {
                    return Err(text!("reject without the fast extension"));
                }
                if peer.requests.remove(&block) {
                    picker.request_failed(key, &block);
                }
            }
            Message::AllowedFast(_) => {}
            Message::Piece {
                piece,
                offset,
                data,
            } => self.on_piece(key, piece, offset, &data),
            Message::Port(port) => {
                if let (Some(dht), Some(ip)) = (peer.on.uplink.dht(), peer.addr.ip())
                    && port != 0
                    && !self.torrent.info.private
                {
                    dht.add_node(SocketAddr::new(ip, port));
                }
            }
            Message::Extended { id: 0, payload } => {
                let ext = ExtensionHandshake::decode(&payload)
                    .map_err(|e| text!("bad extension handshake"; e))?;
                if let (Some(theirs), Some(ours)) = (peer.addr.ip(), ext.your_ip) {
                    peer.on.uplink.sources();
                    peer.on.uplink.reach.peer_says(theirs, ours);
                }
                peer.upload_only = ext.upload_only;
                peer.extensions = Some(ext);
                self.update_interest(key);
            }
            Message::Extended {
                id: OUR_UPLOAD_ONLY,
                payload,
            } => {
                peer.upload_only = extended::decode_upload_only(&payload)
                    .map_err(|e| text!("bad upload_only message"; e))?;
                self.update_interest(key);
            }
            Message::Extended {
                id: OUR_UT_HOLEPUNCH,
                payload,
            } => {
                let msg = HolepunchMessage::decode(&payload)
                    .map_err(|e| text!("bad ut_holepunch message"; e))?;
                self.on_holepunch(key, msg);
            }
            Message::Extended {
                id: OUR_LT_DONTHAVE,
                payload,
            } => {
                let piece = extended::decode_dont_have(&payload)
                    .map_err(|e| text!("bad lt_donthave message"; e))?;
                if piece >= n {
                    return Err(text!(
                        "lt_donthave for piece {piece} of {pieces}",
                        piece,
                        pieces = n
                    ));
                }
                self.peer_lost_piece(key, piece);
            }
            Message::Extended {
                id: OUR_UT_METADATA,
                payload,
            } => {
                let msg = MetadataMessage::decode(&payload)
                    .map_err(|e| text!("bad ut_metadata message"; e))?;
                self.on_metadata_message(key, &msg);
            }
            // Peers pass on only peers of their own network. Otherwise one could have us connect
            // to an address of its choice on the other, and see who comes.
            Message::Extended {
                id: OUR_I2P_PEX,
                payload,
            } => {
                let from_there = peer.addr.is_i2p();
                let room = if from_there && !self.torrent.info.private {
                    MOST_BY_I2P_PEX.saturating_sub(self.known_on_i2p(MOST_BY_I2P_PEX))
                } else {
                    0
                };
                if room > 0 {
                    let pex = I2pPexMessage::decode(&payload)
                        .map_err(|e| text!("bad i2p_pex message"; e))?;
                    let added = pex.added.into_iter().map(|(a, _)| DestHash(a).into());
                    let new = added.filter(|a| !self.known.contains(a));
                    let new: Vec<PeerAddr> = new.take(room.min(MOST_IN_I2P_PEX)).collect();
                    if !new.is_empty() {
                        self.add_candidates(new, None);
                        self.connect_more();
                    }
                }
            }
            Message::Extended {
                id: OUR_UT_PEX,
                payload,
            } => {
                if !self.torrent.info.private && !peer.addr.is_i2p() {
                    let pex =
                        PexMessage::decode(&payload).map_err(|e| text!("bad ut_pex message"; e))?;
                    let mut added = Vec::with_capacity(pex.added.len());
                    for (addr, flags) in pex.added {
                        // Kept only for peers we haven't dialed yet, and dropped at the dial.
                        if !self.known.contains(&addr.into())
                            && self.utp_hints.len() < MAX_UTP_HINTS
                        {
                            let hint = if flags.supports_utp() {
                                peer::UtpHint::Yes
                            } else {
                                peer::UtpHint::No
                            };
                            self.utp_hints.insert(addr, hint);
                        }
                        // The latest peer to name it is the one to ask.
                        if flags.supports_holepunch()
                            && (self.introducers.len() < MAX_UTP_HINTS
                                || self.introducers.contains_key(&addr))
                        {
                            self.introducers.insert(addr, key);
                        }
                        added.push(addr.into());
                    }
                    self.add_candidates(added, None);
                    self.connect_more();
                }
            }
            Message::Extended { .. } => {}
            Message::HashRequest(r) => self.on_hash_request(key, r),
            Message::Hashes { request, hashes } => self.on_hashes(key, &request, &hashes),
            Message::HashReject(r) => self.on_hash_reject(key, &r),
        }
        Ok(())
    }

    /// Answer a peer's request for a piece of the info dictionary (BEP 9).
    fn on_metadata_message(&mut self, key: PeerKey, msg: &MetadataMessage) {
        let &MetadataMessage::Request { piece } = msg else {
            // We have the metadata; data and rejects from others mean nothing to us.
            return;
        };
        let past_the_end =
            piece as usize >= self.torrent.info.raw_len().div_ceil(METADATA_PIECE_LEN);
        if past_the_end || self.info_wanted.len() >= INFO_WAITING {
            self.send_metadata(key, piece, None);
            return;
        }
        self.info_asked = Some(Instant::now());
        self.sync_info();
        if let Some(raw) = self.torrent.info.raw_in_memory() {
            self.send_metadata(key, piece, Some(&raw));
            return;
        }
        self.info_wanted.push((key, piece));
        if self.info_wanted.len() == 1 {
            let (torrent, tx) = (self.torrent.clone(), self.tx.clone());
            tokio::task::spawn_blocking(move || {
                let raw = torrent.info.raw().map_err(Text::from);
                let _ = tx.blocking_send(ActorMsg::InfoRead(raw));
            });
        }
    }

    fn on_info_read(&mut self, result: &Result<Arc<RawInfo>, Text>) {
        if let Err(e) = result {
            tracing::error!(torrent = %self.info_hashes.id_string(), error = %e, "could not read the metadata a peer asked for");
        }
        for (key, piece) in std::mem::take(&mut self.info_wanted) {
            self.send_metadata(key, piece, result.as_ref().ok().map(|raw| &**raw));
        }
    }

    /// Keep the info dictionary in memory while pieces are being checked against it or peers
    /// ask for it, and let go of it otherwise.
    fn sync_info(&mut self) {
        let checking = self.picker.is_none() && self.error.is_none();
        let downloading = self.running() && self.picker.as_ref().is_some_and(|p| !p.is_finished());
        let asked = self
            .info_asked
            .is_some_and(|at| at.elapsed() < INFO_LINGERS);
        if !(checking || downloading || asked) {
            self.info_kept = None;
        } else if self.info_kept.is_none() {
            self.info_kept = Some(self.torrent.info.keep());
        }
    }

    /// Send a peer a piece of the info dictionary, or refuse it.
    fn send_metadata(&self, key: PeerKey, piece: u32, raw: Option<&RawInfo>) {
        let Some(peer) = self.peers.get(&key) else {
            return;
        };
        let Some(their_id) = peer
            .extensions
            .as_ref()
            .and_then(|e| e.id_of(names::UT_METADATA))
        else {
            return;
        };
        let start = piece as usize * METADATA_PIECE_LEN;
        let reply = match raw {
            Some(raw) if start < raw.len() => {
                let end = (start + METADATA_PIECE_LEN).min(raw.len());
                MetadataMessage::Data {
                    piece,
                    total_size: raw.len() as u64,
                    data: Bytes::copy_from_slice(&raw[start..end]),
                }
            }
            _ => MetadataMessage::Reject { piece },
        };
        peer.send(Message::Extended {
            id: their_id,
            payload: Bytes::from(reply.encode()),
        });
    }

    /// The address a peer accepts connections on: its own for outbound connections and on I2P,
    /// or the listen port from its extension handshake for inbound ones.
    fn reachable_addr(peer: &Peer) -> Option<PeerAddr> {
        match &peer.addr {
            PeerAddr::Ip(addr) if !peer.outbound => {
                let port = peer.extensions.as_ref()?.listen_port?;
                Some(SocketAddr::new(addr.ip(), port).into())
            }
            // A browser is only reached through a tracker.
            PeerAddr::WebRtc(_) => None,
            addr => Some(addr.clone()),
        }
    }

    /// Tell each peer that supports it which peers we're connected to on its network (BEP 11):
    /// what's new since the last message, and what went away.
    fn send_pex(&mut self) {
        if self.torrent.info.private {
            return;
        }
        // What we know first-hand about each peer we pass on (BEP 11 flags).
        let connected: HashMap<PeerAddr, PexFlags> = self
            .peers
            .values()
            .filter(|p| p.tx.is_some())
            .filter_map(|p| {
                let mut flags = 0;
                // On I2P they all are, and nobody says so.
                if p.link.encrypted && !p.addr.is_i2p() {
                    flags |= 0x01;
                }
                if p.is_seed {
                    flags |= 0x02;
                }
                if p.link.transport == Transport::Utp {
                    flags |= 0x04;
                }
                if p.extensions
                    .as_ref()
                    .is_some_and(|e| e.id_of(names::UT_HOLEPUNCH).is_some())
                {
                    // We can introduce others to it.
                    flags |= 0x08;
                }
                if p.outbound {
                    // We reached it, so it accepts incoming connections.
                    flags |= 0x10;
                }
                Some((Self::reachable_addr(p)?, PexFlags(flags)))
            })
            .collect();
        for peer in self.peers.values_mut() {
            let Some(id) = peer
                .extensions
                .as_ref()
                .and_then(|e| e.id_of(pex_with(&peer.addr).0))
            else {
                continue;
            };
            let me = Self::reachable_addr(peer);
            let i2p = peer.addr.is_i2p();
            let current: HashSet<PeerAddr> = connected
                .keys()
                .filter(|a| a.is_i2p() == i2p && Some(*a) != me.as_ref())
                .cloned()
                .collect();
            let added: Vec<(PeerAddr, PexFlags)> = current
                .difference(&peer.pex_sent)
                .take(PexMessage::MAX_PEERS)
                .map(|a| (a.clone(), connected[a]))
                .collect();
            let dropped: Vec<PeerAddr> = peer
                .pex_sent
                .difference(&current)
                .take(PexMessage::MAX_PEERS)
                .cloned()
                .collect();
            if added.is_empty() && dropped.is_empty() {
                continue;
            }
            for (a, _) in &added {
                peer.pex_sent.insert(a.clone());
            }
            for a in &dropped {
                peer.pex_sent.remove(a);
            }
            let payload = Bytes::from(encode_pex(&added, &dropped));
            peer.send(Message::Extended { id, payload });
        }
    }

    /// Tell peers when our `upload_only` changes: we finished what we want, or more was
    /// selected, or super-seeding started or stopped (a super-seed still hands out
    /// pieces). libtorrent's extension message, to peers that take it.
    fn sync_upload_only(&mut self) {
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        let now = picker.is_finished() && !self.super_seed;
        if now == self.told_upload_only {
            return;
        }
        self.told_upload_only = now;
        for peer in self.peers.values() {
            if let Some(id) = peer
                .extensions
                .as_ref()
                .and_then(|e| e.id_of(names::UPLOAD_ONLY))
            {
                peer.send(Message::Extended {
                    id,
                    payload: Bytes::from(extended::encode_upload_only(now)),
                });
            }
        }
    }

    /// We no longer have `piece` (its file was deselected and dropped): peers that were
    /// told we had it hear otherwise (libtorrent's `lt_donthave`), so they stop asking.
    fn piece_dropped(&self, piece: u32) {
        for peer in self.peers.values() {
            if let Some(id) = peer
                .extensions
                .as_ref()
                .and_then(|e| e.id_of(names::LT_DONTHAVE))
            {
                peer.send(Message::Extended {
                    id,
                    payload: Bytes::from(extended::encode_dont_have(piece)),
                });
            }
        }
    }

    /// Whether we take part in holepunching (BEP 55) for this torrent: only when it is
    /// public (a private torrent's peers come only from its tracker, BEP 27).
    fn holepunching(&self) -> bool {
        !self.torrent.info.private
    }

    /// The id peer `key` takes `ut_holepunch` messages on, if it offered the extension.
    fn holepunch_id(&self, key: PeerKey) -> Option<u8> {
        self.peers
            .get(&key)
            .filter(|p| p.tx.is_some())?
            .extensions
            .as_ref()?
            .id_of(names::UT_HOLEPUNCH)
    }

    fn send_holepunch(&self, key: PeerKey, msg: HolepunchMessage) {
        if let (Some(id), Some(peer)) = (self.holepunch_id(key), self.peers.get(&key)) {
            peer.send(Message::Extended {
                id,
                payload: Bytes::from(msg.encode()),
            });
        }
    }

    /// Dialing `addr` failed. If a peer told us of it as holepunch-capable and is still
    /// connected, ask it to introduce us, once (libtorrent does this after a failed
    /// connect too). Both ends then dial each other over uTP at once.
    fn ask_introducer(&mut self, addr: SocketAddr) {
        if !self.holepunching() || self.punched.contains(&addr) {
            return;
        }
        let Some(&via) = self.introducers.get(&addr) else {
            return;
        };
        if self.holepunch_id(via).is_none() || !self.dials_utp(via, addr) {
            return;
        }
        if self.punched.len() >= MAX_UTP_HINTS {
            self.punched.clear();
        }
        self.punched.insert(addr);
        tracing::debug!(%addr, "asking a peer to introduce us (holepunch)");
        self.send_holepunch(via, HolepunchMessage::Rendezvous(addr));
    }

    /// Whether `addr` can be dialed over uTP on the uplink peer `key` is on.
    fn dials_utp(&self, key: PeerKey, addr: SocketAddr) -> bool {
        self.peers
            .get(&key)
            .is_some_and(|p| p.on.uplink.dialer.utp_for(addr).is_some())
    }

    /// Where another peer should dial `peer` for a holepunch: over uTP its connection's
    /// own address (the NAT's mapping of its uTP socket), else its listen port.
    fn holepunch_addr(peer: &Peer) -> Option<SocketAddr> {
        if peer.link.transport == Transport::Utp {
            peer.addr.socket()
        } else {
            let listening = Self::reachable_addr(peer).and_then(|a| a.socket());
            listening.or(peer.addr.socket())
        }
    }

    fn on_holepunch(&mut self, key: PeerKey, msg: HolepunchMessage) {
        // BEP 55: ignore holepunch messages from peers that didn't offer the extension.
        if !self.holepunching() || self.holepunch_id(key).is_none() {
            return;
        }
        match msg {
            HolepunchMessage::Rendezvous(target) => {
                let Some(asker) = Self::holepunch_addr(&self.peers[&key]) else {
                    return;
                };
                let target = SocketAddr::new(target.ip().to_canonical(), target.port());
                let found = self.peers.iter().find(|(_, p)| {
                    p.tx.is_some()
                        && (p.addr == target || Self::reachable_addr(p) == Some(target.into()))
                });
                let reply = match found {
                    None => Err(HolepunchError::NotConnected),
                    Some((&k, _)) if k == key => Err(HolepunchError::NoSelf),
                    Some((&k, _)) if self.holepunch_id(k).is_none() => {
                        Err(HolepunchError::NoSupport)
                    }
                    Some((&k, p)) => Self::holepunch_addr(p)
                        .map(|a| (k, a))
                        .ok_or(HolepunchError::NotConnected),
                };
                match reply {
                    Ok((other, other_addr)) => {
                        tracing::debug!(from = %asker, to = %other_addr, "introducing peers (holepunch)");
                        self.send_holepunch(other, HolepunchMessage::Connect(asker));
                        self.send_holepunch(key, HolepunchMessage::Connect(other_addr));
                    }
                    Err(e) => self.send_holepunch(key, HolepunchMessage::Error(target, e)),
                }
            }
            HolepunchMessage::Connect(addr) => {
                let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
                if !self.dials_utp(key, addr)
                    || self.peers.values().any(|p| p.addr == addr)
                    || self.shared.filter.is_blocked(&addr.ip().into())
                {
                    return;
                }
                tracing::debug!(%addr, "dialing an introduced peer over uTP (holepunch)");
                // Now: the other end is dialing us at the same moment.
                self.utp_hints.insert(addr, peer::UtpHint::Only);
                if self.dial_on.len() < MAX_UTP_HINTS {
                    self.dial_on.insert(addr, self.peers[&key].on.uplink.id);
                }
                let addr = PeerAddr::from(addr);
                self.retry_at.remove(&addr);
                self.known.insert(addr.clone());
                self.candidates.push_front((addr, None));
                self.connect_more();
            }
            HolepunchMessage::Error(addr, e) => {
                tracing::debug!(%addr, error = ?e, "holepunch refused");
            }
        }
    }

    /// Peer `key` says it no longer has `piece`.
    fn peer_lost_piece(&mut self, key: PeerKey, piece: u32) {
        let (Some(picker), Some(peer)) = (self.picker.as_mut(), self.peers.get_mut(&key)) else {
            return;
        };
        if peer.is_seed {
            // A seed no more: count its pieces one by one from here.
            picker.peer_seed_removed();
            peer.is_seed = false;
            picker.peer_bitfield(&peer.has);
        }
        if peer.has.clear(piece) {
            picker.peer_lost(piece);
            if picker.is_wanted(piece) {
                peer.wanted = peer.wanted.saturating_sub(1);
            }
        }
        let gone: Vec<BlockRef> = peer
            .requests
            .iter()
            .filter(|b| b.piece == piece)
            .copied()
            .collect();
        for block in gone {
            peer.requests.remove(&block);
            peer.send(Message::Cancel(block));
            picker.request_failed(key, &block);
        }
        self.update_interest(key);
    }

    fn update_interest(&mut self, key: PeerKey) {
        let asks = !self.asks_for_nothing();
        let Some(peer) = self.peers.get_mut(&key) else {
            return;
        };
        let interested = peer.wanted > 0 && asks;
        if interested != peer.am_interested {
            peer.am_interested = interested;
            peer.send(if interested {
                Message::Interested
            } else {
                Message::NotInterested
            });
        }
        if interested && !peer.peer_choking {
            self.fill_requests(key);
        }
        // Two seeds have nothing to give each other, nor do two peers that both want
        // nothing more (BEP 21's partial seeds included).
        if let (Some(picker), Some(peer)) = (self.picker.as_ref(), self.peers.get(&key))
            && (picker.have().is_full() || picker.is_finished())
            && (peer.is_seed || peer.upload_only)
        {
            // Kept as a candidate: if files are selected again, we'll want it back.
            if peer.addr.dialable() {
                self.seed_addrs.insert(peer.addr.clone());
            }
            peer.close();
        }
    }

    /// Stop asking for data, or go on. A peer that isn't asked for anything is told we
    /// aren't interested, so it can give its slot to someone else.
    fn set_holding(&mut self, on: bool) {
        if std::mem::replace(&mut self.holding, on) != on {
            self.update_all_interest();
        }
    }

    fn update_all_interest(&mut self) {
        let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
        for key in keys {
            self.update_interest(key);
        }
    }

    fn fill_requests(&mut self, key: PeerKey) {
        if self.asks_for_nothing() || self.to_tcp.as_ref().is_some_and(|m| m.holds(key)) {
            return;
        }
        let memory_limit = self.memory_limit();
        let (Some(picker), Some(peer)) = (self.picker.as_mut(), self.peers.get_mut(&key)) else {
            return;
        };
        let floor = self.shared.config.request_queue;
        let (secs, floor) = if picker.has_readers() {
            (READING_QUEUE_SECS, floor.min(READING_QUEUE))
        } else {
            (REQUEST_QUEUE_SECS, floor)
        };
        let depth = request_depth(
            peer.rate_down,
            secs,
            floor,
            peer.extensions.as_ref().and_then(|e| e.request_queue),
        );
        if peer.peer_choking || !peer.am_interested || peer.requests.len() >= depth {
            return;
        }
        let want = depth - peer.requests.len();
        let max_new = new_piece_room(
            &self.layout,
            picker.pieces_in_progress(),
            self.shared.memory.available(),
            memory_limit,
        );
        let blocks = if self.reputation.on_parole(&peer.addr.host()) {
            picker.pick_exclusive(key, &peer.has, want, max_new)
        } else if peer.rate_down * secs >= self.layout.piece_length() {
            // It sends a whole piece within the time its queue covers, so it needs no help.
            picker.pick_leading(key, &peer.has, want, max_new)
        } else {
            picker.pick(key, &peer.has, want, max_new)
        };
        for block in blocks {
            peer.send(Message::Request(block));
            peer.requests.insert(block);
        }
        self.sync_memory();
    }

    /// Bring this torrent's share of the memory budget in line with its pieces in progress.
    fn sync_memory(&mut self) {
        let pieces = self.picker.as_ref().map_or(0, Picker::pieces_in_progress) as u64;
        let want = pieces * self.layout.piece_length();
        let held = self.memory_held.swap(want, Ordering::Relaxed);
        if want > held {
            self.shared.memory.add(want - held);
        } else {
            self.shared.memory.sub(held - want);
        }
    }

    /// Ask every unchoked peer for more blocks: memory freed up, or pieces became wanted.
    fn fill_all(&mut self) {
        let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
        for key in keys {
            self.fill_requests(key);
        }
    }

    fn on_piece(&mut self, key: PeerKey, piece: u32, offset: u32, data: &[u8]) {
        let Some(peer) = self.peers.get_mut(&key) else {
            return;
        };
        let block = BlockRef {
            piece,
            offset,
            length: u32::try_from(data.len()).unwrap_or(u32::MAX),
        };
        if !peer.requests.remove(&block) {
            // Unsolicited, or a late reply after a cancel. Ignore it.
            return;
        }
        let host = peer.addr.host();
        let (entry, uplink) = (peer.entry, peer.on.uplink.id);
        peer.downloaded += data.len() as u64;
        self.downloaded += data.len() as u64;
        if let Some(e) = self.entry_mut(entry) {
            e.count(uplink, data.len() as u64, 0);
        }
        let picker = self.picker.as_mut().expect("running");
        match picker.block_received(key, &block) {
            Received::Unwanted => {}
            Received::New {
                cancel,
                piece_complete,
            } => {
                let size = self.layout.piece_size(piece) as usize;
                let buf = self.buffers.entry(piece).or_insert_with(|| vec![0u8; size]);
                let start = offset as usize;
                buf[start..start + data.len()].copy_from_slice(data);
                self.readers_progress(piece);
                let blocks = self.layout.blocks_in_piece(piece) as usize;
                let from = self
                    .block_from
                    .entry(piece)
                    .or_insert_with(|| vec![None; blocks]);
                from[(offset / BLOCK_LEN) as usize] = Some(host);
                for other in cancel {
                    if let Some(p) = self.peers.get_mut(&other)
                        && p.requests.remove(&block)
                    {
                        p.send(Message::Cancel(block));
                    }
                }
                if piece_complete {
                    let data = self.buffers.remove(&piece).expect("buffer exists");
                    let want_digests = self.reputation.wants_digests(piece);
                    self.verify_and_write(piece, data, want_digests);
                }
            }
        }
        self.fill_requests(key);
    }

    fn verify_and_write(&mut self, piece: u32, data: Vec<u8>, want_digests: bool) {
        self.writing += 1;
        let hashes = self.hashes.clone();
        let storage = self.storage.clone();
        let offset = self.layout.piece_offset(piece);
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let verdict = hashes.verify(piece, &data);
            let failed = matches!(verdict, Ok(Verdict::Invalid | Verdict::Unknown));
            let digests = (want_digests || failed).then(|| {
                data.chunks(BLOCK_LEN as usize)
                    .map(Sha1Hash::digest)
                    .collect()
            });
            let result = match verdict {
                Ok(Verdict::Valid) => storage
                    .write(offset, &data)
                    .map(|()| Verdict::Valid)
                    .map_err(|e| text!("couldn't write to the disk"; e)),
                other => other.map_err(Text::from),
            };
            let _ = tx.blocking_send(ActorMsg::PieceWritten {
                piece,
                result,
                digests,
            });
        });
    }

    /// Settle who is to blame (or credit) for a verified or failed piece.
    fn judge_piece(&mut self, piece: u32, valid: bool, digests: Option<&[Sha1Hash]>) {
        let senders = self.block_from.remove(&piece).unwrap_or_default();
        let bans = if valid {
            self.reputation.piece_verified(piece, &senders, digests)
        } else {
            self.reputation
                .piece_failed(piece, &senders, digests.unwrap_or_default())
        };
        for v in bans {
            self.ban(&v.host, v.reason, v.why);
        }
    }

    /// Ban an address session-wide and drop its connections here. Other torrents drop
    /// theirs on their next tick.
    fn ban(&mut self, host: &PeerHost, reason: BanReason, why: &str) {
        let length = self.shared.filter.ban(host, reason);
        tracing::warn!(%host, why, minutes = length.as_secs() / 60, "banned peer");
        self.reputation.forget(host);
        self.drop_blocked_peers();
    }

    /// Close connections to addresses that are banned or blocklisted.
    fn drop_blocked_peers(&mut self) {
        let blocked: Vec<PeerKey> = self
            .peers
            .iter()
            .filter(|(_, p)| self.shared.filter.is_blocked(&p.addr.host()))
            .map(|(k, _)| *k)
            .collect();
        for key in blocked {
            if let Some(p) = self.peers.get(&key) {
                p.close();
            }
            self.drop_peer(key);
        }
    }

    fn on_piece_written(
        &mut self,
        piece: u32,
        result: Result<Verdict, Text>,
        digests: Option<&[Sha1Hash]>,
    ) {
        let prefilled = self.prefilled.remove(&piece);
        if self.picker.is_none() {
            return;
        }
        // Disk errors say nothing about the peers.
        if let Ok(verdict) = &result {
            let valid = *verdict == Verdict::Valid;
            if prefilled.is_some() && !valid {
                // The library's bytes may be the ones that differ, so nobody is blamed, and
                // the piece is downloaded whole next time.
                tracing::debug!(piece, "a bookend piece failed; downloading it whole");
                self.block_from.remove(&piece);
                self.no_prefill.insert(piece);
                self.refresh_hold(piece);
            } else {
                self.judge_piece(piece, valid, digests);
            }
            if *verdict == Verdict::Valid {
                self.webseed_pieces.remove(&piece);
            } else {
                self.webseed_piece_failed(piece);
            }
        } else {
            self.block_from.remove(&piece);
            self.webseed_pieces.remove(&piece);
        }
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        match result {
            Ok(Verdict::Valid) => {
                // An offered copy may have landed first.
                let fresh = !picker.have().get(piece);
                picker.piece_verified(piece, true);
                if fresh {
                    let origin = prefilled.map_or(PieceOrigin::Downloaded, |from_disk| {
                        PieceOrigin::Bookend { from_disk }
                    });
                    self.piece_gained(piece, origin);
                }
            }
            Ok(Verdict::Invalid | Verdict::Unknown) => {
                tracing::warn!(piece, "piece failed verification");
                picker.piece_verified(piece, false);
            }
            // A write can be cut short by the stop. The piece downloads again.
            Err(e) if self.stopping.is_some() => {
                tracing::debug!(piece, error = %e, "not written before the stop");
                picker.piece_verified(piece, false);
            }
            Err(e) => {
                tracing::error!(piece, error = %e, "disk error");
                picker.piece_verified(piece, false);
                self.fail(e);
            }
        }
        // The piece's buffer is gone, which may let peers start new pieces.
        self.sync_memory();
        self.fill_all();
        self.publish_stats();
    }

    /// Tell peers and the session about a piece just had, and note when the download
    /// finishes.
    fn piece_gained(&mut self, piece: u32, origin: PieceOrigin) {
        for peer in self.peers.values_mut() {
            if peer.has.get(piece) || peer.is_seed {
                peer.wanted = peer.wanted.saturating_sub(1);
            } else {
                peer.send(Message::Have(piece));
            }
        }
        let keys: Vec<PeerKey> = self.peers.keys().copied().collect();
        for key in keys {
            self.update_interest(key);
        }
        let _ = self.shared.pieces.send(PieceEvent {
            torrent: self.info_hashes,
            piece,
            origin,
        });
        let completed = self
            .picker
            .as_mut()
            .map(Picker::take_completed_files)
            .unwrap_or_default();
        if !completed.is_empty() {
            // The flusher reports them once they are on disk.
            let _ = self.flusher.send(Flush::Files(completed));
        }
        if !self.finished && self.picker.as_ref().is_some_and(Picker::is_finished) {
            self.finished = true;
            // Off this task: gigabytes may still be only in the OS's cache.
            let _ = self.flusher.send(Flush::All);
            tracing::info!(torrent = %self.info_hashes.id_string(), "download complete");
            let now = Instant::now();
            for e in &mut self.entries {
                e.voices.completed(now);
            }
            self.announce();
        }
        self.sync_upload_only();
        self.answer_readers();
    }

    // ----- the content library ------------------------------------------------------------

    /// Whether `piece` is being handled outside the picker (offered, adopted or prefilled).
    fn busy_elsewhere(&self, piece: u32) -> bool {
        self.offered.contains(&piece)
            || self.adopting.contains(&piece)
            || self.prefilling.contains(&piece)
    }

    fn offer_piece(&mut self, piece: u32, data: Vec<u8>, reply: oneshot::Sender<Offered>) {
        let needed = self.error.is_none()
            && !self.asks_for_nothing()
            && piece < self.layout.piece_count()
            && data.len() == self.layout.piece_size(piece) as usize
            && self.hashes.can_verify(piece)
            && !self.busy_elsewhere(piece)
            && self
                .picker
                .as_ref()
                .is_some_and(|p| p.is_wanted(piece) && !p.in_progress(piece));
        if !needed {
            let _ = reply.send(Offered::NotNeeded);
            return;
        }
        self.offered.insert(piece);
        if let Some(picker) = self.picker.as_mut() {
            picker.set_held(piece, true);
        }
        let hashes = self.hashes.clone();
        let storage = self.storage.clone();
        let offset = self.layout.piece_offset(piece);
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let verdict = hashes.verify(piece, &data);
            let result = match verdict {
                Ok(Verdict::Valid) => storage
                    .write(offset, &data)
                    .map(|()| Verdict::Valid)
                    .map_err(|e| text!("couldn't write to the disk"; e)),
                other => other.map_err(Text::from),
            };
            let _ = tx.blocking_send(ActorMsg::OfferWritten {
                piece,
                result,
                reply,
            });
        });
    }

    fn on_offer_written(
        &mut self,
        piece: u32,
        result: Result<Verdict, Text>,
        reply: oneshot::Sender<Offered>,
    ) {
        self.offered.remove(&piece);
        self.refresh_hold(piece);
        let Some(picker) = self.picker.as_mut() else {
            let _ = reply.send(Offered::NotNeeded);
            return;
        };
        let answer = match result {
            Ok(Verdict::Valid) => {
                if !picker.have().get(piece) {
                    picker.mark_have(piece);
                    self.piece_gained(piece, PieceOrigin::Offered);
                    self.publish_stats();
                }
                Offered::Taken
            }
            Ok(_) => Offered::Mismatch,
            Err(e) => {
                tracing::error!(piece, error = %e, "disk error");
                self.fail(e.clone());
                Offered::Failed(e)
            }
        };
        let _ = reply.send(answer);
    }

    fn adopt_file(
        &mut self,
        file: usize,
        from: PathBuf,
        mode: AdoptMode,
        reply: oneshot::Sender<Result<Adoption, AdoptRefused>>,
    ) {
        let files = self.layout.files();
        let wanted = self
            .file_priorities
            .as_ref()
            .is_none_or(|p| p.get(file).copied().unwrap_or(1) > 0);
        let usable = self.error.is_none()
            && file < files.len()
            && !files[file].pad
            && files[file].length > 0
            && wanted
            && !self.moving.contains(&file)
            && self.storage.placements().get(file) == Some(&Placement::Save);
        let pieces: Vec<u32> = if usable {
            self.layout.file_pieces(file).collect()
        } else {
            Vec::new()
        };
        let untouched = usable
            && self.picker.as_ref().is_some_and(|picker| {
                pieces.iter().all(|&p| {
                    !picker.have().get(p) && !picker.in_progress(p) && !self.busy_elsewhere(p)
                })
            });
        if !untouched {
            let _ = reply.send(Err(AdoptRefused::InUse));
            return;
        }
        let picker = self.picker.as_mut().expect("checked above");
        for &p in &pieces {
            self.adopting.insert(p);
            picker.set_held(p, true);
        }
        let storage = self.storage.clone();
        let hashes = self.hashes.clone();
        let layout = self.layout.clone();
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let result = storage
                .adopt(file, &from, mode)
                .and_then(|how| {
                    Ok((
                        how,
                        verify_pieces(storage.as_ref(), &hashes, &layout, &pieces)?,
                    ))
                })
                .map_err(Text::from);
            let _ = tx.blocking_send(ActorMsg::FileAdopted {
                file,
                result,
                reply,
            });
        });
    }

    fn on_file_adopted(
        &mut self,
        file: usize,
        result: Result<(Adopted, Vec<u32>), Text>,
        reply: oneshot::Sender<Result<Adoption, AdoptRefused>>,
    ) {
        let pieces: Vec<u32> = self.layout.file_pieces(file).collect();
        for &p in &pieces {
            self.adopting.remove(&p);
            self.refresh_hold(p);
        }
        if self.picker.is_none() {
            let _ = reply.send(Err(AdoptRefused::InUse));
            return;
        }
        let answer = match result {
            Ok((how, valid)) => {
                let mut gained = Vec::new();
                for p in valid {
                    let picker = self.picker.as_mut().expect("running");
                    if !picker.have().get(p) {
                        picker.mark_have(p);
                        gained.push(p);
                        self.piece_gained(p, PieceOrigin::Adopted);
                    }
                }
                if let Some(r) = self.reused.get_mut(file) {
                    *r = true;
                }
                self.set_bookends();
                tracing::info!(
                    torrent = %self.info_hashes.id_string(),
                    file,
                    ?how,
                    pieces = gained.len(),
                    "adopted a file from the library"
                );
                self.publish_stats();
                Ok(Adoption { how, gained })
            }
            Err(e) => Err(AdoptRefused::Io(e)),
        };
        let _ = reply.send(answer);
    }

    /// Work out the bookend pieces again (the reused files changed), and hold them back
    /// from peers until their library blocks are read.
    fn set_bookends(&mut self) {
        self.bookends = self.find_bookends();
        self.bookend_pieces = self.bookends.iter().map(|(p, _)| *p).collect();
        self.apply_holds();
    }

    /// Bookend pieces: pieces touching a reused file and some file that isn't, with the
    /// blocks lying wholly in reused files (or pads).
    fn find_bookends(&self) -> Vec<(u32, Vec<u32>)> {
        let files = self.layout.files();
        let trusted = |f: usize| files[f].pad || files[f].length == 0 || self.reused[f];
        let mut pieces: Vec<u32> = (0..files.len())
            .filter(|&f| self.reused[f] && !files[f].pad)
            .flat_map(|f| self.layout.file_pieces(f))
            .collect();
        pieces.sort_unstable();
        pieces.dedup();
        let mut out = Vec::new();
        for piece in pieces {
            let size = self.layout.piece_size(piece) as usize;
            let segments = self.layout.segments(self.layout.piece_offset(piece), size);
            if segments.iter().all(|s| trusted(s.file)) {
                continue;
            }
            let blocks: Vec<u32> = (0..self.layout.blocks_in_piece(piece))
                .filter(|&b| {
                    let start = (b * BLOCK_LEN) as usize;
                    let end = start + self.layout.block_size(piece, b) as usize;
                    segments
                        .iter()
                        .filter(|s| s.buf_offset < end && s.buf_offset + s.len > start)
                        .all(|s| trusted(s.file))
                })
                .collect();
            if !blocks.is_empty() {
                out.push((piece, blocks));
            }
        }
        out
    }

    /// Start reading bookend pieces' library blocks, a few at a time, for pieces some peer
    /// (or web seed) can supply the rest of.
    fn plan_prefills(&mut self) {
        if self.bookends.is_empty() || !self.running() {
            return;
        }
        let Some(picker) = self.picker.as_ref() else {
            return;
        };
        let open = self.prefilled.len() + self.prefilling.len();
        let mut room = MAX_PREFILLED.saturating_sub(open);
        let mut memory = self.shared.memory.available();
        let mut picks = Vec::new();
        for (piece, blocks) in &self.bookends {
            if room == 0 {
                break;
            }
            let p = *piece;
            if !picker.is_wanted(p)
                || picker.in_progress(p)
                || !self.hashes.can_verify(p)
                || self.no_prefill.contains(&p)
                || self.busy_elsewhere(p)
                || (picker.availability(p) == 0 && self.webseeds.is_empty())
            {
                continue;
            }
            let size = u64::from(self.layout.piece_size(p));
            if memory < size {
                break;
            }
            memory -= size;
            room -= 1;
            picks.push((p, blocks.clone()));
        }
        for (piece, blocks) in picks {
            self.prefilling.insert(piece);
            let storage = self.storage.clone();
            let layout = self.layout.clone();
            let tx = self.tx.clone();
            tokio::task::spawn_blocking(move || {
                let base = layout.piece_offset(piece);
                let result = blocks
                    .into_iter()
                    .map(|b| {
                        let mut buf = vec![0u8; layout.block_size(piece, b) as usize];
                        storage
                            .read(base + u64::from(b * BLOCK_LEN), &mut buf)
                            .map(|()| (b, buf))
                    })
                    .collect::<std::io::Result<Vec<_>>>()
                    .map_err(Text::from);
                let _ = tx.blocking_send(ActorMsg::Prefilled { piece, result });
            });
        }
    }

    fn on_prefilled(&mut self, piece: u32, result: Result<Vec<(u32, Vec<u8>)>, Text>) {
        self.prefilling.remove(&piece);
        let blocks = match result {
            Ok(b) => b,
            Err(e) => {
                tracing::debug!(piece, error = %e, "could not read a bookend's library bytes");
                self.no_prefill.insert(piece);
                self.refresh_hold(piece);
                return;
            }
        };
        if self.offered.contains(&piece) || self.adopting.contains(&piece) {
            return;
        }
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let indices: Vec<u32> = blocks.iter().map(|(b, _)| *b).collect();
        if !picker.is_wanted(piece) || picker.in_progress(piece) {
            return;
        }
        let complete = picker.prefill(piece, &indices);
        let mut buf = vec![0u8; self.layout.piece_size(piece) as usize];
        let mut bytes = 0u32;
        for (b, data) in blocks {
            let at = (b * BLOCK_LEN) as usize;
            buf[at..at + data.len()].copy_from_slice(&data);
            bytes += u32::try_from(data.len()).expect("a block fits u32");
        }
        self.prefilled.insert(piece, bytes);
        if complete {
            self.verify_and_write(piece, buf, false);
        } else {
            self.buffers.insert(piece, buf);
        }
        self.sync_memory();
        self.fill_all();
    }

    // ----- uploading ----------------------------------------------------------------------

    fn on_request(&mut self, key: PeerKey, block: BlockRef) -> Result<(), Text> {
        let n = self.layout.piece_count();
        let picker = self.picker.as_ref().expect("running");
        let peer = self.peers.get_mut(&key).expect("peer exists");
        if block.piece >= n
            || block.length == 0
            || block.length > MAX_BLOCK_LEN
            || u64::from(block.offset) + u64::from(block.length)
                > u64::from(self.layout.piece_size(block.piece))
        {
            return Err(text!("invalid request"; format!("{block:?}")));
        }
        // A super-seed serves only the pieces it showed this peer.
        let hidden =
            self.super_seed && picker.have().is_full() && !peer.offered.contains(&block.piece);
        if peer.am_choking
            || hidden
            || !picker.have().get(block.piece)
            || peer.upload_queue.len() + peer.reading >= peer.our_reqq as usize
        {
            if peer.fast {
                peer.send(Message::Reject(block));
            }
            return Ok(());
        }
        peer.upload_queue.push_back(block);
        self.issue_reads(key);
        Ok(())
    }

    /// Start reading queued requests for peer `key` while its send budget allows,
    /// consecutive blocks of a piece in one read.
    fn issue_reads(&mut self, key: PeerKey) {
        let Some(peer) = self.peers.get_mut(&key) else {
            return;
        };
        let budget = send_budget(peer.rate_up);
        while peer.reading_bytes + peer.unsent < budget
            && let Some(first) = peer.upload_queue.pop_front()
        {
            let mut blocks = vec![first];
            let mut len = first.length;
            while let Some(&next) = peer.upload_queue.front()
                && next.piece == first.piece
                && next.offset == first.offset + len
                && len + next.length <= READ_RUN_MAX
            {
                peer.upload_queue.pop_front();
                blocks.push(next);
                len += next.length;
            }
            peer.reading += blocks.len();
            peer.reading_bytes += u64::from(len);
            let storage = self.storage.clone();
            let offset = self.layout.piece_offset(first.piece) + u64::from(first.offset);
            let tx = self.tx.clone();
            self.shared.disk.spawn(move || {
                let mut buf = vec![0u8; len as usize];
                let result = storage
                    .read(offset, &mut buf)
                    .map(|()| Bytes::from(buf))
                    .map_err(|e| text!("couldn't read from the disk"; e));
                let _ = tx.blocking_send(ActorMsg::BlocksRead {
                    peer: key,
                    blocks,
                    result,
                });
            });
        }
    }

    fn on_blocks_read(&mut self, key: PeerKey, blocks: &[BlockRef], result: Result<Bytes, Text>) {
        let Some(peer) = self.peers.get_mut(&key) else {
            return;
        };
        let total: u64 = blocks.iter().map(|b| u64::from(b.length)).sum();
        peer.reading = peer.reading.saturating_sub(blocks.len());
        peer.reading_bytes = peer.reading_bytes.saturating_sub(total);
        let data = match result {
            Ok(data) => data,
            Err(e) => {
                tracing::error!(error = %e, "disk read error");
                if peer.fast {
                    for &b in blocks {
                        peer.send(Message::Reject(b));
                    }
                }
                self.fail(e);
                return;
            }
        };
        let first = blocks.first().map_or(0, |b| b.offset);
        let mut sent = 0u64;
        for &block in blocks {
            // Cancelled, or choked since it was asked for (its reject went with the choke
            // if it was still queued; this one was already being read).
            if peer.cancelled.remove(&block) || peer.am_choking {
                if peer.fast {
                    peer.send(Message::Reject(block));
                }
                continue;
            }
            let start = (block.offset - first) as usize;
            peer.send(Message::Piece {
                piece: block.piece,
                offset: block.offset,
                data: data.slice(start..start + block.length as usize),
            });
            sent += u64::from(block.length);
        }
        if peer.reading == 0 {
            peer.cancelled.clear();
        }
        peer.unsent += sent;
        peer.uploaded += sent;
        let (entry, uplink) = (peer.entry, peer.on.uplink.id);
        self.uploaded += sent;
        if let Some(e) = self.entry_mut(entry) {
            e.count(uplink, 0, sent);
        }
        self.issue_reads(key);
    }

    /// Choke a peer. Its queued requests are dropped: with the Fast extension each is
    /// rejected (BEP 6); without it, choking cancels them.
    fn choke(peer: &mut Peer) {
        peer.am_choking = true;
        peer.send(Message::Choke);
        let queued = std::mem::take(&mut peer.upload_queue);
        if peer.fast {
            for block in queued {
                peer.send(Message::Reject(block));
            }
        }
    }

    // ----- choking ------------------------------------------------------------------------

    fn unchoked_count(&self) -> usize {
        self.peers.values().filter(|p| !p.am_choking).count()
    }

    /// Peers uploaded to at once: the fewest any entry allows, else the session's.
    fn upload_slots(&self) -> usize {
        self.entries
            .iter()
            .filter_map(|e| e.limits.upload_slots)
            .min()
            .unwrap_or(self.shared.config.upload_slots)
    }

    // ----- super-seeding (BEP 16) -----------------------------------------------------------

    fn super_seeding(&self) -> bool {
        self.super_seed && self.picker.as_ref().is_some_and(|p| p.have().is_full())
    }

    fn set_super_seed(&mut self, on: bool) {
        if self.super_seed == on {
            return;
        }
        let was = self.super_seeding();
        self.super_seed = on;
        if was && !on {
            // Show every peer everything it was kept from.
            let n = self.layout.piece_count();
            for peer in self
                .peers
                .values_mut()
                .filter(|p| p.tx.is_some() && !p.is_seed)
            {
                for piece in (0..n).filter(|&p| !peer.has.get(p) && !peer.shown.contains(&p)) {
                    peer.send(Message::Have(piece));
                }
                peer.offered.clear();
                peer.shown.clear();
            }
        }
    }

    /// Super-seeding: show peer `key` pieces it lacks until it has [`SUPERSEED_OFFERS`] on
    /// offer, the rarest first, preferring pieces not on offer to anyone else.
    fn superseed_offer(&mut self, key: PeerKey) {
        use rand::seq::SliceRandom;
        if !self.super_seeding() {
            return;
        }
        let picker = self.picker.as_ref().expect("super-seeding has a picker");
        let elsewhere: HashSet<u32> = self
            .peers
            .iter()
            .filter(|(k, _)| **k != key)
            .flat_map(|(_, p)| p.offered.iter().copied())
            .collect();
        let Some(peer) = self.peers.get(&key) else {
            return;
        };
        let want = SUPERSEED_OFFERS.saturating_sub(peer.offered.len());
        if peer.tx.is_none() || peer.is_seed || want == 0 {
            return;
        }
        let mut candidates: Vec<(bool, u32, u32)> = (0..self.layout.piece_count())
            .filter(|&p| !peer.has.get(p) && !peer.shown.contains(&p))
            .map(|p| (elsewhere.contains(&p), picker.availability(p), p))
            .collect();
        candidates.shuffle(&mut rand::rng());
        candidates.sort_by_key(|&(on_offer, availability, _)| (on_offer, availability));
        let peer = self.peers.get_mut(&key).expect("checked above");
        for (_, _, piece) in candidates.into_iter().take(want) {
            peer.offered.push(piece);
            peer.shown.insert(piece);
            peer.send(Message::Have(piece));
        }
    }

    /// Super-seeding: peer `key` now has `piece`. If it was one shown to it, it is shown
    /// another (libtorrent's default, non-strict super-seeding: strict mode waits until a
    /// third peer has the piece, which stalls a swarm of one).
    fn superseed_done(&mut self, key: PeerKey, piece: u32) {
        if !self.super_seeding() {
            return;
        }
        let Some(peer) = self.peers.get_mut(&key) else {
            return;
        };
        if let Some(i) = peer.offered.iter().position(|&p| p == piece) {
            peer.offered.swap_remove(i);
            self.superseed_offer(key);
        }
    }

    /// Unchoke a newly interested peer straight away if a slot is free, instead of waiting
    /// for the next choke round.
    fn maybe_unchoke(&mut self, key: PeerKey) {
        let slots = self.upload_slots();
        if self.unchoked_count() < slots
            && let Some(peer) = self.peers.get_mut(&key)
            && peer.am_choking
        {
            peer.am_choking = false;
            peer.send(Message::Unchoke);
        }
    }

    /// Tit-for-tat: unchoke the interested peers that give us the most (or, when seeding,
    /// that take the most), plus one optimistic unchoke that rotates.
    fn run_choker(&mut self) {
        let slots = self.upload_slots().max(1);
        let seeding = self.picker.as_ref().is_some_and(|p| p.have().is_full());
        let mut ranked: Vec<(PeerKey, u64)> = self
            .peers
            .iter()
            .filter(|(_, p)| p.peer_interested && p.tx.is_some())
            .map(|(k, p)| (*k, if seeding { p.rate_up } else { p.rate_down }))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let regular: HashSet<PeerKey> = ranked
            .iter()
            .take(slots.saturating_sub(1))
            .map(|(k, _)| *k)
            .collect();
        let rotate = self.ticks.is_multiple_of(CHOKE_EVERY * OPTIMISTIC_EVERY);
        let mut optimistic = self
            .peers
            .iter()
            .find(|(k, p)| p.optimistic && !regular.contains(k) && p.peer_interested)
            .map(|(k, _)| *k);
        if rotate || optimistic.is_none() {
            let choked: Vec<PeerKey> = ranked
                .iter()
                .map(|(k, _)| *k)
                .filter(|k| !regular.contains(k))
                .collect();
            optimistic = if choked.is_empty() {
                None
            } else {
                Some(choked[rand::random_range(0..choked.len())])
            };
        }
        for (key, peer) in &mut self.peers {
            let unchoke = regular.contains(key) || Some(*key) == optimistic;
            peer.optimistic = Some(*key) == optimistic;
            if unchoke && peer.am_choking {
                peer.am_choking = false;
                peer.send(Message::Unchoke);
            } else if !unchoke && !peer.am_choking {
                Self::choke(peer);
            }
        }
    }

    // ----- periodic work -------------------------------------------------------------------

    /// Nothing for a tick to do but announce: checked, seeding or paused, no peers, none
    /// waiting to be dialled, no piece layers to fetch and no web seeds. Peers found by the
    /// DHT, LSD or a tracker, and every command, arrive as messages, which end it.
    fn idle(&self) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|p| p.is_finished() || !self.running())
            && self.peers.is_empty()
            && self.candidates.is_empty()
            && self.layer_fetches.is_empty()
            && self.webseeds.is_empty()
            && self.prefilling.is_empty()
            && self.readers.iter().all(readers::Reader::served)
    }

    /// When to tick next: in a `TICK`, or for an idle torrent at its next announce, at most
    /// an `IDLE_TICK` away and never sooner than a `TICK` (an announce another entry covers
    /// stays due). Ten thousand idle torrents ticking every second kept a core busy for
    /// nothing. Idle ticks land on a shared whole-second grid, so idle torrents wake
    /// together rather than each on its own phase.
    fn next_tick(&self, now: Instant) -> Instant {
        if !self.idle() {
            return now + TICK;
        }
        let at = self
            .entries
            .iter()
            .filter(|e| !e.paused)
            .filter_map(|e| e.voices.next_due())
            .fold(now + IDLE_TICK, Instant::min)
            .max(now + TICK);
        on_grid(at)
    }

    fn on_tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        self.follow_certificates();
        self.sync_info();
        // Finishing, more files selected, super-seeding on or off.
        self.sync_upload_only();
        for peer in self.peers.values_mut() {
            peer.rate_down = peer.downloaded - peer.last_down;
            peer.rate_up = peer.uploaded - peer.last_up;
            peer.last_down = peer.downloaded;
            peer.last_up = peer.uploaded;
        }
        self.continue_move();
        self.judge_moves();
        self.watch_utp();
        if self.ticks.is_multiple_of(CHOKE_EVERY) {
            self.run_choker();
        }
        let pex_every = u32::try_from(self.shared.config.pex_interval.as_secs())
            .unwrap_or(u32::MAX)
            .max(1);
        if self.ticks.is_multiple_of(pex_every) {
            self.send_pex();
        }
        if !self.layer_fetches.is_empty() {
            self.request_layers();
        }
        // Another torrent may have banned an address, or freed memory.
        self.drop_blocked_peers();
        self.plan_prefills();
        self.reserve_files();
        self.tick_readers();
        self.fill_all();
        self.announce();
        self.connect_more();
        self.publish_stats();
        self.last_downloaded = self.downloaded;
        self.last_uploaded = self.uploaded;
        for e in &mut self.entries {
            e.last_downloaded = e.downloaded;
            e.last_uploaded = e.uploaded;
        }
        self.sync_heap();
    }

    /// Look for a uTP download that a window holds back, and that TCP might speed up, and move
    /// it there. Not one that may want something from us: uploads stay on uTP, which gives way
    /// to the rest of the user's traffic.
    fn watch_utp(&mut self) {
        if self.finished || self.asks_for_nothing() {
            return;
        }
        let now = Instant::now();
        let rate = self.downloaded - self.last_downloaded;
        // Pieces wait to be checked and written. Two may always be on their way there.
        let disk_behind =
            self.writing > 2 && self.writing as u64 * self.layout.piece_length() > rate;
        let mut best: Option<(PeerKey, HeldBack)> = None;
        for (key, peer) in &mut self.peers {
            let (Some(watch), Some(utp)) = (&mut peer.watch, &peer.link.utp) else {
                continue;
            };
            if !(peer.is_seed || peer.upload_only) {
                continue;
            }
            let unchoked = !peer.peer_choking;
            let stats = if unchoked { utp.stats() } else { None };
            let limited_here = disk_behind
                || self
                    .entries
                    .iter()
                    .any(|e| e.key == peer.entry && e.throttle.limits_download());
            let sample = held_back::Sample {
                downloaded: peer.downloaded,
                requested: peer.requests.len() as u64 * u64::from(BLOCK_LEN),
                unchoked,
                limited_here,
                srtt: stats.as_ref().and_then(|s| s.srtt),
                queuing: stats.as_ref().and_then(|s| s.receive_queuing_delay),
            };
            if let Some(held) = watch.look(now, &sample)
                && best.is_none_or(|(_, b)| held.rate > b.rate)
            {
                best = Some((*key, held));
            }
        }
        // One peer at a time, and only while there is time to gain.
        if let Some((key, held)) = best
            && held_back::worth_moving(self.bytes_left(), rate)
            && self.move_to_tcp(key, held.rate)
            && let Some(peer) = self.peers.get_mut(&key)
        {
            peer.watch = None;
            tracing::debug!(
                addr = %peer.addr,
                rate = held.rate,
                per_round_trip = held.per_round_trip,
                "a window seems to hold this uTP download back; trying TCP"
            );
        }
    }

    /// Measure what the torrent holds on the heap, for the memory breakdown. Piece buffers
    /// are left out: [`Self::sync_memory`] counts them. So is the metadata, which the
    /// session's owner counts.
    fn sync_heap(&self) {
        use apitorrent_memory::heap;
        let connections =
            heap::map(&self.peers) + self.peers.values().map(Peer::heap_bytes).sum::<u64>();
        let addrs = heap::deque(&self.candidates)
            + heap::map(&self.utp_hints)
            + heap::map(&self.tcp_tries)
            + heap::map(&self.dial_on)
            + heap::map(&self.introducers)
            + heap::set(&self.punched)
            + heap::map(&self.retry_at)
            + heap::set(&self.seed_addrs)
            + heap::set(&self.known);
        let block_from =
            heap::map(&self.block_from) + self.block_from.values().map(heap::vec).sum::<u64>();
        let layer_fetches = heap::map(&self.layer_fetches)
            + self
                .layer_fetches
                .values()
                .map(|f| {
                    heap::vec(&f.chunks)
                        + f.chunks.iter().flatten().map(heap::vec).sum::<u64>()
                        + heap::map(&f.asked)
                        + heap::set(&f.refused)
                })
                .sum::<u64>();
        let webseeds = heap::map(&self.webseeds)
            + self
                .webseeds
                .values()
                .map(|w| heap::string(&w.url))
                .sum::<u64>()
            + heap::map(&self.webseed_pieces);
        let library = heap::set(&self.offered)
            + heap::set(&self.adopting)
            + heap::vec(&self.reused)
            + heap::vec(&self.bookends)
            + self.bookends.iter().map(|(_, b)| heap::vec(b)).sum::<u64>()
            + heap::set(&self.bookend_pieces)
            + heap::set(&self.prefilling)
            + heap::map(&self.prefilled)
            + heap::set(&self.no_prefill);
        let state = TASK_BYTES as u64
            + self.layout.heap_bytes()
            + self.hashes.heap_bytes(&self.torrent.piece_layers)
            + self.storage.heap_bytes()
            + self.picker.as_ref().map_or(0, Picker::heap_bytes)
            + addrs
            + self
                .checked
                .borrow()
                .as_ref()
                .map_or(0, Bitfield::heap_bytes)
            + heap::vec(&self.entries)
            + self.entries.iter().map(Entry::heap_bytes).sum::<u64>()
            + heap::vec(&self.keys)
            + self.file_priorities.as_ref().map_or(0, heap::vec)
            + self.file_order.as_ref().map_or(0, heap::vec)
            + heap::vec(&self.streams)
            + heap::vec(&self.readers)
            + heap::set(&self.moving)
            + block_from
            + self.reputation.heap_bytes()
            + layer_fetches
            + webseeds
            + library
            + self.error.as_ref().map_or(0, Text::heap_size)
            + heap::path(&self.started_path);
        let pieces = self.buffers.values().map(heap::vec).sum::<u64>()
            + self.writing as u64 * self.layout.piece_length();
        self.heap.pieces.store(pieces, Ordering::Relaxed);
        self.heap.state.store(state, Ordering::Relaxed);
        self.heap.connections.store(connections, Ordering::Relaxed);
    }

    /// Stops the torrent after a storage error: every further transfer would be wasted (or,
    /// for uploads, fail too). It stays stopped until the user resumes it.
    fn fail(&mut self, error: Text) {
        if self.error.is_some() {
            return;
        }
        self.error = Some(error);
        self.send_stopped();
        self.shutdown_peers();
        self.publish_stats();
    }

    fn peer_infos(&self) -> Vec<PeerInfo> {
        let total = f64::from(self.layout.piece_count().max(1));
        let mut out: Vec<PeerInfo> = self
            .peers
            .values()
            .filter(|p| p.tx.is_some())
            .map(|p| {
                let client = p
                    .extensions
                    .as_ref()
                    .and_then(|e| e.client.clone())
                    .or_else(|| p.peer_id.map(|id| id.client()))
                    .unwrap_or_default();
                let have = if p.is_seed {
                    total
                } else {
                    f64::from(p.has.count_ones())
                };
                PeerInfo {
                    addr: p.addr.clone(),
                    client,
                    progress: have / total,
                    download_rate: p.rate_down,
                    upload_rate: p.rate_up,
                    downloaded: p.downloaded,
                    uploaded: p.uploaded,
                    outbound: p.outbound,
                    am_choking: p.am_choking,
                    am_interested: p.am_interested,
                    peer_choking: p.peer_choking,
                    peer_interested: p.peer_interested,
                    on_parole: self.reputation.on_parole(&p.addr.host()),
                    transport: p.link.transport,
                    encrypted: p.link.encrypted,
                    entry: p.entry,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.download_rate
                .cmp(&a.download_rate)
                .then(a.addr.cmp(&b.addr))
        });
        out
    }

    fn publish_stats(&self) {
        let (state, pieces_have) = match &self.picker {
            None if self.error.is_some() => (TorrentState::Error, 0),
            None => (TorrentState::Checking, 0),
            Some(p) => {
                let state = if self.error.is_some() {
                    TorrentState::Error
                } else if !self.running() {
                    TorrentState::Paused
                } else if p.is_finished() {
                    TorrentState::Seeding
                } else {
                    TorrentState::Downloading
                };
                (state, p.have().count_ones())
            }
        };
        let ready = self.peers.values().filter(|p| p.tx.is_some());
        let (peers, seeds) = ready.fold((0, 0), |(n, s), p| (n + 1, s + u32::from(p.is_seed)));
        let entries = self
            .entries
            .iter()
            .map(|e| {
                let mine = self
                    .peers
                    .values()
                    .filter(|p| p.tx.is_some() && p.entry == e.key);
                let (peers, seeds, incoming, utp, webrtc, encrypted) =
                    mine.fold((0, 0, 0, 0, 0, 0), |(n, s, inc, u, w, enc), p| {
                        (
                            n + 1,
                            s + u32::from(p.is_seed),
                            inc + u32::from(!p.outbound),
                            u + u32::from(p.link.transport == Transport::Utp),
                            w + u32::from(p.link.transport == Transport::WebRtc),
                            enc + u32::from(p.link.encrypted),
                        )
                    });
                let (tracker_seeds, tracker_leechers) = e.voices.swarm_counts();
                EntryStats {
                    key: e.key,
                    paused: e.paused,
                    certificate: e.access.problem(SystemTime::now()),
                    downloaded: e.downloaded,
                    uploaded: e.uploaded,
                    download_rate: e.downloaded - e.last_downloaded,
                    upload_rate: e.uploaded - e.last_uploaded,
                    peers,
                    seeds,
                    incoming,
                    utp,
                    webrtc,
                    encrypted,
                    tracker_seeds,
                    tracker_leechers,
                }
            })
            .collect();
        let (wanted_total, wanted_have) = self
            .picker
            .as_ref()
            .map_or((self.layout.piece_count(), 0), Picker::wanted);
        let stats = TorrentStats {
            state,
            pieces_have: self
                .picker
                .as_ref()
                .map_or(pieces_have, |p| p.have().count_ones()),
            pieces_total: self.layout.piece_count(),
            wanted_total,
            wanted_have,
            finished: self.picker.is_some() && wanted_have == wanted_total,
            downloaded: self.downloaded,
            uploaded: self.uploaded,
            download_rate: self.downloaded - self.last_downloaded,
            upload_rate: self.uploaded - self.last_uploaded,
            peers,
            seeds,
            error: self.error.clone(),
            space: if wanted_have == wanted_total {
                SpaceState::None
            } else {
                self.space
            },
            entries,
        };
        self.stats.send_if_modified(|old| {
            if *old == stats {
                false
            } else {
                *old = stats;
                true
            }
        });
    }
}

/// The hashes a torrent is announced under, one lane each (see [`crate::announce`]): v1,
/// and the truncated v2 hash. The v1 hash first: the first lane is the one that reports
/// transfer.
pub(crate) fn announce_hashes(hashes: &InfoHashes) -> Vec<Sha1Hash> {
    let mut keys = Vec::new();
    if let Some(v1) = hashes.get_v1() {
        keys.push(v1);
    }
    if let Some(v2) = hashes.get_v2() {
        keys.push(v2.truncated());
    }
    keys
}

/// Send an announce over its uplink. It ends with the space's use of the interface, except for
/// a `stopped`, which is how that is told; one that isn't used at all any more refuses it too.
/// All but a `stopped` wait for their turn at the tracker (see [`crate::turns`]), in the order
/// of these calls.
pub(crate) fn send_announce(
    shared: &Arc<Shared>,
    tenant: &Arc<Tenant>,
    out: Outgoing,
    req: apitorrent_tracker::AnnounceRequest,
    seeking: Option<Seeking>,
) -> impl Future<Output = (Outgoing, Heard)> + use<> {
    // The account's voice is on one uplink of the several a public torrent may use.
    let lease = shared.lease(&out.uplink, tenant, out.voice.is_none());
    let shared = shared.clone();
    let goodbye = out.job.event == apitorrent_tracker::AnnounceEvent::Stopped;
    let turns = &out.uplink.turns;
    if goodbye {
        turns.withdraw(&out.job.url, req.info_hash, req.peer_id);
    }
    // A WebSocket tracker has one connection for all torrents.
    let place = (!goodbye && !is_websocket(&out.job.url)).then(|| {
        let wants_peers = req.num_want != Some(0);
        turns.line_up(&out.job.url, req.info_hash, req.peer_id, wants_peers)
    });
    async move {
        if is_websocket(&out.job.url) {
            let lease = Lease {
                webrtc: true,
                ..lease
            };
            let url = &out.job.url;
            let wanted = seeking.as_ref().map(|s| s.wanted.clone());
            let sending = webrtc::announce(shared, lease.clone(), seeking, url, req);
            let sending = Box::pin(sending);
            let result = if goodbye {
                Some(sending.await)
            } else {
                // Given up while it was under way, it says nothing about the tracker.
                let held = lease.hold(sending).await.ok();
                held.filter(|_| wanted.is_none_or(|w| w.holds()))
            };
            return (out, result);
        }
        drop(shared);
        let sending = async || {
            // The port may be another one since it got in line.
            let mut req = req.clone();
            req.port = out.uplink.port();
            let sources = out.uplink.sources();
            (sources, out.uplink.announce(&out.job.url, &req).await)
        };
        let result = match place {
            Some(place) => lease.hold(place.take(sending)).await.ok().flatten(),
            None => Some(Box::pin(sending()).await),
        };
        if let Some((sources, Ok(told))) = &result {
            // The tracker knows where we are now, whatever became of the entry.
            // One it saw while packets left from elsewhere isn't ours any more.
            let same = out.uplink.sources() == *sources;
            let ip = told.response.external_ip.filter(|_| same);
            out.uplink.reach.announced(ip, Instant::now());
        }
        (out, result.map(|(_, heard)| heard))
    }
}

/// The peer exchange a peer takes, and our id for it.
fn pex_with(peer: &PeerAddr) -> (&'static str, u8) {
    match peer {
        PeerAddr::Ip(_) | PeerAddr::WebRtc(_) => (names::UT_PEX, OUR_UT_PEX),
        PeerAddr::I2p(_) => (names::I2P_PEX, OUR_I2P_PEX),
    }
}

/// A peer exchange message. All its peers are on one network.
fn encode_pex(added: &[(PeerAddr, PexFlags)], dropped: &[PeerAddr]) -> Vec<u8> {
    let hash = |a: &PeerAddr| match a {
        PeerAddr::I2p(d) => Some(d.0),
        PeerAddr::Ip(_) | PeerAddr::WebRtc(_) => None,
    };
    let hashes = I2pPexMessage {
        added: (added.iter())
            .filter_map(|(a, f)| Some((hash(a)?, *f)))
            .collect(),
        dropped: dropped.iter().filter_map(hash).collect(),
    };
    if hashes != I2pPexMessage::default() {
        return hashes.encode();
    }
    PexMessage {
        added: (added.iter())
            .filter_map(|(a, f)| Some((a.socket()?, *f)))
            .collect(),
        dropped: dropped.iter().filter_map(PeerAddr::socket).collect(),
    }
    .encode()
}

/// The announce `out` makes, with `left` bytes still to download.
pub(crate) fn announce_request(
    out: &Outgoing,
    left: u64,
    finished: bool,
) -> apitorrent_tracker::AnnounceRequest {
    let job = &out.job;
    apitorrent_tracker::AnnounceRequest {
        info_hash: job.info_hash,
        peer_id: out.identity.peer_id,
        port: out.uplink.port(),
        uploaded: job.report.uploaded,
        downloaded: job.report.downloaded,
        left,
        event: job.event,
        // 0 once finished: a seed needs no peers from the tracker.
        num_want: Some(if finished { 0 } else { NUM_WANT }),
        key: out.identity.key,
        tracker_id: job.tracker_id.clone(),
    }
}

/// How many piece bytes may be read or waiting to go out for a peer uploading at `rate`
/// bytes a second: half a second's worth, within [`SEND_BUDGET_MIN`] and
/// [`SEND_BUDGET_MAX`].
fn send_budget(rate: u64) -> u64 {
    (rate / 2).clamp(SEND_BUDGET_MIN, SEND_BUDGET_MAX)
}

/// How many requests to keep outstanding to a peer sending `rate` bytes a second: enough
/// for `secs` seconds of it, at least `floor`, and no more than the peer takes
/// (`reqq`, or [`DEFAULT_PEER_REQQ`] when it doesn't say) or [`MAX_REQUEST_QUEUE`].
fn request_depth(rate: u64, secs: u64, floor: usize, peer_reqq: Option<u32>) -> usize {
    let cap = peer_reqq
        .map_or(DEFAULT_PEER_REQQ, |q| q as usize)
        .clamp(1, MAX_REQUEST_QUEUE);
    let for_rate = usize::try_from(rate * secs / u64::from(BLOCK_LEN)).unwrap_or(usize::MAX);
    // Not `clamp`: the floor may be above the peer's cap, and the cap wins.
    for_rate.max(floor).min(cap)
}

/// How many new pieces a torrent may start, given the session's free memory and the
/// torrent's own limit. A torrent with nothing in progress may always start one, so no
/// torrent starves while others hold the budget.
fn new_piece_room(
    layout: &Layout,
    in_progress: usize,
    session_available: u64,
    torrent_limit: Option<u64>,
) -> usize {
    let piece = layout.piece_length().max(1);
    let session = session_available / piece;
    let torrent = torrent_limit.map_or(u64::MAX, |limit| {
        limit.saturating_sub(in_progress as u64 * piece) / piece
    });
    let room = usize::try_from(session.min(torrent)).unwrap_or(usize::MAX);
    if in_progress == 0 { room.max(1) } else { room }
}

/// The only pieces that are wanted of some files, by the files' indexes. Pieces that aren't a
/// file's mean nothing there.
pub type FilePieces = HashMap<usize, Vec<Range<u32>>>;

/// Each piece gets the highest priority of the files it overlaps, as far as they want it. Pad
/// files don't count.
fn piece_priorities(layout: &Layout, file_prios: &[u8], only: &FilePieces) -> Vec<u8> {
    let mut out = vec![0u8; layout.piece_count() as usize];
    for (i, f) in layout.files().iter().enumerate() {
        if f.pad {
            continue;
        }
        let prio = file_prios[i];
        let mut want = |p: u32| out[p as usize] = out[p as usize].max(prio);
        let all = layout.file_pieces(i);
        match only.get(&i) {
            None => all.for_each(want),
            Some(some) => {
                for r in some {
                    (r.start.max(all.start)..r.end.min(all.end)).for_each(&mut want);
                }
            }
        }
    }
    out
}

/// Record the peer's full set of pieces (from a bitfield or have-all).
fn set_peer_has(picker: &mut Picker, peer: &mut Peer, has: Bitfield) {
    if peer.is_seed {
        picker.peer_seed_removed();
    } else {
        picker.peer_bitfield_lost(&peer.has);
    }
    peer.is_seed = has.is_full();
    if peer.is_seed {
        picker.peer_seed_added();
    } else {
        picker.peer_bitfield(&has);
    }
    peer.wanted =
        u32::try_from(has.iter_ones().filter(|&p| picker.is_wanted(p)).count()).expect("fits");
    peer.has = has;
}

/// Drop pieces from resume data whose files are missing or too short. That catches files
/// deleted or truncated while we weren't running, without hashing anything.
fn validate_resume(storage: &dyn Storage, layout: &Layout, mut have: Bitfield) -> Bitfield {
    if have.len() != layout.piece_count() {
        return Bitfield::new(layout.piece_count());
    }
    let sizes = storage.file_sizes();
    let placements = storage.placements();
    let pieces: Vec<u32> = have.iter_ones().collect();
    for piece in pieces {
        let ok = layout
            .segments(
                layout.piece_offset(piece),
                layout.piece_size(piece) as usize,
            )
            .iter()
            .all(|s| {
                s.pad
                    || if placements[s.file] == Placement::Parts {
                        storage.in_parts(piece)
                    } else {
                        sizes[s.file].is_some_and(|len| len >= s.file_offset + s.len as u64)
                    }
            });
        if !ok {
            have.clear(piece);
        }
    }
    have
}

/// Read a whole piece. `Ok(false)` when its data isn't there: a file is missing or too
/// short. Any other error (too many open files, a failing disk) is returned, so it isn't
/// taken for missing data.
fn read_piece(
    storage: &dyn Storage,
    layout: &Layout,
    piece: u32,
    buf: &mut Vec<u8>,
) -> std::io::Result<bool> {
    buf.resize(layout.piece_size(piece) as usize, 0);
    match storage.read(layout.piece_offset(piece), buf) {
        Ok(()) => Ok(true),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::UnexpectedEof
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// The pieces among `pieces` that read back and verify.
fn verify_pieces(
    storage: &dyn Storage,
    hashes: &PieceHashes,
    layout: &Layout,
    pieces: &[u32],
) -> std::io::Result<Vec<u32>> {
    let _open = hashes.open()?;
    let mut buf = Vec::new();
    let mut valid = Vec::new();
    for &p in pieces {
        if read_piece(storage, layout, p, &mut buf)? && hashes.verify(p, &buf)? == Verdict::Valid {
            valid.push(p);
        }
    }
    Ok(valid)
}

/// The pieces resume data claims that only lack a skipped file's part, which the part store
/// doesn't have: another client may have left it (see [`Storage::recover_shared`]).
fn lost_shared(
    storage: &dyn Storage,
    layout: &Layout,
    claimed: &Bitfield,
    known: &Bitfield,
) -> Vec<u32> {
    if claimed.len() != known.len() {
        return Vec::new();
    }
    let placements = storage.placements();
    claimed
        .iter_ones()
        .filter(|&p| !known.get(p) && !storage.in_parts(p) && is_shared(layout, &placements, p))
        .collect()
}

/// Whether a skipped file and a wanted one both have a part of `piece`.
fn is_shared(layout: &Layout, placements: &[Placement], piece: u32) -> bool {
    let size = layout.piece_size(piece) as usize;
    let segments = layout.segments(layout.piece_offset(piece), size);
    let skipped = |s: &crate::layout::Segment| placements[s.file] == Placement::Parts;
    let mut of_files = segments.iter().filter(|s| !s.pad).map(skipped);
    let Some(first) = of_files.next() else {
        return false;
    };
    of_files.any(|s| s != first)
}

/// Hash what is already on disk of `pieces` and return the pieces that verify, with those in
/// `have`, which aren't read.
fn check_existing(
    storage: &dyn Storage,
    hashes: &PieceHashes,
    layout: &Layout,
    mut have: Bitfield,
    pieces: &[u32],
) -> std::io::Result<Bitfield> {
    // Once for all the pieces; none of them can fail for want of its hash then.
    let _open = hashes.open()?;
    let mut recovered = false;
    let sizes = storage.file_sizes();
    let placements = storage.placements();
    let files = layout.files();
    let mut buf = Vec::new();
    for &piece in pieces {
        if have.get(piece) {
            continue;
        }
        if !storage.in_parts(piece) && is_shared(layout, &placements, piece) {
            let valid = |data: &[u8]| matches!(hashes.verify(piece, data), Ok(Verdict::Valid));
            if storage.recover_shared(piece, &valid)? {
                have.set(piece);
                recovered = true;
            }
            continue;
        }
        let offset = layout.piece_offset(piece);
        let size = layout.piece_size(piece) as usize;
        // Skip the read when any file under the piece is missing or too short.
        let present = layout.segments(offset, size).iter().all(|s| {
            s.pad
                || files[s.file].length == 0
                || if placements[s.file] == Placement::Parts {
                    storage.in_parts(piece)
                } else {
                    sizes[s.file].is_some_and(|len| len >= s.file_offset + s.len as u64)
                }
        });
        if !present {
            continue;
        }
        if read_piece(storage, layout, piece, &mut buf)?
            && hashes.verify(piece, &buf)? == Verdict::Valid
        {
            have.set(piece);
        }
    }
    if recovered {
        storage.sync()?;
    }
    Ok(have)
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};

    fn layout(piece_kib: u64) -> Layout {
        let bytes = TorrentBuilder::new("t", Version::V1)
            .piece_length(piece_kib * 1024)
            .file(FileSource::from_bytes(&[], vec![0; 1 << 20]))
            .build()
            .unwrap();
        Layout::from_info(&Torrent::from_bytes(&bytes).unwrap().info)
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init, reason = "lists of ranges")]
    fn some_pieces_of_a_file() {
        // Pieces 0 to 2 are the first file's, 2 to 4 the second's.
        let bytes = TorrentBuilder::new("t", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&["a"], vec![0; 40 * 1024]))
            .file(FileSource::from_bytes(&["b"], vec![0; 40 * 1024]))
            .build()
            .unwrap();
        let layout = Layout::from_info(&Torrent::from_bytes(&bytes).unwrap().info);
        let of = |prios: [u8; 2], only: &[(usize, Vec<Range<u32>>)]| {
            piece_priorities(&layout, &prios, &only.iter().cloned().collect())
        };
        assert_eq!(of([4, 1], &[]), [4, 4, 4, 1, 1]);
        assert_eq!(of([4, 1], &[(0, vec![0..1])]), [4, 0, 1, 1, 1]);
        // Only a file's own pieces count, and only if it is wanted.
        assert_eq!(of([4, 0], &[(0, vec![1..5])]), [0, 4, 4, 0, 0]);
        assert_eq!(of([0, 1], &[(0, vec![0..3]), (1, vec![])]), [0; 5]);
    }

    /// Storage whose every read fails with one error.
    #[derive(Debug)]
    struct Unreadable(std::io::ErrorKind);

    impl Storage for Unreadable {
        fn heap_bytes(&self) -> u64 {
            0
        }
        fn read(&self, _: u64, _: &mut [u8]) -> std::io::Result<()> {
            Err(self.0.into())
        }
        fn write(&self, _: u64, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn file_sizes(&self) -> Vec<Option<u64>> {
            vec![Some(1 << 20)]
        }
        fn placements(&self) -> Vec<Placement> {
            vec![Placement::Save]
        }
        fn in_parts(&self, _: u32) -> bool {
            false
        }
        fn set_placement(&self, _: usize, _: Placement, _: &[u32]) -> std::io::Result<()> {
            Ok(())
        }
        fn sync(&self) -> std::io::Result<()> {
            Ok(())
        }
        fn create_empty_files(&self) -> std::io::Result<()> {
            Ok(())
        }
        fn delete(&self, _: Option<&HashSet<usize>>) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Found by the benchmarks: past the open-file limit, complete torrents checked as
    /// having nothing and showed as downloading, with no error. A read that fails for a
    /// reason other than missing data now fails the check.
    #[test]
    fn a_check_fails_on_errors_other_than_missing_data() {
        let bytes = TorrentBuilder::new("t", Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[], vec![0; 1 << 20]))
            .build()
            .unwrap();
        let info = Torrent::from_bytes(&bytes).unwrap().info;
        let layout = Layout::from_info(&info);
        let hashes = PieceHashes::from_info(&info, HashMap::new());
        let too_many = Unreadable(std::io::ErrorKind::Other);
        let none = || Bitfield::new(layout.piece_count());
        let all: Vec<u32> = (0..layout.piece_count()).collect();
        assert!(check_existing(&too_many, &hashes, &layout, none(), &all).is_err());
        assert!(verify_pieces(&too_many, &hashes, &layout, &[0]).is_err());
        for missing in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::UnexpectedEof,
        ] {
            let have =
                check_existing(&Unreadable(missing), &hashes, &layout, none(), &all).unwrap();
            assert_eq!(have.count_ones(), 0);
            assert!(
                verify_pieces(&Unreadable(missing), &hashes, &layout, &[0])
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn send_budget_follows_the_rate() {
        assert_eq!(send_budget(0), SEND_BUDGET_MIN);
        assert_eq!(send_budget(1024 * 1024), 512 * 1024);
        assert_eq!(send_budget(u64::MAX), SEND_BUDGET_MAX);
    }

    #[test]
    fn request_depth_follows_the_rate_within_the_peers_queue() {
        let block = u64::from(BLOCK_LEN);
        // Slow or new peers get the floor.
        assert_eq!(request_depth(0, 3, 64, Some(2000)), 64);
        // Three seconds of a 10 MiB/s peer: 1920 blocks, capped at 500.
        assert_eq!(request_depth(640 * block, 3, 64, Some(2000)), 500);
        assert_eq!(request_depth(100 * block, 3, 64, Some(2000)), 300);
        assert_eq!(request_depth(100 * block, 1, 16, Some(2000)), 100);
        // Never more than the peer takes, even below the floor.
        assert_eq!(request_depth(100 * block, 3, 64, Some(250)), 250);
        assert_eq!(request_depth(0, 3, 64, Some(16)), 16);
        assert_eq!(request_depth(100 * block, 3, 64, None), DEFAULT_PEER_REQQ);
        assert_eq!(request_depth(0, 3, 64, Some(0)), 1);
    }

    #[test]
    fn new_piece_room_respects_both_budgets() {
        let l = layout(64);
        let piece = 64 * 1024;
        assert_eq!(new_piece_room(&l, 0, 10 * piece, None), 10);
        assert_eq!(new_piece_room(&l, 3, 10 * piece, Some(5 * piece)), 2);
        assert_eq!(new_piece_room(&l, 6, 10 * piece, Some(5 * piece)), 0);
        assert_eq!(new_piece_room(&l, 2, piece - 1, None), 0);
        assert_eq!(new_piece_room(&l, 0, 0, Some(0)), 1, "never starved");
    }
}
