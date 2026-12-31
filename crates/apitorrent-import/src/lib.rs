//! Reading other BitTorrent clients' installations, to bring their torrents into
//! apitorrent.
//!
//! [`ClientState`] is what every reader fills in, whichever client it reads, and what the
//! import in `apitorrent-core` plans from. Nothing here writes to another client's files.

pub mod biglybt;
pub mod files;
mod http;
pub mod ini;
pub mod libtorrent;
pub mod line;
pub mod machine;
mod paths;
pub mod pin;
pub mod qbittorrent;
pub mod remote;
pub mod rtorrent;
pub mod system;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod transmission;
mod unfinished;
pub mod utorrent;

use apitorrent_text::Text;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::SystemTime;

use apitorrent_types::ssl::CertificateFiles;
use apitorrent_types::{ClientKind, SeedLimits};

/// Which of a client's torrents to read.
#[derive(Debug, Clone, Copy)]
pub enum Which<'a> {
    All,
    /// Those with these ids, as [`ClientTorrent::id`] has them.
    These(&'a HashSet<String>),
    /// All but those.
    Except(&'a HashSet<String>),
}

impl Which<'_> {
    #[must_use]
    pub fn has(self, id: &str) -> bool {
        match self {
            Self::All => true,
            Self::These(ids) => ids.contains(id),
            Self::Except(ids) => !ids.contains(id),
        }
    }
}

/// One torrent from another client, with everything apitorrent can use.
#[allow(
    clippy::struct_excessive_bools,
    reason = "a client's own per-torrent switches"
)]
#[derive(Debug, Clone, PartialEq)]
pub struct ClientTorrent {
    /// The client's own id for it, as its remote control takes it: for most, the v1
    /// info-hash in hex.
    pub id: String,
    /// The `.torrent` file's bytes.
    pub torrent: Vec<u8>,
    pub save_path: Option<String>,
    pub paused: bool,
    /// Its one label, category, or primary label there.
    pub label: Option<String>,
    /// Its tags there, or its labels after the first.
    pub tags: Vec<String>,
    /// Its queue position (0 first); `None` for torrents outside the queue.
    pub queue: Option<u32>,
    /// libtorrent priorities, 0 to 7 (0 skips), one per file.
    pub file_priorities: Option<Vec<u8>>,
    /// One byte per piece: non-zero when the client had it.
    pub pieces: Option<Vec<u8>>,
    /// When the file that says so was written; `None` when that isn't known. The client may
    /// have downloaded more since.
    pub saved_at: Option<SystemTime>,
    /// Files renamed there: file index to its path relative to the save path, with `/`
    /// separators.
    pub renamed: HashMap<usize, String>,
    /// What the client adds to the names of unfinished files, when it does. Those files
    /// are in `renamed`, with it.
    pub unfinished_ending: Option<String>,
    /// Seconds since the Unix epoch: when it was added there or, without resume data, when
    /// the `.torrent` file was last modified.
    pub added_at: Option<i64>,
    /// When it finished downloading there, in seconds since the Unix epoch.
    pub completed_at: Option<i64>,
    /// A `.torrent` file left in the client's folder that the client doesn't list, so it
    /// never runs there.
    pub leftover: bool,
    pub total_downloaded: u64,
    pub total_uploaded: u64,
    /// Bytes per second; `None` for no limit.
    pub max_download_rate: Option<u64>,
    pub max_upload_rate: Option<u64>,
    pub max_connections: Option<u32>,
    /// Trackers as the client has them (which may differ from the `.torrent`), as tiers.
    pub trackers: Option<Vec<Vec<String>>>,
    /// The magnet link, for torrents that were still fetching metadata.
    pub magnet: Option<String>,
    /// When it stops seeding, by its own limits or else the client's global ones. `None`
    /// when it doesn't.
    pub seed_limits: Option<SeedLimits>,
    /// How long it has seeded.
    pub seeding_secs: u64,
    /// Where the client moves the files once the torrent completes.
    pub move_completed: Option<String>,
    /// Pieces in order, for watching while it downloads.
    pub sequential: bool,
    /// Peers uploaded to at once; `None` for the client's global setting.
    pub max_upload_slots: Option<u32>,
    /// Each file's first and last pieces first.
    pub first_last: bool,
    pub super_seed: bool,
    /// What the user shows the peers of an SSL torrent.
    pub certificate: Option<CertificateFiles>,
    /// Options set on this torrent that apitorrent has no equivalent for, in plain words.
    pub not_carried: Vec<Text>,
}

