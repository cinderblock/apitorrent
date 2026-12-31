//! Types of the apitorrent HTTP and WebSocket API (`/api/v1`).
//!
//! These are the wire contract between the server and every client: the web UI, the desktop
//! app, the CLI and plugins. TypeScript definitions are generated from them (run
//! `cargo test -p apitorrent-types export_bindings`), so the UI cannot drift from the server.
//!
//! JSON field names are camelCase. Byte counts and rates are plain numbers (bytes and
//! bytes per second); timestamps are milliseconds since the Unix epoch.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

pub mod announce;
pub mod auth;
pub mod automation;
pub mod backup;
pub mod blocklist;
pub mod bulk;
pub mod cleanup;
pub mod countries;
pub mod create;
pub mod cross_seed;
pub mod downloads;
pub mod files;
pub mod filters;
pub mod folders;
pub mod following;
pub mod i2p;
pub mod leftovers;
pub mod library;
pub mod links;
pub mod log;
pub mod media;
pub mod memory;
pub mod moves;
pub mod network;
pub mod pack;
pub mod pieces;
pub mod plugins;
pub mod programs;
pub mod read_only_folder;
pub mod search;
pub mod share;
pub mod spaces;
pub mod speeds;
pub mod ssl;
pub mod storage;
pub mod tags;
pub mod tls;
pub mod transfer;
pub mod trash;
pub mod unpack;
pub mod update;
pub mod usenet;
pub mod users;
pub mod watch;

/// The API version in the URL prefix.
pub const API_VERSION: u32 = 1;

/// A torrent's id: its v2 info-hash in hex if it has one, otherwise its v1 info-hash.
/// Stable across restarts and the same on every instance.
pub type TorrentId = String;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TorrentState {
    /// A magnet link whose info dictionary is still being fetched from peers.
    Metadata,
    /// Checking files already on disk.
    Checking,
    Downloading,
    /// Every wanted piece is downloaded; uploading to others.
    Seeding,
    Paused,
    /// Waiting for a free slot in the queue (see [`QueueSettings`]).
    Queued,
    Error,
    /// Its files are being moved to another folder, or waiting their turn to be.
    Moving,
}

/// `POST /torrents/{id}/peers`: peers to try now. Not for private torrents, whose peers come
/// from their trackers alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AddPeersRequest {
    /// `203.0.113.5:6881`, `[2001:db8::1]:6881`, or a name on I2P ending in `.b32.i2p` each. One
    /// that isn't refuses them all.
    pub peers: Vec<String>,
}

/// What became of the peers of an [`AddPeersRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AddPeersReport {
    /// In the order of the request, each address once.
    pub peers: Vec<AddedPeer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AddedPeer {
    pub address: String,
    pub outcome: AddPeerOutcome,
    /// For `failed`, what went wrong.
    pub detail: Option<Text>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AddPeerOutcome {
    Connected,
    AlreadyConnected,
    /// Not known yet: it is being tried, or next in line.
    Connecting,
    /// It couldn't be reached now, directly or through the proxy. It is tried again later.
    Failed,
    /// Kept until the torrent runs.
    NotRunning,
    /// Kept until a connection closes: the torrent, its group, its space, or the server has as
    /// many as it may.
    NoSlot,
    /// Kept until one of the network interfaces torrents may use is up and can reach it, or
    /// for one on I2P until that is up.
    NoNetwork,
    /// Refused: it is on I2P and the torrent isn't, or the other way around.
    OtherNetwork,
    /// Refused: its address is banned.
    Banned,
    /// Refused: its address is on a blocklist.
    Blocklisted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent facts")]
pub struct TorrentSummary {
    pub id: TorrentId,
    /// The space the torrent is in (see [`spaces`]). The same torrent can be in several,
    /// each with its own summary. Daemons from before spaces don't send it: `default`.
    #[ts(type = "number")]
    #[serde(default = "spaces::default_space")]
    pub space: spaces::SpaceId,
    /// The name it is shown under (see [`files::SetNameRequest`]).
    pub name: String,
    /// The file or folder in `save_path` with all of its files, when that isn't `name`:
    /// something was renamed. Empty when no one folder has them all. Daemons from before
    /// this don't send it.
    #[serde(default)]
    pub root: Option<String>,
    /// The folder its files are in until it is complete, instead of `save_path` (see
    /// [`files::UnfinishedFiles`]). Daemons from before this don't send it.
    #[serde(default)]
    pub unfinished_dir: Option<String>,
    /// The folder it downloads to, while the disk there has less free than
    /// [`Settings::min_free_space`] and it waits for room. Daemons from before this don't
    /// send it.
    #[serde(default)]
    pub low_space_on: Option<String>,
    /// Whether the files it downloads have their whole space on the disk; `None` when it
    /// doesn't reserve it (see [`Settings::reserve_space`]), hasn't yet, or is complete.
    /// Daemons from before this don't send it.
    #[serde(default)]
    pub reservation: Option<files::Reservation>,
    /// Nothing is downloaded, because every file matched a pattern of
    /// [`Settings::skip_files`]. Daemons from before this don't send it.
    #[serde(default)]
    pub all_skipped: bool,
    pub info_hash_v1: Option<String>,
    pub info_hash_v2: Option<String>,
    pub state: TorrentState,
    /// Fraction of the *wanted* pieces downloaded, 0 to 1. Skipped files don't count, so
    /// a finished torrent shows 1 even when some files are skipped.
    pub progress: f64,
    /// Total size of the torrent's files.
    #[ts(type = "number")]
    pub size: u64,
    pub pieces_have: u32,
    pub pieces_total: u32,
    /// All-time totals, including previous sessions.
    #[ts(type = "number")]
    pub downloaded: u64,
    #[ts(type = "number")]
    pub uploaded: u64,
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    pub peers: u32,
    pub seeds: u32,
    /// When the torrent was added, in ms since the Unix epoch. An imported torrent keeps
    /// the date its other client added it (see `imported_at`).
    #[ts(type = "number")]
    pub added_at: i64,
    /// When it first had every file it wants, in ms since the Unix epoch; `None` until then,
    /// and for a torrent that finished without its date being recorded. An imported torrent
    /// keeps the date it finished in its other client. Daemons from before this don't send it.
    #[ts(type = "number | null")]
    #[serde(default)]
    pub completed_at: Option<i64>,
    /// When it was imported from another client, in ms since the Unix epoch; `None` for a
    /// torrent added here. Daemons from before this don't send it.
    #[ts(type = "number | null")]
    #[serde(default)]
    pub imported_at: Option<i64>,
    pub label: Option<String>,
    /// Its tags, sorted (see [`tags`]). Daemons from before this don't send them.
    #[serde(default)]
    pub tags: Vec<String>,
    pub save_path: String,
    pub private: bool,
    /// The networks it is on. While I2P isn't up (see [`SessionStats::i2p`]), one that is only
    /// there waits. Daemons from before this don't send it.
    #[serde(default)]
    pub network: i2p::TorrentNetwork,
    pub error: Option<Text>,
    /// Why an SSL torrent can't connect to its peers, which `error` says in words. While it
    /// should run, its state is `error`. Daemons from before SSL torrents don't send it.
    #[serde(default)]
    pub certificate_problem: Option<ssl::CertificateProblem>,
    /// Position in the queue; lower runs first.
    pub queue_position: u32,
    /// Started by force: it runs whatever the queue says (see [`ForceStartRequest`]).
    /// Daemons from before this don't send it.
    #[serde(default)]
    pub forced: bool,
    /// The group whose shared limits apply, chosen by label.
    pub group: Option<String>,
    /// The torrent that replaced this one: a pack that holds all of its files, or a newer
    /// version (see `superseded_by_update`).
    pub superseded_by: Option<TorrentId>,
    /// `superseded_by` is a newer version, which needn't hold any of this one's files.
    #[serde(default)]
    pub superseded_by_update: bool,
    /// Imported from another client, which may still run it. Starting it here pauses it in
    /// that client first. Daemons from before this don't send it.
    #[serde(default)]
    pub waiting_in: Option<ImportOrigin>,
    /// Imported from a `.torrent` file left in another client's folder, which that client
    /// itself didn't list (so it never ran there).
    #[serde(default)]
    pub leftover_in: Option<ImportOrigin>,
    /// Unique lowercase tracker hostnames, in tier order (the first is the primary tracker).
    /// Daemons from before this don't send it.
    #[serde(default)]
    pub trackers: Vec<String>,
    /// Swarm seeders reported by the trackers (highest across announcing trackers), or
    /// `None` until an announce answers.
    #[serde(default)]
    pub tracker_seeds: Option<u32>,
    /// Swarm leechers reported by the trackers (highest across announcing trackers), or
    /// `None` until an announce answers.
    #[serde(default)]
    pub tracker_leechers: Option<u32>,
    /// The torrent's own download rate limit in bytes/sec (0: unlimited).
    #[ts(type = "number")]
    #[serde(default)]
    pub download_limit: u64,
    /// The torrent's own upload rate limit in bytes/sec (0: unlimited).
    #[ts(type = "number")]
    #[serde(default)]
    pub upload_limit: u64,
    /// Time spent seeding in seconds, rounded down to whole minutes in summaries so idle
    /// seeding torrents don't broadcast a sync patch every second.
    #[ts(type = "number")]
    #[serde(default)]
    pub seeding_secs: u64,
    /// Bytes of this torrent's files supplied by the content library.
    #[ts(type = "number")]
    #[serde(default)]
    pub library_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TorrentFile {
    pub index: u32,
    /// Path inside the save directory, joined with `/`: the one it was renamed to, if it
    /// was (see [`files::RenamePathRequest`]).
    pub path: String,
    /// Its path as the torrent has it, when `path` is another. Daemons from before this
    /// don't send it.
    #[serde(default)]
    pub original_path: Option<String>,
    #[ts(type = "number")]
    pub length: u64,
    /// 0 means skipped.
    pub priority: u8,
    /// Fraction of the file's pieces downloaded, 0 to 1.
    pub progress: f64,
    pub placement: FilePlacement,
    /// Where the file's bytes came from, when the content library supplied some of them
    /// instead of peers. Daemons from before this don't send it.
    #[serde(default)]
    pub reused: Option<FileReuse>,
    /// Downloaded front to back, to be read while it downloads.
    #[serde(default)]
    pub sequential: bool,
    /// Where the file was moved when it completed (see [`files::MoveCompleted`]); `null`
    /// while it is in the save directory.
    #[serde(default)]
    pub moved_to: Option<String>,
    /// Where the file is for now, while it isn't complete or waits for the others (see
    /// [`files::UnfinishedFiles`]); `null` when it is at its final place.
    #[serde(default)]
    pub unfinished_path: Option<String>,
    /// Why moving it failed, the last time it was tried.
    #[serde(default)]
    pub move_error: Option<Text>,
    /// The pattern of [`Settings::skip_files`] that skipped it, while it is skipped.
    #[serde(default)]
    pub skipped_by: Option<String>,
}

/// How much of a file the content library supplied, and from where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FileReuse {
    /// The torrent the bytes came from. It may have been removed since.
    pub source_id: TorrentId,
    /// Its name, as it was then.
    pub source_name: String,
    pub method: ReuseMethod,
    /// Bytes of the file that were verified without being downloaded.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// How the content library supplied a file's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ReuseMethod {
    /// A hard link: both torrents share one file on disk.
    HardLink,
    /// A copy-on-write clone (Btrfs, XFS, APFS, `ReFS`): a private file sharing extents.
    Clone,
    /// A plain copy (another volume).
    Copy,
    /// Piece by piece, from a torrent with the same file that was still downloading too.
    PieceSharing,
}

/// Where a file's data is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum FilePlacement {
    /// In the save directory.
    Save,
    /// Deselected, and kept in the torrent's held area so it can come back without a
    /// download.
    Held,
    /// Not in the save directory. Only bytes that share pieces with wanted files are kept,
    /// in the torrent's part store.
    Parts,
}

/// What happens to a file that is deselected after some of it was downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum UnwantedPolicy {
    /// Move it to the held area (the default).
    #[default]
    Hold,
    /// Delete it.
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetUnwantedPolicyRequest {
    pub policy: UnwantedPolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReleaseHeldRequest {
    /// [`TorrentFile::index`] of each file to release. Omit to release every held file.
    #[serde(default)]
    pub files: Option<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TorrentDetail {
    pub summary: TorrentSummary,
    /// The torrent's own name, when it is shown under another (see
    /// [`files::SetNameRequest`]). Daemons from before this don't send it.
    #[serde(default)]
    pub original_name: Option<String>,
    /// The place that was taken when the torrent was added, so that it kept its own top folder
    /// (or none) instead of what was asked for (see [`files::TopFolder`]). Below its save path.
    #[serde(default)]
    pub top_folder_clash: Option<String>,
    pub files: Vec<TorrentFile>,
    pub trackers: Vec<Vec<String>>,
    /// The addresses it can also be downloaded from over HTTP. Daemons from before this don't
    /// send them.
    #[serde(default)]
    pub web_seeds: Vec<String>,
    pub comment: Option<String>,
    pub created_by: Option<String>,
    #[ts(type = "number | null")]
    pub creation_date: Option<i64>,
    #[ts(type = "number")]
    pub piece_length: u64,
    pub magnet: String,
    pub unwanted_policy: UnwantedPolicy,
    pub limits: TorrentLimits,
    /// The naming the torrent's files were laid out with.
    pub naming: NamingPolicy,
    pub peers: Vec<PeerInfo>,
    /// Whose data the peers' countries are from; null while they aren't looked up.
    #[serde(default)]
    pub countries_from: Option<countries::CountriesFrom>,
    pub tracker_status: Vec<TrackerInfo>,
    /// The torrent's own seed limits (`null`: its group's or the instance's).
    pub seed_limits: Option<SeedLimits>,
    /// The limits that apply, wherever they come from.
    pub effective_seed_limits: SeedLimits,
    /// Time spent seeding, across restarts.
    #[ts(type = "number")]
    pub seeding_secs: u64,
    /// How much of that has gone by since it last uploaded anything.
    #[ts(type = "number")]
    #[serde(default)]
    pub idle_secs: u64,
    /// The limits were reached and acted on. A torrent resumed by hand afterwards seeds on
    /// until its own limits change.
    pub seed_limit_reached: bool,
    /// Bytes of this torrent's files the content library supplied, so they weren't
    /// downloaded (the sum of the files' `reused` bytes).
    #[ts(type = "number")]
    #[serde(default)]
    pub library_bytes: u64,
    /// The torrent's own file order (`null`: its group's or the instance's).
    #[serde(default)]
    pub file_order: Option<files::FileOrder>,
    /// The file order that applies, wherever it comes from.
    #[serde(default)]
    pub effective_file_order: files::FileOrder,
    /// The torrent's own move-when-complete setting (`null`: its group's, its space's, or the
    /// instance's).
    #[serde(default)]
    pub move_completed: Option<files::MoveCompleted>,
    /// The setting that applies, wherever it comes from.
    #[serde(default)]
    pub effective_move_completed: files::MoveCompleted,
    /// The torrent's own setting for unpacking its archives (`null`: its group's or the
    /// instance's).
    #[serde(default)]
    pub unpack: Option<unpack::Unpack>,
    /// The setting that applies, wherever it comes from.
    #[serde(default)]
    pub effective_unpack: unpack::Unpack,
    /// The archives in it, and how far each is.
    #[serde(default)]
    pub archives: Vec<unpack::TorrentArchive>,
    /// Each file's first and last piece first (see [`files::SetFirstLastRequest`]).
    #[serde(default)]
    pub first_last: bool,
    /// Super-seeding (see [`files::SetSuperSeedRequest`]).
    #[serde(default)]
    pub super_seed: bool,
    /// What its certificates say, for an SSL torrent. Null for any other. Daemons from before SSL
    /// torrents don't send it.
    #[serde(default)]
    pub ssl: Option<ssl::SslStatus>,
}

/// A connected peer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PeerInfo {
    /// `ip:port`, or for a peer on I2P its name there, ending in `.b32.i2p`.
    pub address: String,
    pub client: String,
    pub progress: f64,
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    #[ts(type = "number")]
    pub downloaded: u64,
    #[ts(type = "number")]
    pub uploaded: u64,
    /// One letter each, like other clients show: `O` outbound, `C` we choke it, `I` we're
    /// interested, `c` it chokes us, `i` it's interested, `P` on parole, `U` over uTP,
    /// `W` over WebRTC, `E` encrypted.
    pub flags: String,
    /// The two-letter code of the country its address is in; null when that isn't known.
    #[serde(default)]
    pub country: Option<String>,
}

/// A tracker and how its last announce went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrackerInfo {
    pub url: String,
    pub tier: u32,
    pub peers: Option<u32>,
    pub seeders: Option<u32>,
    pub leechers: Option<u32>,
    pub error: Option<Text>,
    pub warning: Option<String>,
    /// What's wrong with the tracker's responses that apitorrent works around.
    pub notes: Vec<TrackerNote>,
    /// When the next announce to it goes (Unix milliseconds); null while one is under way,
    /// while the torrent isn't running, and for a tracker its tier isn't using.
    #[serde(default)]
    #[ts(type = "number | null")]
    pub next_announce_at: Option<i64>,
    /// The torrent can't use it as things are, so nothing is ever sent there. Daemons from
    /// before this don't send it.
    #[serde(default)]
    pub unused: bool,
}

/// Something wrong with a tracker's responses that apitorrent works around.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum TrackerNote {
    /// It sends `bytes` after its bencoded response, which are ignored.
    TrailingData { bytes: u32 },
}

/// Session-wide numbers for a status bar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SessionStats {
    /// Peer connections whose handshake has finished. Ones still connecting are in
    /// `connection_stats`.
    pub connections: u32,
    #[ts(type = "number")]
    pub memory_used: u64,
    #[ts(type = "number")]
    pub memory_limit: u64,
    pub banned: u32,
    /// The port peers connect to.
    pub peer_port: u16,
    /// Nodes in the DHT's routing tables, or null when the DHT is off.
    pub dht_nodes: Option<u32>,
    /// The router's port forwards; null when port forwarding is off.
    #[serde(default)]
    pub port_forward: Option<PortForwardStatus>,
    /// Whether peers on the internet can connect in, and our public address.
    #[serde(default)]
    pub reachability: Reachability,
    /// Bytes the content library supplied across the torrents here, so they weren't
    /// downloaded.
    #[ts(type = "number")]
    #[serde(default)]
    pub library_bytes: u64,
    /// Which server-wide speed limits are in force.
    #[serde(default)]
    pub alt_speeds: speeds::AltSpeedsStatus,
    /// The network interfaces the torrents here may use (the space's own, or the server's),
    /// the main ones first; empty when they may use any. The peer port, the port forward, and
    /// the reachability above are the first one's that is up.
    #[serde(default)]
    pub networks: Vec<network::NetworkStatus>,
    /// How I2P is doing. Daemons from before this don't send it.
    #[serde(default)]
    pub i2p: i2p::I2pStatus,
    /// Breakdown of peer connections and limits for the status bar hover.
    #[serde(default)]
    pub connection_stats: Option<ConnectionStats>,
    /// Detailed DHT routing table and query counters, or null when the DHT is off.
    #[serde(default)]
    pub dht: Option<DhtDetail>,
    /// Why the DHT is off, when `dht` is null.
    #[serde(default)]
    pub dht_off_reason: Option<DhtOffReason>,
}