impl ClientTorrent {
    /// A torrent about which only the `.torrent` file is known yet.
    #[must_use]
    pub fn new(id: String, torrent: Vec<u8>) -> Self {
        Self {
            id,
            torrent,
            save_path: None,
            paused: false,
            label: None,
            tags: Vec::new(),
            queue: None,
            file_priorities: None,
            pieces: None,
            saved_at: None,
            renamed: HashMap::new(),
            unfinished_ending: None,
            added_at: None,
            completed_at: None,
            leftover: false,
            total_downloaded: 0,
            total_uploaded: 0,
            max_download_rate: None,
            max_upload_rate: None,
            max_connections: None,
            trackers: None,
            magnet: None,
            seed_limits: None,
            seeding_secs: 0,
            move_completed: None,
            sequential: false,
            max_upload_slots: None,
            first_last: false,
            super_seed: false,
            certificate: None,
            not_carried: Vec::new(),
        }
    }

    /// Whether the client has all of it.
    #[must_use]
    pub fn complete(&self) -> bool {
        self.pieces
            .as_ref()
            .is_some_and(|p| !p.is_empty() && p.iter().all(|&b| b != 0))
    }
}

/// The client's own settings that matter to apitorrent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClientSettings {
    pub download_location: Option<String>,
    /// Bytes per second; `None` for no limit.
    pub max_download_rate: Option<u64>,
    pub max_upload_rate: Option<u64>,
    pub max_connections: Option<u32>,
    pub max_active_downloading: Option<u32>,
    pub max_active_seeding: Option<u32>,
    pub max_active_limit: Option<u32>,
    /// Slow torrents don't count against the active limits.
    pub dont_count_slow: bool,
    /// When it stops seeding; `None` when it doesn't.
    pub seed_limits: Option<SeedLimits>,
    pub encryption: ClientEncryption,
    /// DHT, local peer discovery, UPnP and NAT-PMP, in that order.
    pub discovery: [bool; 4],
    /// Its proxy, when it uses one apitorrent can.
    pub proxy: Option<ClientProxy>,
    /// Where it moves its torrents once they complete, for those without a place of their own.
    pub move_completed: Option<String>,
}

/// A client's proxy, in libtorrent's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the client's own on/off settings"
)]
pub struct ClientProxy {
    pub kind: ClientProxyKind,
    pub hostname: String,
    pub port: u16,
    /// Empty unless the proxy type authenticates (SOCKS5 or HTTP with a password, or the
    /// SOCKS4 user id).
    pub username: String,
    pub password: String,
    pub proxy_hostnames: bool,
    pub proxy_peer_connections: bool,
    pub proxy_tracker_connections: bool,
    pub force_proxy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientProxyKind {
    Socks4,
    Socks5,
    Http,
}

/// A client's encryption settings, numbered as Deluge numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientEncryption {
    /// Incoming connections: 0 forced, 1 enabled, 2 disabled.
    pub in_policy: u8,
    /// Outgoing connections, numbered the same.
    pub out_policy: u8,
    /// 0 the handshake only, 1 the whole stream, 2 either.
    pub level: u8,
}

impl Default for ClientEncryption {
    /// Enabled both ways, either level.
    fn default() -> Self {
        Self {
            in_policy: 1,
            out_policy: 1,
            level: 2,
        }
    }
}

/// What was found, and what couldn't be read.
#[derive(Debug, PartialEq)]
pub struct ClientState {
    pub client: ClientKind,
    pub torrents: Vec<ClientTorrent>,
    pub settings: ClientSettings,
    /// Options of a label, and settings of the client, that apitorrent has no equivalent
    /// for, in plain words. The labels themselves carry over.
    pub label_options: Vec<Text>,
    /// Problems that didn't stop the import, in plain words.
    pub warnings: Vec<Text>,
}

impl ClientState {
    /// Nothing found yet.
    #[must_use]
    pub fn new(client: ClientKind) -> Self {
        Self {
            client,
            torrents: Vec::new(),
            settings: ClientSettings::default(),
            label_options: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// A client's installation found on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub client: ClientKind,
    /// The config directory, canonical when it could be resolved.
    pub config_dir: PathBuf,
    /// A short name for it: the systemd unit (`deluged`), else the user whose home it is
    /// in, else the directory's name.
    pub name: String,
    /// The client is running with this config directory.
    pub running: bool,
    /// The systemd units that start it.
    pub units: Vec<String>,
    /// The port its remote control listens on, from its settings.
    pub control_port: Option<u16>,
    /// How many torrents it has, when the directory could be read.
    pub torrents: Option<u32>,
    /// Why it couldn't be read, if it couldn't.
    pub problem: Option<Text>,
}