/// Live peer connection breakdown and limits, for the status bar hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
#[allow(clippy::struct_excessive_bools)]
pub struct ConnectionStats {
    /// Instance-wide connection slot limit (0 is unlimited).
    pub max: u32,
    /// Connection slots in use across the instance: open connections plus ones still
    /// connecting. `max` limits these.
    pub slots: u32,
    /// Outgoing connection attempts currently in progress.
    pub half_open: u32,
    /// Half-open limit (0 is unlimited).
    pub max_half_open: u32,
    /// New outgoing connection attempts allowed per second (0 is unlimited).
    pub connect_rate: u32,
    /// Open connections in the caller's space, when the request is scoped to a space.
    pub space: Option<u32>,
    /// Connection slots in use in the caller's space (open plus connecting), when the
    /// request is scoped to a space. `space_max` limits these.
    pub space_slots: Option<u32>,
    /// The caller's space connection slot limit (0 is no limit of its own).
    pub space_max: u32,
    /// Connected seeds across the instance's torrents.
    pub seeds: u32,
    /// Connected leechers across the instance's torrents.
    pub leechers: u32,
    /// Incoming peer connections across the instance.
    pub incoming: u32,
    /// Outgoing peer connections across the instance.
    pub outgoing: u32,
    /// Connected peers using uTP.
    pub utp_peers: u32,
    /// Connected peers using WebRTC.
    pub webrtc_peers: u32,
    /// Connected peers using TCP.
    pub tcp_peers: u32,
    /// Connected peers using MSE/RC4 payload encryption.
    pub encrypted: u32,
    /// Whether uTP is active on this session.
    pub utp: bool,
    /// Whether peers may be met over WebRTC now: it is on, and no proxy rules it out.
    pub webrtc: bool,
    /// Encryption policy for new peer connections.
    pub encryption: EncryptionPolicy,
    /// Peer connections go through a proxy (TCP only).
    pub proxy_peers: bool,
    /// Force proxy is active (no incoming, DHT, LSD, or uTP).
    pub force_proxy: bool,
}

/// One DHT address family's routing table on one network interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DhtTableStats {
    /// The network interface it is on; null when torrents may use any.
    pub interface: Option<String>,
    pub nodes: u32,
    pub good: u32,
    pub buckets: u32,
    pub port: Option<u16>,
    pub external_ip: Option<String>,
}

/// Detailed DHT status and session counters, for the status bar hover.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct DhtDetail {
    pub read_only: bool,
    /// The routing tables, one for each network interface the space's torrents use.
    pub ipv4: Vec<DhtTableStats>,
    pub ipv6: Vec<DhtTableStats>,
    pub active_lookups: u32,
    pub pending_queries: u32,
    pub stored_info_hashes: u32,
    pub stored_peers: u32,
    #[ts(type = "number")]
    pub queries_sent: u64,
    #[ts(type = "number")]
    pub responses_received: u64,
    #[ts(type = "number")]
    pub timeouts: u64,
    #[ts(type = "number")]
    pub queries_received: u64,
    #[ts(type = "number")]
    pub errors_received: u64,
    #[ts(type = "number")]
    pub rate_limited: u64,
}

/// Why the DHT is not running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum DhtOffReason {
    /// Turned off in discovery settings or by `--no-dht`.
    Disabled,
    /// Force proxy is active, which keeps the DHT off until restart.
    ForceProxy,
    /// On, but not running now: the network interfaces torrents may use are down, or the
    /// sockets there couldn't be opened.
    Offline,
}

/// A torrent's own limits. 0 or null means no limit of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TorrentLimits {
    /// Bytes per second.
    #[ts(type = "number")]
    #[serde(default)]
    pub download_rate: u64,
    #[ts(type = "number")]
    #[serde(default)]
    pub upload_rate: u64,
    /// Peers at once; null uses the server's default.
    #[serde(default)]
    pub max_connections: Option<u32>,
    /// Peers uploaded to at once; null uses the server's default.
    #[serde(default)]
    pub upload_slots: Option<u32>,
}

/// When a finished torrent stops seeding: at the first of these it reaches. 0 means no limit
/// of that kind; with none set it seeds for ever.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SeedLimits {
    /// Stop at this share ratio: uploaded divided by downloaded (by the size, for a
    /// torrent that downloaded nothing, such as one that came from the library).
    pub ratio: f64,
    /// Stop after seeding this many minutes in total, across restarts.
    pub seed_minutes: u32,
    /// Stop after seeding this many minutes on end without uploading anything. Time spent
    /// stopped doesn't count, a restart of the server doesn't start it over, and resuming the
    /// torrent by hand does.
    pub idle_minutes: u32,
    pub action: SeedLimitAction,
}

impl SeedLimits {
    /// Whether any limit is set.
    pub fn active(&self) -> bool {
        self.ratio > 0.0 || self.seed_minutes > 0 || self.idle_minutes > 0
    }
}

/// What happens to a torrent that reaches its seed limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SeedLimitAction {
    /// Pause it. Resuming it by hand lets it seed on.
    #[default]
    Pause,
    /// Remove it from apitorrent; its files stay.
    Remove,
    /// Remove it and delete its files.
    RemoveWithData,
}

/// A torrent's own seed limits. `null` follows its group's, or the instance's.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetSeedLimitsRequest {
    pub limits: Option<SeedLimits>,
}

fn default_max_open_files() -> u32 {
    512
}

/// Instance-wide settings. Rates are bytes per second; 0 means unlimited throughout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Settings {
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    /// Open peer connections across all torrents.
    pub max_connections: u32,
    /// Outgoing connection attempts in progress at once.
    pub max_half_open: u32,
    /// New outgoing connection attempts per second.
    pub connect_rate: u32,
    /// Torrent data files kept open at once, across all torrents; past it, the one used
    /// longest ago closes. 0 is no limit of its own. Either way the server keeps to a
    /// quarter of the open files its system allows.
    #[serde(default = "default_max_open_files")]
    pub max_open_files: u32,
    /// Bytes to keep free on every disk torrents download to. Below it, the downloads there
    /// wait, those started by force too, and go on once there is room. Seeding goes on. 0 is
    /// no floor.
    #[serde(default)]
    #[ts(type = "number")]
    pub min_free_space: u64,
    pub queue: QueueSettings,
    /// Downloads that aren't torrents.
    #[serde(default)]
    pub downloads: downloads::DownloadSettings,
    pub groups: Vec<GroupSettings>,
    /// How file names are made safe for new torrents. Existing torrents keep theirs.
    #[serde(default)]
    pub naming: NamingPolicy,
    #[serde(default)]
    pub library: LibrarySettings,
    /// Encryption for peer connections. New connections use a change; open ones keep
    /// theirs.
    #[serde(default)]
    pub encryption: EncryptionPolicy,
    /// When finished torrents stop seeding, unless their group or the torrent itself says
    /// otherwise.
    #[serde(default)]
    pub seed_limits: SeedLimits,
    /// The port peers connect to (TCP, and UDP for uTP). Picked at random from a high
    /// range on the first start and kept; 0 picks a new one on the next start. Applies on
    /// restart. The daemon's `--peer-listen` (or a desktop profile's port) overrides it.
    #[serde(default)]
    pub peer_port: u16,
    /// The DHT's UDP port, chosen and kept like `peer_port`. `--dht-port` overrides it.
    #[serde(default)]
    pub dht_port: u16,
    /// Finding peers beyond the trackers, and opening the ports on the router. Applies on
    /// restart; the daemon's `--no-dht` and `--no-lsd` turn those off whatever this says.
    #[serde(default)]
    pub discovery: DiscoverySettings,
    /// The order torrents' files download in, unless their group or the torrent itself
    /// says otherwise.
    #[serde(default)]
    pub file_order: files::FileOrder,
    /// Moving completed files, unless their group or the torrent itself says otherwise.
    #[serde(default)]
    pub move_completed: files::MoveCompleted,
    /// Unpacking the archives of finished torrents, unless their group or the torrent itself
    /// says otherwise.
    #[serde(default)]
    pub unpack: unpack::Unpack,
    /// Passwords to try on archives that need one. Write-only: the API never sends them back
    /// (see `unpack_password_count`). A settings update without them keeps the stored ones;
    /// an empty list removes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unpack_passwords: Option<Vec<String>>,
    /// Read-only: how many passwords are stored. Ignored in updates.
    #[serde(default)]
    pub unpack_password_count: u32,
    /// What happens to Usenet posts once they are downloaded.
    #[serde(default)]
    pub usenet: usenet::UsenetSettings,
    /// Where new torrents' files are, and what they are called, until they are complete.
    #[serde(default)]
    pub unfinished: files::UnfinishedFiles,
    /// Take the whole space of a new torrent's files on the disk before they download, where
    /// the file system can. Torrents already here, and imported ones, stay as they are.
    #[serde(default)]
    pub reserve_space: bool,
    /// Files new torrents leave out.
    #[serde(default)]
    pub skip_files: files::SkipFiles,
    /// The folder new torrents' files are in.
    #[serde(default)]
    pub top_folder: files::TopFolder,
    /// Trackers every new torrent also announces to, in tiers after its own. Never a private
    /// torrent, nor one imported from another client. Torrents already here keep theirs.
    #[serde(default)]
    pub new_torrent_trackers: Vec<Vec<String>>,
    /// Folders on the server whose `.torrent` and `.magnet` files are added.
    #[serde(default)]
    pub watch_folders: Vec<watch::WatchFolder>,
    /// Searching other indexers for finished torrents, to seed them there too.
    #[serde(default)]
    pub cross_seed: cross_seed::CrossSeedSettings,
    /// A proxy for peer, web seed and tracker connections. Applies at once to new
    /// connections.
    #[serde(default)]
    pub proxy: ProxySettings,
    /// A blocklist kept up to date from a file or a URL.
    #[serde(default)]
    pub blocklist: blocklist::BlocklistSettings,
    /// Whether peers' countries are looked up, and in what.
    #[serde(default)]
    pub peer_countries: countries::PeerCountriesSettings,
    /// A second pair of server-wide rates, for parts of the week or at the flip of a switch.
    #[serde(default)]
    pub alt_speeds: speeds::AltSpeeds,
    /// Whether removed files go to a trash, and how long they stay there.
    #[serde(default)]
    pub trash: trash::TrashSettings,
    /// The finished files as a read-only folder for other programs on the server's machine.
    /// Applies at once; `GET /read-only-folder` says how it goes.
    #[serde(default)]
    pub read_only_folder: read_only_folder::ReadOnlyFolder,
    /// Automatic backups, and where backups go.
    #[serde(default)]
    pub backup: backup::BackupSettings,
    /// The films, music, and pictures shared with TVs and with other apitorrent servers.
    #[serde(default)]
    pub media: media::MediaSettings,
    /// The network interfaces torrent traffic uses. Applies at once. A settings update
    /// without it keeps the stored ones, so a client that doesn't know this setting can't
    /// send traffic out another way; the API always gives it.
    #[serde(default)]
    #[ts(as = "network::NetworkSettings")]
    pub networks: Option<network::NetworkSettings>,
    /// The I2P router for torrents on I2P. Applies at once. A settings update without it keeps
    /// the stored one; the API always gives it.
    #[serde(default)]
    #[ts(as = "i2p::I2pSettings")]
    pub i2p: Option<i2p::I2pSettings>,
    /// Peers in web browsers. A settings update without it keeps the stored one, so a client
    /// that doesn't know this setting can't turn it on; the API always gives it.
    #[serde(default)]
    #[ts(as = "network::WebRtcSettings")]
    pub webrtc: Option<network::WebRtcSettings>,
    /// The server for AI assistants, at `/mcp`.
    #[serde(default)]
    pub mcp: McpSettings,
}

/// The Model Context Protocol server, which lets AI assistants use apitorrent with an API
/// token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct McpSettings {
    pub enabled: bool,
}

impl Settings {
    /// The settings as the API shows them: secrets left out (see
    /// [`ProxySettings::password`], [`i2p::RouterProxy::password`],
    /// [`Settings::unpack_passwords`], and [`backup::BackupSettings::passphrase`]).
    #[must_use]
    pub fn redacted(mut self) -> Self {
        let passwords = self.unpack_passwords.take().map_or(0, |p| p.len());
        self.unpack_password_count = u32::try_from(passwords).unwrap_or(u32::MAX);
        self.proxy.password_set = self.proxy.password.as_ref().is_some_and(|p| !p.is_empty());
        self.proxy.password = None;
        if let Some(p) = self.i2p.as_mut().and_then(i2p::I2pSettings::own_proxy_mut) {
            p.password_set = p.password.as_ref().is_some_and(|p| !p.is_empty());
            p.password = None;
        }
        let passphrase = self.backup.passphrase.take();
        self.backup.passphrase_set = passphrase.is_some_and(|p| !p.is_empty());
        let token = self.media.covers.token.take();
        self.media.covers.token_set = token.is_some_and(|t| !t.is_empty());
        self
    }

    /// The settings for someone who can't change them: also without what may be a
    /// credential in the blocklist's URL, or in a tracker's.
    #[must_use]
    pub fn redacted_for_viewers(self) -> Self {
        let mut s = self.redacted();
        s.blocklist.source = s.blocklist.public_source();
        s.new_torrent_trackers.clear();
        s.watch_folders.clear();
        s.media = media::MediaSettings::default();
        s
    }
}

/// The kind of proxy, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ProxyType {
    /// No proxy: every connection is direct. The other proxy settings are kept.
    #[default]
    None,
    /// SOCKS4, or SOCKS4a when the proxy resolves host names. IPv4 peers only; the
    /// username is sent as the SOCKS4 user id, and there is no password.
    Socks4,
    /// SOCKS5, with or without a username and password. The only kind that carries UDP
    /// trackers.
    Socks5,
    /// An HTTP proxy that allows `CONNECT`, with or without Basic authentication.
    Http,
}

/// A proxy for outgoing connections. The options follow Deluge's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent on/off settings")]
pub struct ProxySettings {
    #[serde(rename = "type")]
    pub kind: ProxyType,
    /// The proxy's host name or IP address.
    pub host: String,
    pub port: u16,
    /// How the proxy itself is reached. A settings update without it keeps the stored one; the
    /// API always gives it.
    #[serde(default)]
    #[ts(as = "network::ProxyWay")]
    pub way: Option<network::ProxyWay>,
    /// Empty for a proxy without authentication.
    pub username: String,
    /// Write-only: the API never sends it back (see `password_set`). A settings update
    /// without it keeps the stored password; an empty string removes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub password: Option<String>,
    /// Read-only: whether a password is stored. Ignored in updates.
    pub password_set: bool,
    /// Let the proxy resolve host names (trackers', and peers' given by name), so they
    /// never reach the local resolver.
    pub proxy_hostnames: bool,
    /// Peer connections and web seeds go through the proxy. They are TCP only then: uTP
    /// can't go through a proxy.
    pub proxy_peers: bool,
    /// Tracker announces and scrapes go through the proxy. Through an HTTP or SOCKS4
    /// proxy, UDP trackers can't be reached and are skipped.
    pub proxy_trackers: bool,
    /// Everything that can go through the proxy does, and everything that can't is off:
    /// no incoming connections, no DHT, no local peer discovery, no uTP, no UPnP or
    /// NAT-PMP port forwarding, whatever [`DiscoverySettings`] says. Turning it on takes
    /// effect at once; turning it off brings those back on the next start.
    pub force: bool,
}

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            kind: ProxyType::None,
            host: String::new(),
            port: 1080,
            way: Some(network::ProxyWay::default()),
            username: String::new(),
            password: None,
            password_set: false,
            proxy_hostnames: true,
            proxy_peers: true,
            proxy_trackers: true,
            force: false,
        }
    }
}

/// Finding peers beyond the trackers (none of it for private torrents), and forwarding the
/// peer and DHT ports on the router so peers outside can connect in. All on by default.
#[allow(clippy::struct_excessive_bools, reason = "four independent switches")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct DiscoverySettings {
    /// The Mainline DHT (BEP 5).
    pub dht: bool,
    /// Local service discovery (BEP 14): peers on the same network, by multicast.
    pub lsd: bool,
    /// Port forwarding by UPnP IGD.
    pub upnp: bool,
    /// Port forwarding by NAT-PMP (RFC 6886), tried before UPnP.
    pub natpmp: bool,
}

impl Default for DiscoverySettings {
    fn default() -> Self {
        Self {
            dht: true,
            lsd: true,
            upnp: true,
            natpmp: true,
        }
    }
}

/// The router's port forwards, as last tried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortForwardStatus {
    /// `"natPmp"` or `"upnp"` while forwards are in place; null otherwise.
    pub method: Option<String>,
    pub external_ip: Option<String>,
    /// Why there are none, after the last attempt.
    pub error: Option<Text>,
}

/// Whether peers on the internet can connect to us, judged from what has happened: an
/// incoming connection from a public address proves a port open; none for a long while
/// after the swarms learned our address suggests it is closed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct Reachability {
    pub ipv4: FamilyReachability,
    pub ipv6: FamilyReachability,
}

/// One address family's public address and ports.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct FamilyReachability {
    /// Our public address as the internet sees it; null until something has said.
    pub external_ip: Option<String>,
    /// What each source says it is: DHT nodes (by vote), peers (by majority), the last
    /// HTTP tracker to say, and the router (NAT-PMP or UPnP).
    pub from_dht: Option<String>,
    pub from_peers: Option<String>,
    pub from_tracker: Option<String>,
    pub from_router: Option<String>,
    /// The router's public address isn't the one the internet sees: another NAT (often
    /// the internet provider's) is in front of it, so a forward on the router can't open
    /// the port.
    pub double_nat: bool,
    /// Each port, or null when it doesn't listen on this family.
    pub tcp: Option<PortReachability>,
    pub utp: Option<PortReachability>,
    pub dht: Option<PortReachability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortReachability {
    pub port: u16,
    pub state: PortState,
    /// Connections that came in on their own since the daemon started.
    #[ts(type = "number")]
    pub incoming: u64,
    /// When the last of them came, in milliseconds since the Unix epoch.
    #[ts(type = "number | null")]
    pub last_incoming: Option<i64>,
    /// Since when we've been waiting for one (ms since the epoch); null while no swarm
    /// knows our address yet.
    #[ts(type = "number | null")]
    pub waiting_since: Option<i64>,
    /// The last port check since our public address last changed (TCP only).
    #[serde(default)]
    pub check: Option<PortCheckResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum PortState {
    /// A connection came in on its own, or a port check got through, since our public
    /// address last changed.
    Open,
    /// None yet, and it's too soon to say.
    Waiting,
    /// None for half an hour since the swarms learned our address.
    ProbablyClosed,
    /// A port check couldn't connect, and nothing has come in since.
    Closed,
}

/// A public service that connects back to the port it's given, at the address asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum PortCheckService {
    /// Transmission's port test, `portcheck.transmissionbt.com`.
    Transmission,
    /// `ifconfig.co`.
    Ifconfig,
}

/// What a port check service found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortCheckResult {
    pub service: PortCheckService,
    pub open: bool,
    /// When, in milliseconds since the Unix epoch.
    #[ts(type = "number")]
    pub at: i64,
}

/// `POST /api/v1/port-check`: ask a public service to connect back to the TCP peer port
/// from the daemon, once per address family it listens on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortCheckRequest {
    pub service: PortCheckService,
}

/// What the check found on each network interface the peer port listens on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortCheckResponse {
    pub interfaces: Vec<InterfacePortCheck>,
}

/// The answer per family; null where the peer port doesn't listen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InterfacePortCheck {
    /// Null: any interface.
    pub interface: Option<String>,
    pub ipv4: Option<PortCheckAnswer>,
    pub ipv6: Option<PortCheckAnswer>,
}

/// Whether the service got through, or why there's no answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PortCheckAnswer {
    pub open: Option<bool>,
    pub error: Option<Text>,
}

/// Message stream encryption (MSE) for peer connections. It hides BitTorrent traffic from
/// passive inspection (and ISP throttling); it doesn't authenticate the peer. Data
/// integrity never depends on it: every piece is checked against the torrent's hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum EncryptionPolicy {
    /// Plain BitTorrent only.
    Disabled,
    /// Encrypt when the peer can, fall back to plain BitTorrent otherwise. The default.
    #[default]
    Enabled,
    /// Like `Enabled`, but only obfuscate the handshake when the peer allows it, leaving
    /// the payload unencrypted.
    PreferPlaintext,
    /// Encrypted connections only; peers without encryption are refused.
    Required,
}

/// Reusing files that other torrents already have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent on/off settings")]
pub struct LibrarySettings {
    /// Look for a new torrent's files among existing torrents before downloading them.
    pub enabled: bool,
    /// Copy matches that can't be hard-linked (another volume). Off means download them.
    pub allow_copy: bool,
    /// Reuse a file that matches only in places (a repack that changed one part, say): it
    /// is cloned or copied, and only the pieces that differ are downloaded.
    pub partial_reuse: bool,
    /// Fingerprint files from v1 torrents in idle time (their v2 root and SHA-256), so a
    /// later v2 torrent of the same file matches without reading it. At most this many
    /// bytes per second; 0 turns it off.
    #[ts(type = "number")]
    pub fingerprint_rate: u64,
    /// Remove a torrent whose files another torrent has fully taken over (a season pack
    /// replacing single episodes) once its tracker says it is unregistered. Its files stay.
    pub retire_superseded: bool,
    /// What to do with a torrent its tracker dropped for a newer version. Newer versions
    /// are found by `tracker-adapter` plugins.
    pub updated_versions: library::UpdatedVersions,
    /// Merge identical files that torrents downloaded separately into hard links (see
    /// [`library::DedupeMode`]). Reads at no more than `fingerprint_rate`.
    pub dedupe: library::DedupeMode,
    /// How often library folders are walked again for new, changed and removed files, in
    /// hours. 0 means only when asked.
    pub folder_rescan_hours: u32,
    /// Share data between torrents while they run: a file completing in one is linked
    /// into others still waiting for it, and pieces one verifies fill the same pieces of
    /// others with the same file. At most this many bytes per second are read for it; 0
    /// turns it off.
    #[ts(type = "number")]
    pub share_rate: u64,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_copy: true,
            partial_reuse: true,
            fingerprint_rate: 16 * 1024 * 1024,
            retire_superseded: true,
            updated_versions: library::UpdatedVersions::default(),
            dedupe: library::DedupeMode::On,
            folder_rescan_hours: 6,
            share_rate: 64 * 1024 * 1024,
        }
    }
}

/// How torrent file names are turned into names on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NamingPolicy {
    /// The same safe names on every OS, so a download directory can be shared over SMB
    /// or moved to exFAT. The default.
    #[default]
    Portable,
    /// Only what the save directory's filesystem forbids is changed. Falls back to
    /// portable when the filesystem needs it (NTFS, exFAT, FAT, SMB shares).
    Native,
}

/// How many torrents run at once. The rest wait, in queue order. 0 means no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct QueueSettings {
    /// Torrents still downloading.
    pub max_active_downloads: u32,
    /// Finished torrents that are seeding.
    pub max_active_seeds: u32,
    /// Both together. Slow torrents count toward this one too.
    pub max_active: u32,
    /// Slow torrents don't count toward the download and seed limits, so a dead swarm
    /// doesn't hold a slot. They keep running, and the next torrent in the queue starts.
    pub ignore_slow: bool,
    /// A downloading torrent is slow below this rate, in bytes per second.
    #[ts(type = "number")]
    pub slow_download_rate: u64,
    /// A seeding torrent is slow below this upload rate, in bytes per second.
    #[ts(type = "number")]
    pub slow_upload_rate: u64,
    /// How long a torrent must stay below its rate to be slow. A torrent that has just
    /// started gets this long to find peers.
    pub slow_after_secs: u32,
}

impl Default for QueueSettings {
    /// No limits. The slow-torrent thresholds are libtorrent's (2 KiB/s, 60 s).
    fn default() -> Self {
        Self {
            max_active_downloads: 0,
            max_active_seeds: 0,
            max_active: 0,
            ignore_slow: false,
            slow_download_rate: 2048,
            slow_upload_rate: 2048,
            slow_after_secs: 60,
        }
    }
}

impl QueueSettings {
    /// Whether any limit is set, so torrents wait for the queue's decision.
    pub fn limited(&self) -> bool {
        self.max_active_downloads != 0 || self.max_active_seeds != 0 || self.max_active != 0
    }
}

/// Limits shared by every torrent whose label is in `labels`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GroupSettings {
    pub name: String,
    pub labels: Vec<String>,
    #[ts(type = "number")]
    pub download_rate: u64,
    #[ts(type = "number")]
    pub upload_rate: u64,
    pub max_connections: u32,
    /// Seed limits for the group's torrents, in place of the instance's. `null` follows the
    /// instance.
    #[serde(default)]
    pub seed_limits: Option<SeedLimits>,
    /// The file order for the group's torrents, in place of the instance's. `null` follows
    /// the instance.
    #[serde(default)]
    pub file_order: Option<files::FileOrder>,
    /// Moving the files of the group's torrents that complete from now on, in place of the
    /// space's or the instance's setting. `null` follows those.
    #[serde(default)]
    pub move_completed: Option<files::MoveCompleted>,
    /// Unpacking the group's finished torrents, in place of the instance's setting. `null`
    /// follows the instance.
    #[serde(default)]
    pub unpack: Option<unpack::Unpack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetLabelRequest {
    pub label: Option<String>,
}

/// `PUT /torrents/{id}/tags`: every tag the torrent has from now on. To change some and
/// keep the rest, use `PATCH /torrents` (see [`tags::TagEdit`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetTagsRequest {
    pub tags: Vec<String>,
}

/// `POST /torrents/export`: the torrents whose `.torrent` files to send, in one zip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ExportTorrentsRequest {
    pub ids: Vec<TorrentId>,
}

/// `PUT /torrents/{id}/trackers`: the entry's announce tiers, first tier first. Each URL
/// (`http`, `https` or `udp`) once; empty tiers are dropped, and an empty list announces
/// nowhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetTrackersRequest {
    pub tiers: Vec<Vec<String>>,
}

/// Where to move a torrent in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum QueueMove {
    Top,
    Up,
    Down,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QueueMoveRequest {
    pub to: QueueMove,
}

/// `PUT /torrents/{id}/force-start`: run the torrent whatever the queue says, starting it
/// if it is paused. It still takes one of the queue's slots, and still stops at its seed
/// limits. Kept across restarts, until this turns it off or the torrent is paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ForceStartRequest {
    pub on: bool,
}

/// Which side of the anchor a placed block lands on: before is nearer the front of the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum QueueSide {
    Before,
    After,
}

/// `POST /torrents/queue`: place torrents, as one block in their present queue order, right
/// before or after `anchor`. When `anchor` is one of `ids`, it stays where it is and the rest
/// gather around it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct QueuePlaceRequest {
    pub ids: Vec<TorrentId>,
    pub anchor: TorrentId,
    pub side: QueueSide,
}

/// Where a new torrent comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum AddSource {
    /// A `.torrent` file, base64-encoded.
    TorrentFile {
        data: String,
    },
    Magnet {
        uri: String,
    },
    /// The `http(s)` URL of a `.torrent` file, which the server downloads (from public
    /// addresses only). It may redirect to a magnet link.
    Url {
        url: String,
    },
    /// A result of a search (`POST /search`). The server knows where the torrent is, and
    /// fetches it.
    Search {
        /// The search's id.
        search: String,
        /// The result's id.
        result: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "independent add-time flags")]
pub struct AddTorrentRequest {
    pub source: AddSource,
    /// Defaults to the server's download directory.
    #[serde(default)]
    pub save_path: Option<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub tags: Vec<String>,
    /// One per file. Omit to download everything.
    #[serde(default)]
    pub file_priorities: Option<Vec<u8>>,
    /// Whether [`Settings::skip_files`] applies. `None`: yes, unless `file_priorities` says
    /// which files to download. `true`: also on top of those. `false`: not this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skip_files: Option<bool>,
    /// `None`: as [`Settings::top_folder`] says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub top_folder: Option<files::TopFolder>,
    #[serde(default)]
    pub unwanted_policy: UnwantedPolicy,
    /// Per-torrent rate and peer limits (`None`: no limit of its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limits: Option<TorrentLimits>,
    /// Per-torrent seed limits (`None`: follow group or instance default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seed_limits: Option<SeedLimits>,
    /// Per-torrent file download order (`None`: follow group or instance default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file_order: Option<files::FileOrder>,
    /// Download wanted files sequentially (front to back).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub sequential: bool,
    /// Fetch each wanted file's first and last piece first, for previewing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub first_last: bool,
    /// Super-seeding (BEP 16).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub super_seed: bool,
    /// Per-torrent move-when-complete override (`None`: follow the group, space, or instance
    /// default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub move_completed: Option<files::MoveCompleted>,
    /// Whether its archives are unpacked when it finishes (`None`: follow group or instance
    /// default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unpack: Option<unpack::Unpack>,
    /// Place at the top of the space's queue instead of the bottom.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub queue_top: bool,
    /// For an SSL torrent: the certificate its peers see. It can be given later, too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub certificate: Option<ssl::CertificateFiles>,
    /// The networks it is on. `None`: only I2P when its trackers are all on I2P, or when some
    /// are and I2P is on; otherwise the ordinary network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub network: Option<i2p::TorrentNetwork>,
}

impl AddTorrentRequest {
    /// A request with only `source` set and every option at its default.
    #[must_use]
    pub fn new(source: AddSource) -> Self {
        Self {
            source,
            save_path: None,
            paused: false,
            label: None,
            tags: Vec::new(),
            file_priorities: None,
            skip_files: None,
            top_folder: None,
            unwanted_policy: UnwantedPolicy::default(),
            limits: None,
            seed_limits: None,
            file_order: None,
            sequential: false,
            first_last: false,
            super_seed: false,
            move_completed: None,
            unpack: None,
            queue_top: false,
            certificate: None,
            network: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AddTorrentResponse {
    pub id: TorrentId,
}

/// `POST /api/v1/torrents/inspect`: inspect a `.torrent` file or magnet link before adding it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct InspectTorrentRequest {
    pub source: AddSource,
}

/// One non-pad file inside an inspected `.torrent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PreviewFile {
    /// Its index in `filePriorities` (matches [`TorrentFile::index`]).
    pub index: u32,
    /// Path inside the save directory, joined with `/`.
    pub path: String,
    #[ts(type = "number")]
    pub length: u64,
    /// The pattern of [`Settings::skip_files`] that skips it, unless the request says not to.
    #[serde(default)]
    pub skipped_by: Option<String>,
}

/// What the daemon learned from inspecting a `.torrent` file or magnet link before adding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TorrentPreview {
    /// The info-hash id (`v2` if present, else `v1`).
    pub id: TorrentId,
    pub name: String,
    /// Total size of non-pad files in bytes, when known.
    #[ts(type = "number | null")]
    pub total_size: Option<u64>,
    /// Length of the torrent's full file list (including pad files), i.e. the exact length
    /// required for `AddTorrentRequest::filePriorities`. `0` when metadata isn't known yet.
    pub file_count: u32,
    /// Non-pad files inside the torrent (empty for a magnet without stored metadata).
    pub files: Vec<PreviewFile>,
    /// Unique lowercase tracker hostnames in tier order.
    pub trackers: Vec<String>,
    pub private: bool,
    /// It is an SSL torrent: it needs a certificate from its publisher (see
    /// [`AddTorrentRequest::certificate`]).
    #[serde(default)]
    pub ssl: bool,
    pub comment: Option<String>,
    /// Whether this preview has full metainfo (a `.torrent` file, or a magnet whose metainfo
    /// is already stored on the server).
    pub has_metadata: bool,
    /// Visible spaces that already hold this torrent.
    #[ts(type = "Array<number>")]
    pub already_in_spaces: Vec<spaces::SpaceId>,
    /// Best matching writable space based on `SpaceMatchRules`, if any.
    pub suggested_space: Option<spaces::SpaceSuggestion>,
    /// The networks it is on when it is added without saying (see
    /// [`AddTorrentRequest::network`]). Daemons from before this don't send it.
    #[serde(default)]
    pub network: i2p::TorrentNetwork,
    /// For a URL: the `.torrent` file or magnet link it led to. Adding that instead saves a
    /// second download, which a link that works once would refuse.
    #[serde(default)]
    pub source: Option<AddSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetFilePrioritiesRequest {
    /// Files to change; the rest keep their priority.
    pub priorities: Vec<FilePriority>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FilePriority {
    /// [`TorrentFile::index`].
    pub index: u32,
    /// 0 skips the file; up to 7.
    pub priority: u8,
}

/// The body of every error response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ApiError {
    /// Stable, machine-readable: `not_found`, `invalid_torrent`, `duplicate`, …
    pub code: String,
    pub message: Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ServerInfo {
    pub version: String,
    pub api_version: u32,
    /// Feature flags clients can check before using optional features.
    pub capabilities: Vec<String>,
}

/// A directory the daemon manages downloads in. Clients map it to a local path (a network
/// share, say) to open its files, and check the mapping through its marker file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StorageRoot {
    /// Random, and stable for this path; also written into the root's marker file.
    pub id: String,
    /// The path on the daemon's machine.
    pub path: String,
    /// Where other machines reach this root: UNC paths, `smb://` and `nfs://` URLs (desktop
    /// clients suggest path mappings from them), and `http(s)://` URLs of a web server
    /// listing its files (the web UI links files there). Set by a server admin (see
    /// [`share`]).
    #[serde(default)]
    pub locators: Vec<String>,
}

/// `PUT /api/v1/roots/{id}/locators`: replace a storage root's share locators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetLocatorsRequest {
    pub locators: Vec<String>,
}

/// `POST /api/v1/roots/{id}/locators/check`: check a web locator from the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CheckLocatorRequest {
    /// An `http(s)://` locator, saved or not.
    pub locator: String,
}

/// What the daemon found when it fetched a web locator's marker file. Advisory: the
/// daemon may not reach a URL browsers can (its own public address, say), so a failed
/// check doesn't hide the web UI's links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LocatorCheck {
    /// The URL served this root's marker.
    pub verified: bool,
    /// What happened, to show the admin.
    pub message: Text,
}

/// The contents of `.apitorrent-root`, the marker file at the top of every storage root.
/// A client trusts a path mapping only once it reads the right id through the local path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RootMarker {
    /// Always [`RootMarker::KIND`], so a stray file of the same name isn't taken for one.
    pub kind: String,
    pub id: String,
}

impl RootMarker {
    /// The marker's file name.
    pub const FILE_NAME: &'static str = ".apitorrent-root";
    pub const KIND: &'static str = "apitorrent-storage-root";

    pub fn new(id: impl Into<String>) -> Self {
        Self {
            kind: Self::KIND.to_owned(),
            id: id.into(),
        }
    }

    /// Parse a marker file; `None` if it isn't one.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|m| m.kind == Self::KIND && !m.id.is_empty())
    }
}

/// A client whose torrents apitorrent can import.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ClientKind {
    Deluge,
    Qbittorrent,
    Transmission,
    Rtorrent,
    Utorrent,
    Bittorrent,
    Biglybt,
    Vuze,
}

/// As the `client` in a path.
impl utoipa::IntoParams for ClientKind {
    fn into_params(
        _: impl Fn() -> Option<utoipa::openapi::path::ParameterIn>,
    ) -> Vec<utoipa::openapi::path::Parameter> {
        use utoipa::openapi::path::{ParameterBuilder, ParameterIn};
        let client = ParameterBuilder::new()
            .name("client")
            .parameter_in(ParameterIn::Path)
            .required(utoipa::openapi::Required::True)
            .schema(Some(utoipa::openapi::Ref::from_schema_name("ClientKind")));
        vec![client.build()]
    }
}

impl ClientKind {
    /// Every one, in the order to offer them.
    pub const ALL: &[Self] = &[
        Self::Deluge,
        Self::Qbittorrent,
        Self::Transmission,
        Self::Rtorrent,
        Self::Utorrent,
        Self::Bittorrent,
        Self::Biglybt,
        Self::Vuze,
    ];

    /// Its name, as it writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Deluge => "Deluge",
            Self::Qbittorrent => "qBittorrent",
            Self::Transmission => "Transmission",
            Self::Rtorrent => "rTorrent",
            Self::Utorrent => "µTorrent",
            Self::Bittorrent => "BitTorrent",
            Self::Biglybt => "BiglyBT",
            Self::Vuze => "Vuze",
        }
    }

    /// Its name in URLs, on the command line and in the database.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Deluge => "deluge",
            Self::Qbittorrent => "qbittorrent",
            Self::Transmission => "transmission",
            Self::Rtorrent => "rtorrent",
            Self::Utorrent => "utorrent",
            Self::Bittorrent => "bittorrent",
            Self::Biglybt => "biglybt",
            Self::Vuze => "vuze",
        }
    }

    #[must_use]
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.slug() == slug)
    }
}

impl std::fmt::Display for ClientKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl apitorrent_text::ToValue for ClientKind {
    fn to_value(&self) -> apitorrent_text::Value {
        self.name().to_value()
    }
}

/// Where an imported torrent came from.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, ToSchema,
)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportOrigin {
    pub client: ClientKind,
    /// That client's config directory.
    pub config_dir: String,
    /// The machine it is on (`user@host`), where that isn't the one running apitorrent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<String>,
}

impl ImportOrigin {
    /// A client on the machine running apitorrent.
    #[must_use]
    pub fn here(client: ClientKind, config_dir: String) -> Self {
        Self {
            client,
            config_dir,
            machine: None,
        }
    }
}

/// The login of another client's web interface, to stop torrents there. It is used for the
/// request it comes with and then forgotten: never stored, logged or sent back.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ClientLogin {
    /// Where it is, such as `http://localhost:8080`; null for where the client's own
    /// settings say.
    pub url: Option<String>,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for ClientLogin {
    /// Says whether there is one, never what it is.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientLogin").finish_non_exhaustive()
    }
}

/// `POST /api/v1/import/{client}`: import another client's torrents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportRequest {
    /// The client's config directory on the machine running apitorrent, such as
    /// `~/.config/deluge`.
    pub config_dir: String,
    /// Rewrite save paths that start with `from` to start with `to` instead, for when
    /// the client ran elsewhere or saw the downloads under another path.
    #[serde(default)]
    pub path_map: Vec<PathMapping>,
    /// Add everything paused, whatever its state in the client.
    #[serde(default)]
    pub paused: bool,
    /// Which torrents to import; the default takes them all.
    #[serde(default)]
    pub filter: ImportFilter,
    /// What of each torrent, and of the client's settings, comes over; the default takes
    /// everything per torrent and none of the client's settings.
    #[serde(default)]
    pub options: ImportOptions,
    /// The login of the client's web interface, for one that asks for it before it stops
    /// the torrents that start here.
    #[serde(default)]
    pub login: Option<ClientLogin>,
    /// Once they are in, move them over, as `POST /api/v1/import/take-over` does: stop them
    /// there, start here the ones that ran there, and leave the stopped ones stopped. Until
    /// then they are paused here, whatever `paused` says.
    #[serde(default)]
    pub take_over: bool,
}

/// What an import carries over besides each torrent's files and progress (which always
/// come). The default carries everything per torrent and none of the client's own settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "one switch per option")]
pub struct ImportOptions {
    /// Keep the labels (then `labelRenames` changes some).
    pub labels: bool,
    /// Labels to change on the way in: `from` (a label there, compared without regard to
    /// case) becomes `to`, or no label when `to` is null or empty.
    pub label_renames: Vec<LabelRename>,
    /// Keep the tags, and the labels after the first from a client with several.
    pub tags: bool,
    /// Keep the client's queue order; otherwise they queue in the order they were added.
    pub queue_order: bool,
    /// Keep when each torrent was added and completed there; otherwise it is added now,
    /// with no completed date.
    pub added_dates: bool,
    /// Keep all-time downloaded and uploaded totals and seeding time (ratios and seed
    /// limits count from them); otherwise they start at zero.
    pub totals: bool,
    /// Files skipped there stay skipped; otherwise every file is downloaded.
    pub skipped_files: bool,
    /// Use the client's tracker lists (edited there, say for a new passkey); otherwise each
    /// `.torrent` file's own.
    pub trackers: bool,
    /// Keep each torrent's own speed and connection limits.
    pub torrent_limits: bool,
    /// Keep each torrent's own seed limits.
    pub seed_limits: bool,
    /// Keep "move when complete": the torrent's files move to that folder once it
    /// completes.
    pub move_completed: bool,
    /// Keep sequential download: files in the torrent's order, each front to back.
    pub sequential: bool,
    /// Keep "first and last pieces first".
    pub first_last: bool,
    /// Keep super-seeding.
    pub super_seed: bool,
    /// Which of the client's own settings to take (into the space's settings, or the
    /// instance's for the default space).
    pub settings: ImportSettingsPick,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            labels: true,
            label_renames: Vec::new(),
            tags: true,
            queue_order: true,
            added_dates: true,
            totals: true,
            skipped_files: true,
            trackers: true,
            torrent_limits: true,
            seed_limits: true,
            move_completed: true,
            sequential: true,
            first_last: true,
            super_seed: true,
            settings: ImportSettingsPick::default(),
        }
    }
}

impl ImportOptions {
    /// The tags a torrent with `tags` in the client gets here.
    #[must_use]
    pub fn tags_for(&self, tags: &[String]) -> Vec<String> {
        if self.tags {
            tags::imported(tags)
        } else {
            Vec::new()
        }
    }

    /// The label a torrent labelled `label` in the client gets here.
    #[must_use]
    pub fn label_for(&self, label: Option<&str>) -> Option<String> {
        let label = label.filter(|l| !l.is_empty())?;
        if !self.labels {
            return None;
        }
        match self
            .label_renames
            .iter()
            .find(|r| r.from.eq_ignore_ascii_case(label))
        {
            Some(r) => {
                r.to.as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
            }
            None => Some(label.to_owned()),
        }
    }
}

/// A label renamed (or dropped, with no `to`) on import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LabelRename {
    pub from: String,
    pub to: Option<String>,
}

/// Which of the client's settings an import takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "one switch per setting")]
pub struct ImportSettingsPick {
    pub download_rate: bool,
    pub upload_rate: bool,
    pub max_connections: bool,
    /// Active downloads, seeds and torrents in all.
    pub queue_slots: bool,
    /// Don't count slow torrents against the slots (the default space only; spaces have
    /// no such setting).
    pub ignore_slow: bool,
    /// When to stop seeding: the instance's seed limits for the default space; each
    /// torrent's own for another space.
    pub seed_limits: bool,
    /// Encryption for peer connections (the default space only: it is the instance's).
    pub encryption: bool,
    /// DHT, local peer discovery, UPnP and NAT-PMP (the default space only).
    pub discovery: bool,
    /// The proxy (the default space only: it is the instance's).
    pub proxy: bool,
    /// Where torrents without a setting of their own move once complete. It becomes the
    /// space's, the default space's too.
    pub move_completed: bool,
}

impl ImportSettingsPick {
    /// Every setting.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            download_rate: true,
            upload_rate: true,
            max_connections: true,
            queue_slots: true,
            ignore_slow: true,
            seed_limits: true,
            encryption: true,
            discovery: true,
            proxy: true,
            move_completed: true,
        }
    }

    #[must_use]
    pub fn any(&self) -> bool {
        *self != Self::default()
    }
}

/// The client's own settings that an import can take, as it has them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportSettingsView {
    /// Bytes per second; null for no limit.
    #[ts(type = "number | null")]
    pub download_rate: Option<u64>,
    #[ts(type = "number | null")]
    pub upload_rate: Option<u64>,
    pub max_connections: Option<u32>,
    pub max_active_downloading: Option<u32>,
    pub max_active_seeding: Option<u32>,
    pub max_active: Option<u32>,
    pub dont_count_slow: bool,
    /// When it stops seeding; null when it doesn't.
    pub seed_limits: Option<SeedLimits>,
    /// Its encryption settings, as the nearest of apitorrent's.
    pub encryption: EncryptionPolicy,
    /// How its encryption maps, when it isn't one to one (incoming and outgoing set
    /// differently, say).
    pub encryption_note: Option<Text>,
    /// DHT, local peer discovery, UPnP and NAT-PMP, as it has them.
    pub discovery: DiscoverySettings,
    /// The settings changed from the client's defaults.
    pub changed: ImportSettingsPick,
    /// Its proxy, as it would be here (without its password: `passwordSet` says
    /// whether it has one). `null` when it uses no proxy, or one that can't come over
    /// (that is listed with what can't).
    pub proxy: Option<ProxySettings>,
    /// The folder it moves completed torrents to (after `pathMap`), for those without a
    /// setting of their own; null when it leaves them in place.
    pub move_completed: Option<String>,
}

/// Which of the client's torrents to import. Each list that isn't empty must
/// match (a torrent matches a list when it matches any entry); empty lists and `None`
/// don't filter.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ImportFilter {
    /// Labels to take; `""` is "no label". Compared without regard to case.
    pub labels: Vec<String>,
    /// Labels to leave out.
    pub exclude_labels: Vec<String>,
    /// Tracker hosts: `tracker.example.org`, or `example.org` for it and its subdomains.
    pub trackers: Vec<String>,
    /// Save paths (after `pathMap`): a torrent saved in one of these or below it.
    pub save_paths: Vec<String>,
    /// Only complete torrents (`true`) or only incomplete ones (`false`).
    pub complete: Option<bool>,
    /// Only torrents paused there (`true`) or only running ones (`false`).
    pub paused: Option<bool>,
    /// Words that must all appear in the name, ignoring case.
    pub name: Option<String>,
    /// Exactly these torrents, by info-hash (hex, as the client and apitorrent show them).
    pub ids: Vec<String>,
}

impl ImportFilter {
    /// Whether it takes everything.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// `POST /api/v1/import/{client}/preview`: what the client holds, for choosing what to
/// import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportPreviewRequest {
    pub config_dir: String,
    #[serde(default)]
    pub path_map: Vec<PathMapping>,
    /// Preview for a space that doesn't exist yet: nothing is "already here" and every
    /// path fits.
    #[serde(default)]
    pub new_space: bool,
    /// The client is on another machine: the id of a [`moves::MachineConnection`].
    #[serde(default)]
    pub connection: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportPreview {
    pub torrents: Vec<ImportPreviewTorrent>,
    /// Every label in use, then every tracker host, sorted: the filter's choices.
    pub labels: Vec<String>,
    pub trackers: Vec<String>,
    /// The client's default download folder (after `pathMap`).
    pub download_location: Option<String>,
    /// A space slug made from the config directory's name, for a new space.
    pub suggested_slug: String,
    pub warnings: Vec<Text>,
    /// The client's own settings, which the import can take.
    pub settings: ImportSettingsView,
    /// Label and client-wide options that don't carry over, in plain words.
    pub label_options: Vec<Text>,
    /// Whether its torrents can be stopped there now, for them to start here.
    pub reach: ClientReach,
}

/// One torrent in the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
#[allow(clippy::struct_excessive_bools, reason = "facts about one torrent")]
pub struct ImportPreviewTorrent {
    /// The info-hash id, as apitorrent will know it.
    pub id: String,
    pub name: String,
    pub label: Option<String>,
    /// Its tags there, and its labels after the first.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Hosts of its trackers.
    pub trackers: Vec<String>,
    /// Where its files are (after `pathMap`).
    pub save_path: String,
    #[ts(type = "number")]
    pub size: u64,
    /// Done, 0 to 1, from the client's resume data (`None`: it has none).
    pub progress: Option<f64>,
    /// Not running there: paused, or a leftover.
    pub paused: bool,
    /// A `.torrent` file left in the client's folder that it doesn't list, so it never runs
    /// there. Imported paused; `added_at` is when the file was written.
    #[serde(default)]
    pub leftover: bool,
    /// The space already has it; importing leaves it alone.
    pub present: bool,
    /// Why it can't be imported (outside the space's storage roots, unreadable).
    pub problem: Option<Text>,
    /// What is wrong with the files the client says it has, when apitorrent can't find or
    /// read them: started here, it would download them again.
    #[serde(default)]
    pub files_problem: Option<Text>,
    /// A private torrent (its trackers may allow only known clients).
    pub private: bool,
    /// Its own speed and connection limits (zero / null: none).
    pub limits: TorrentLimits,
    /// When it stops seeding there, by its own limits or the client's; null when it doesn't.
    pub seed_limits: Option<SeedLimits>,
    /// Files not downloaded there.
    pub skipped_files: u32,
    /// Files renamed there.
    pub renamed_files: u32,
    /// All-time totals, in bytes.
    #[ts(type = "number")]
    pub downloaded: u64,
    #[ts(type = "number")]
    pub uploaded: u64,
    #[ts(type = "number")]
    pub seeding_secs: u64,
    /// Its queue position there (0 first); null outside the queue.
    pub queue: Option<u32>,
    /// When it was added there, in milliseconds since the epoch.
    #[ts(type = "number | null")]
    pub added_at: Option<i64>,
    /// Its tracker list there differs from the `.torrent` file's.
    pub edited_trackers: bool,
    /// Where the client moves it when it completes (after `pathMap`); null when it doesn't.
    #[serde(default)]
    pub move_completed: Option<String>,
    /// Downloaded in order there.
    #[serde(default)]
    pub sequential: bool,
    /// First and last pieces first there.
    #[serde(default)]
    pub first_last: bool,
    /// Super-seeding there.
    #[serde(default)]
    pub super_seed: bool,
    /// Options set there that don't carry over, in plain words.
    pub not_carried: Vec<Text>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PathMapping {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportReport {
    /// Names of the torrents added.
    pub imported: Vec<String>,
    /// How many torrents the filter left out.
    #[serde(default)]
    pub not_selected: u32,
    pub skipped: Vec<ImportSkip>,
    /// Problems that didn't stop the import.
    pub warnings: Vec<Text>,
    /// How moving them over went, when the request asked for that (`takeOver`).
    #[serde(default)]
    pub take_over: Option<TakeOverReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportSkip {
    pub name: String,
    pub reason: Text,
}

/// Why an address is banned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BanReason {
    /// Sent data that failed verification, with proof.
    BadData,
    /// Took part in too many failed pieces, without proof.
    Untrusted,
    /// Banned by hand.
    Manual,
}

/// A banned peer address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Ban {
    pub ip: String,
    pub reason: BanReason,
    /// How many times it has been banned this session; each repeat doubles the length.
    pub count: u32,
    /// When the ban ends, in milliseconds since the Unix epoch.
    #[ts(type = "number")]
    pub until: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BanRequest {
    pub ip: String,
}

/// Messages from the server on the `/api/v1/sync` WebSocket.
///
/// A client first gets a `snapshot` at some revision, then `patch`es that each advance the
/// revision by one. Revisions are the socket's own: changes in spaces it doesn't watch don't
/// count. If a client falls behind, the server sends a fresh snapshot instead.
///
/// A client that asks with `?chunks=1` may get a large snapshot in parts: the `snapshot`
/// carries the first torrents and `total`, then `snapshotPart`s follow until `total`
/// torrents have arrived. Patches come only after the last part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
#[ts(export)]
pub enum SyncMessage {
    #[serde(rename_all = "camelCase")]
    Snapshot {
        #[ts(type = "number")]
        revision: u64,
        torrents: Vec<TorrentSummary>,
        /// How many torrents the whole snapshot holds, when it comes in parts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        total: Option<u32>,
    },
    /// More of the snapshot before it (only to a client that asked for parts).
    #[serde(rename_all = "camelCase")]
    SnapshotPart { torrents: Vec<TorrentSummary> },
    #[serde(rename_all = "camelCase")]
    Patch {
        #[ts(type = "number")]
        revision: u64,
        upserted: Vec<TorrentSummary>,
        removed: Vec<TorrentId>,
        /// The space of each removed torrent, in the same order. Sent only to a socket that
        /// watches every space (`?space=all`), where ids alone are ambiguous.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(type = "Array<number>", optional)]
        removed_spaces: Vec<spaces::SpaceId>,
    },
    /// All downloads that aren't torrents, at first and after every change. Sent only to a
    /// socket that asked for them (`?downloads=1`), and apart from the revisions.
    #[serde(rename_all = "camelCase")]
    Downloads {
        downloads: Vec<downloads::DownloadSummary>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_shape() {
        let req: AddTorrentRequest = serde_json::from_str(
            r#"{"source":{"kind":"magnet","uri":"magnet:?xt=urn:btih:00"},"paused":true}"#,
        )
        .unwrap();
        assert_eq!(
            req.source,
            AddSource::Magnet {
                uri: "magnet:?xt=urn:btih:00".into()
            }
        );
        assert!(req.paused);
        assert_eq!(req.save_path, None);

        let msg = SyncMessage::Patch {
            revision: 3,
            upserted: vec![],
            removed: vec!["ab".into()],
            removed_spaces: vec![],
        };
        assert_eq!(
            serde_json::to_string(&msg).unwrap(),
            r#"{"type":"patch","revision":3,"upserted":[],"removed":["ab"]}"#
        );
    }
}

/// `GET /api/v1/tracker-passkeys`: one tracker passkey found in the space's announce URLs. The
/// passkey itself is never sent; `id` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrackerPasskey {
    /// Names this passkey in a replace request (a hash of it, not the passkey).
    pub id: String,
    /// Its first and last four characters, to tell it from another.
    pub masked: String,
    /// The tracker hosts it is used with, sorted.
    pub hosts: Vec<String>,
    /// How many of the space's torrents use it.
    pub torrents: u32,
}

/// `POST /api/v1/tracker-passkeys/replace`: put `new_passkey` in place of the passkey `id` in
/// every announce URL of the space's torrents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReplacePasskeyRequest {
    pub id: String,
    pub new_passkey: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReplacePasskeyReport {
    /// Torrents whose trackers now carry the new passkey.
    pub changed: u32,
    /// Torrents left as they were, and why (still fetching metadata, say).
    pub skipped: Vec<ImportSkip>,
}

/// `GET /api/v1/import/waiting`: imported torrents the client they came from may still run,
/// from one of its config directories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportSource {
    pub client: ClientKind,
    pub config_dir: String,
    pub torrents: u32,
    /// Whether they can be stopped there now.
    pub reach: ClientReach,
}

/// Whether another client can be asked to stop torrents, for them to run here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", tag = "state")]
#[ts(export)]
pub enum ClientReach {
    /// It isn't running: there is nothing to stop.
    NotRunning,
    Ready,
    /// It asks for the login of its web interface (see [`ClientLogin`]).
    NeedsLogin,
    /// It runs and can't be asked, and why.
    Unreachable {
        message: Text,
    },
}

/// `GET /api/v1/import/found`: a client's installation on the server, found by its running
/// process, its systemd unit, or where the client usually keeps its config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ClientInstall {
    pub client: ClientKind,
    pub config_dir: String,
    /// Its systemd unit, else its user, else its folder.
    pub name: String,
    /// A slug for a space of its own.
    pub suggested_slug: String,
    /// The client is running with it.
    pub running: bool,
    pub units: Vec<String>,
    /// The port its remote control listens on.
    pub control_port: Option<u16>,
    /// `None` when it couldn't be read.
    pub torrents: Option<u32>,
    /// Why it can't be imported from, if it can't.
    pub problem: Option<Text>,
    /// Its torrents already imported into this space.
    pub imported_here: u32,
    /// And into other spaces.
    pub imported_elsewhere: u32,
}

/// `POST /api/v1/import/take-over`: pause these imported torrents in the clients they came
/// from, and run here those that ran there. No ids: every one still waiting in the space.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TakeOverRequest {
    #[serde(default)]
    pub ids: Vec<String>,
    /// The logins of the clients that ask for one.
    #[serde(default)]
    pub logins: Vec<TakeOverLogin>,
}

/// The login of one of the installations torrents were imported from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TakeOverLogin {
    pub client: ClientKind,
    /// Its config directory, as [`ImportSource`] has it.
    pub config_dir: String,
    pub login: ClientLogin,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TakeOverReport {
    /// Torrents now running here, stopped in the client they came from.
    pub taken_over: u32,
    /// Torrents that were stopped in the client they came from. They are apitorrent's now,
    /// and stopped here too.
    #[serde(default)]
    pub left_stopped: u32,
    /// Torrents left as they were, and why (the client couldn't be reached, say).
    pub skipped: Vec<ImportSkip>,
}

/// Work the server does in the background, so no request waits on it: an import, a
/// take-over, the hashing for a new torrent. Started by a `POST …/jobs` that answers at
/// once; `GET /api/v1/jobs/{id}` reports its progress, then its outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Job {
    #[ts(type = "number")]
    pub id: u64,
    pub kind: JobKind,
    /// The client it imports from; null for other work.
    pub client: Option<ClientKind>,
    /// The space it works in.
    #[ts(type = "number")]
    pub space: spaces::SpaceId,
    /// Unix milliseconds.
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(type = "number | null")]
    pub finished_at: Option<i64>,
    pub progress: JobProgress,
    /// `None` while it runs.
    pub outcome: Option<JobOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum JobKind {
    Import,
    TakeOver,
    /// Making a torrent. Only server admins see these.
    Create,
    /// Making a pack of torrents the space has. Its users see these.
    Pack,
    /// Moving torrents here from another machine (see [`moves::Move`]).
    Move,
    /// Unpacking a torrent's archives. The space's users see these.
    Unpack,
}

/// How far a job has got.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobProgress {
    /// What it is doing now, in a few words ("Reading Deluge's state").
    pub phase: Text,
    /// Steps done of `total`, across the whole job.
    #[ts(type = "number")]
    pub done: u64,
    /// 0 while the size of the work isn't known yet.
    #[ts(type = "number")]
    pub total: u64,
    /// `done` and `total` are bytes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(type = "boolean", optional)]
    pub bytes: bool,
    /// The item being worked on (a torrent's name), if any.
    pub current: Option<String>,
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", tag = "kind")]
#[ts(export)]
pub enum JobOutcome {
    Import {
        report: ImportReport,
    },
    TakeOver {
        report: TakeOverReport,
    },
    /// A torrent was made (`create` and `pack` jobs).
    Create {
        torrent: create::CreatedTorrent,
    },
    /// The torrents were moved, or can't be: see the [`moves::Move`].
    Move,
    /// Every archive was unpacked, or can't be.
    Unpack {
        report: unpack::UnpackReport,
    },
    /// Stopped because someone asked for that.
    Cancelled,
    /// It stopped with an error; whatever it finished before that stays done.
    Failed {
        message: Text,
    },
}
