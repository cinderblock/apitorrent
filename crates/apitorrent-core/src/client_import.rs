//! Planning an import from another client into a space, and the plain-text report of it.
//!
//! [`plan`] turns what [`crate::clients::load`] read into the rows apitorrent stores,
//! without touching the filesystem beyond reading it. Two callers carry a plan out: the
//! running daemon (`Core::import_client`, which starts each torrent at once), and
//! `apitorrentd import <client>`, which writes the rows for the daemon to start on its next
//! start (see [`write`]). [`report`] describes a plan in plain text meant to be pasted into
//! a chat: counts, save paths and the storage roots they fall in, labels, limits, and what
//! can't be carried over.
//!
//! Importing twice is safe: torrents the space already has are left alone and listed.

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_import::{ClientEncryption, ClientSettings, ClientState};
use apitorrent_metainfo::{Magnet, Torrent};
use apitorrent_types::files::{MoveCompleted, MoveWhen};
use apitorrent_types::spaces::{SpaceId, SpaceSettings};
use apitorrent_types::ssl::CertificateFiles;
use apitorrent_types::{
    ClientKind, ImportFilter, ImportOptions, ImportOrigin, ImportSettingsPick, ImportSkip,
    SeedLimitAction, SeedLimits, Settings, TorrentLimits,
};

use crate::catch_up::{ImportChoices, paths_in, written_since};
use crate::db::{Completed, Database, There, TorrentRow};
use crate::seeding::SeedState;
use crate::{Key, import};

/// Where a plan imports to.
#[derive(Debug, Clone)]
pub struct Target<'a> {
    pub space: SpaceId,
    pub slug: &'a str,
    /// The space's storage roots; empty means any path.
    pub roots: &'a [String],
    /// Where torrents without a save path of their own go.
    pub download_dir: &'a Path,
    /// Torrent ids the space already has.
    pub present: &'a HashSet<String>,
    /// Save path prefixes to rewrite (`from`, `to`).
    pub map: &'a [(String, String)],
    /// Add everything paused.
    pub paused: bool,
    /// Give every torrent the client's seed limits as its own (a space other than
    /// `default`, whose seed limits have no space-wide level).
    pub limits_per_torrent: bool,
    /// What of each torrent comes over.
    pub options: &'a ImportOptions,
    /// The queue position of the first imported torrent.
    pub first_position: u32,
    /// Whether I2P is on here, which decides the networks of torrents with trackers there.
    pub i2p: bool,
}

/// One torrent to add.
#[derive(Debug, Clone)]
pub struct PlannedTorrent {
    pub name: String,
    /// The client's id for it (for most, its v1 info-hash in lowercase hex), which a hybrid
    /// or v2 torrent's apitorrent id isn't.
    pub client_id: String,
    pub torrent: Arc<Torrent>,
    pub row: TorrentRow,
    pub have: Option<Bitfield>,
    /// There may be more of it on disk than `have` says: the missing pieces are checked.
    pub check_missing: bool,
    /// When the client saved which pieces it has, where that is known.
    pub saved_at: Option<std::time::SystemTime>,
    pub file_paths: Option<Vec<Vec<String>>>,
    pub limits: TorrentLimits,
    pub seed: SeedState,
    pub label: Option<String>,
    /// Options set there that don't carry over.
    pub not_carried: Vec<Text>,
    /// Only a `.torrent` file left in the client's folder (see
    /// [`apitorrent_import::ClientTorrent::leftover`]): imported paused, with nothing to
    /// take over.
    pub leftover: bool,
    /// File order, sequential files and moving completed files.
    pub files: crate::files::FileOptions,
    /// What the client does with it: one waiting in its queue counts as running.
    pub there: There,
    /// What an SSL torrent's peers are shown.
    pub certificate: Option<CertificateFiles>,
}

/// A magnet link the client never got the metadata for.
#[derive(Debug, Clone)]
pub struct PlannedMagnet {
    pub name: String,
    pub client_id: String,
    pub uri: String,
    pub row: TorrentRow,
    pub there: There,
}

#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub torrents: Vec<PlannedTorrent>,
    pub magnets: Vec<PlannedMagnet>,
    /// Names of torrents the space already has.
    pub already: Vec<String>,
    pub skipped: Vec<ImportSkip>,
}

/// The picked ones of the client's settings applied to the instance's (for the `default`
/// space).
pub fn apply_instance_settings(s: &mut Settings, d: &ClientSettings, pick: ImportSettingsPick) {
    if pick.download_rate {
        s.download_rate = d.max_download_rate.unwrap_or(0);
    }
    if pick.upload_rate {
        s.upload_rate = d.max_upload_rate.unwrap_or(0);
    }
    if pick.max_connections
        && let Some(n) = d.max_connections
    {
        s.max_connections = n;
    }
    if pick.queue_slots {
        s.queue.max_active_downloads = d.max_active_downloading.unwrap_or(0);
        s.queue.max_active_seeds = d.max_active_seeding.unwrap_or(0);
        s.queue.max_active = d.max_active_limit.unwrap_or(0);
    }
    if pick.ignore_slow {
        s.queue.ignore_slow = d.dont_count_slow;
    }
    if pick.seed_limits {
        s.seed_limits = d.seed_limits.unwrap_or_default();
    }
    if pick.encryption {
        s.encryption = encryption_policy(d.encryption);
    }
    if pick.discovery {
        s.discovery = discovery(d);
    }
    if pick.proxy {
        match d.proxy.as_ref().map(proxy_settings) {
            // A proxy the settings would refuse (a username too long, say) would fail the
            // whole import; it is left out instead, and the rest comes over.
            Some(p) => match crate::settings::validate_proxy(&p) {
                Ok(()) => s.proxy = p,
                Err(e) => tracing::warn!(error = %e, "the client's proxy doesn't come over"),
            },
            // No proxy there: none here either. The rest of the proxy settings (and a
            // stored password) are kept, for turning it back on.
            None => s.proxy.kind = apitorrent_types::ProxyType::None,
        }
    }
}

/// The client's proxy as apitorrent's proxy settings, password and all. An empty password is
/// `Some("")`, which removes a stored one when the settings are saved.
fn proxy_settings(p: &apitorrent_import::ClientProxy) -> apitorrent_types::ProxySettings {
    use apitorrent_import::ClientProxyKind;
    use apitorrent_types::ProxyType;
    apitorrent_types::ProxySettings {
        kind: match p.kind {
            ClientProxyKind::Socks4 => ProxyType::Socks4,
            ClientProxyKind::Socks5 => ProxyType::Socks5,
            ClientProxyKind::Http => ProxyType::Http,
        },
        host: p.hostname.clone(),
        port: p.port,
        way: Some(apitorrent_types::network::ProxyWay::default()),
        username: p.username.clone(),
        password: Some(p.password.clone()),
        password_set: false,
        proxy_hostnames: p.proxy_hostnames,
        proxy_peers: p.proxy_peer_connections,
        proxy_trackers: p.proxy_tracker_connections,
        force: p.force_proxy,
    }
}

/// The client's proxy in words, for the dry run: `SOCKS5 proxy.example:1080 as me (with a
/// password); names, peers and trackers through it; forced`.
fn describe_proxy(p: Option<&apitorrent_import::ClientProxy>) -> String {
    use apitorrent_import::ClientProxyKind;
    let Some(p) = p else {
        return "none".to_owned();
    };
    let kind = match p.kind {
        ClientProxyKind::Socks4 => "SOCKS4",
        ClientProxyKind::Socks5 => "SOCKS5",
        ClientProxyKind::Http => "HTTP",
    };
    let mut out = format!("{kind} {}:{}", p.hostname, p.port);
    if !p.username.is_empty() {
        let _ = write!(out, " as {}", p.username);
    }
    if !p.password.is_empty() {
        out.push_str(" (with a password)");
    }
    let through: Vec<&str> = [
        (p.proxy_hostnames, "names"),
        (p.proxy_peer_connections || p.force_proxy, "peers"),
        (p.proxy_tracker_connections || p.force_proxy, "trackers"),
    ]
    .into_iter()
    .filter_map(|(on, what)| on.then_some(what))
    .collect();
    if !through.is_empty() {
        let _ = write!(out, "; {} through it", join_and(&through));
    }
    if p.force_proxy {
        out.push_str("; forced");
    }
    out
}

/// `a`, `a and b`, `a, b and c`.
fn join_and(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn discovery(d: &ClientSettings) -> apitorrent_types::DiscoverySettings {
    let [dht, lsd, upnp, natpmp] = d.discovery;
    apitorrent_types::DiscoverySettings {
        dht,
        lsd,
        upnp,
        natpmp,
    }
}

/// [`ClientEncryption`]'s policies.
const FORCED: u8 = 0;
const DISABLED: u8 = 2;

/// The client's encryption settings as the nearest of apitorrent's policies. A client may
/// set incoming and outgoing apart; apitorrent has one policy for both, so the stricter of
/// the two wins.
pub fn encryption_policy(e: ClientEncryption) -> apitorrent_types::EncryptionPolicy {
    use apitorrent_types::EncryptionPolicy as P;
    if e.in_policy == FORCED || e.out_policy == FORCED {
        P::Required
    } else if e.in_policy == DISABLED && e.out_policy == DISABLED {
        P::Disabled
    } else if e.level == 0 {
        P::PreferPlaintext
    } else {
        P::Enabled
    }
}

/// How [`encryption_policy`] maps it, when that isn't one to one.
fn encryption_note(client: ClientKind, e: ClientEncryption) -> Option<Text> {
    let name = |p: u8| match p {
        FORCED => text!("forced"),
        DISABLED => text!("disabled"),
        _ => text!("enabled"),
    };
    (e.in_policy != e.out_policy).then(|| {
        text!(
            "{client} has separate settings for incoming ({incoming}) and outgoing ({outgoing}) encryption; apitorrent has one for both",
            client,
            incoming = name(e.in_policy),
            outgoing = name(e.out_policy)
        )
    })
}

/// The picked ones of the client's settings applied to another space's: its rates,
/// connections and slots. (Its seed limits go on each torrent: see
/// [`Target::limits_per_torrent`].)
pub fn apply_space_settings(s: &mut SpaceSettings, d: &ClientSettings, pick: ImportSettingsPick) {
    if pick.download_rate {
        s.download_rate = d.max_download_rate.unwrap_or(0);
    }
    if pick.upload_rate {
        s.upload_rate = d.max_upload_rate.unwrap_or(0);
    }
    if pick.max_connections {
        s.max_connections = d.max_connections.unwrap_or(0);
    }
    if pick.queue_slots {
        s.max_active_downloads = d.max_active_downloading.unwrap_or(0);
        s.max_active_seeds = d.max_active_seeding.unwrap_or(0);
        s.max_active = d.max_active_limit.unwrap_or(0);
    }
}

/// The client's folder for completed torrents, if it was picked, as the space's own
/// move-when-complete setting: the whole torrent moves there once complete. Off there is off
/// here, when something would move files otherwise: `server` is what the space follows
/// without a setting of its own. A folder that the space can't use doesn't come over, and
/// this says why.
pub fn apply_space_move(
    s: &mut SpaceSettings,
    slug: &str,
    server: &MoveCompleted,
    state: &ClientState,
    pick: ImportSettingsPick,
    map: &[(String, String)],
) -> Option<Text> {
    if !pick.move_completed {
        return None;
    }
    let client = state.client;
    let Some(to) = &state.settings.move_completed else {
        if s.move_completed.as_ref().unwrap_or(server).active() {
            s.move_completed = Some(MoveCompleted::default());
        }
        return None;
    };
    let to = import::remap(to, map);
    if !Path::new(&to).is_absolute() || !crate::spaces::plain(Path::new(&to)) {
        return Some(text!(
            "{client}'s folder for completed files wasn't imported: {to} isn't a full path",
            client,
            to
        ));
    }
    if root_of(&s.storage_roots, Path::new(&to)).is_none() {
        return Some(text!(
            "{client}'s folder for completed files wasn't imported: {to} is outside space {space}'s storage roots",
            client,
            to,
            space = slug
        ));
    }
    s.move_completed = Some(MoveCompleted {
        enabled: true,
        to,
        when: MoveWhen::WholeTorrent,
        rules: Vec::new(),
    });
    None
}

/// The names of the settings `pick` holds; the instance-wide ones only for the default
/// space.
fn setting_names(pick: ImportSettingsPick, default_space: bool) -> Vec<&'static str> {
    [
        (pick.download_rate, "download rate"),
        (pick.upload_rate, "upload rate"),
        (pick.max_connections, "connections"),
        (pick.queue_slots, "active slots"),
        (pick.ignore_slow && default_space, "slow torrents"),
        (pick.seed_limits, "seed limits"),
        (pick.encryption && default_space, "encryption"),
        (
            pick.discovery && default_space,
            "peer discovery and port forwarding",
        ),
        (pick.proxy && default_space, "proxy"),
        (pick.move_completed, "move when complete"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect()
}

fn encryption_name(e: apitorrent_types::EncryptionPolicy) -> &'static str {
    use apitorrent_types::EncryptionPolicy as P;
    match e {
        P::Disabled => "off",
        P::Enabled => "on when the peer can",
        P::PreferPlaintext => "the handshake only, when the peer allows",
        P::Required => "required",
    }
}

/// The client's settings, for showing before an import. `map` rewrites its paths; without
/// one it is on another machine, whose folders mean nothing here.
#[must_use]
pub fn settings_view(
    client: ClientKind,
    d: &ClientSettings,
    map: Option<&[(String, String)]>,
) -> apitorrent_types::ImportSettingsView {
    let mut changed = changed(client, d);
    changed.move_completed &= map.is_some();
    apitorrent_types::ImportSettingsView {
        move_completed: d
            .move_completed
            .as_deref()
            .zip(map)
            .map(|(to, map)| import::remap(to, map)),
        download_rate: d.max_download_rate,
        upload_rate: d.max_upload_rate,
        max_connections: d.max_connections,
        max_active_downloading: d.max_active_downloading,
        max_active_seeding: d.max_active_seeding,
        max_active: d.max_active_limit,
        dont_count_slow: d.dont_count_slow,
        seed_limits: d.seed_limits,
        encryption: encryption_policy(d.encryption),
        encryption_note: encryption_note(client, d.encryption),
        discovery: discovery(d),
        changed,
        proxy: d.proxy.as_ref().map(|p| {
            let mut s = proxy_settings(p);
            s.password_set = !p.password.is_empty();
            s.password = None;
            s
        }),
    }
}

/// Which of the client's settings differ from its defaults.
pub fn changed(client: ClientKind, d: &ClientSettings) -> ImportSettingsPick {
    let z = crate::clients::default_settings(client);
    ImportSettingsPick {
        download_rate: d.max_download_rate != z.max_download_rate,
        upload_rate: d.max_upload_rate != z.max_upload_rate,
        max_connections: d.max_connections != z.max_connections,
        queue_slots: (
            d.max_active_downloading,
            d.max_active_seeding,
            d.max_active_limit,
        ) != (
            z.max_active_downloading,
            z.max_active_seeding,
            z.max_active_limit,
        ),
        ignore_slow: d.dont_count_slow != z.dont_count_slow,
        seed_limits: d.seed_limits != z.seed_limits,
        encryption: d.encryption != z.encryption,
        discovery: d.discovery != z.discovery,
        proxy: d.proxy != z.proxy,
        move_completed: d.move_completed != z.move_completed,
    }
}

/// Moving completed downloads, the ending of unfinished files, sequential download, first
/// and last pieces first, and super-seeding, as apitorrent's file options: the whole torrent moves once complete;
/// files download in the torrent's order, each front to back. A destination outside the
/// space's storage roots doesn't come over, and says so in `not_carried`.
fn file_options(
    d: &apitorrent_import::ClientTorrent,
    torrent: &Torrent,
    t: &Target<'_>,
    not_carried: &mut Vec<Text>,
) -> crate::files::FileOptions {
    use apitorrent_types::files::FileOrder;
    let o = t.options;
    let mut out = crate::files::FileOptions::default();
    if o.move_completed
        && let Some(to) = &d.move_completed
    {
        let to = import::remap(to, t.map);
        let path = Path::new(&to);
        if !path.is_absolute() {
            not_carried.push(text!(
                "move completed downloads to {to} (not a full path)",
                to
            ));
        } else if root_of(t.roots, path).is_none() {
            not_carried.push(text!(
                "move completed downloads to {to} (outside space {space}'s storage roots)",
                to,
                space = t.slug
            ));
        } else {
            out.move_completed = Some(MoveCompleted {
                enabled: true,
                to,
                when: MoveWhen::WholeTorrent,
                rules: Vec::new(),
            });
        }
    }
    if o.sequential && d.sequential {
        out.order = Some(FileOrder::Torrent);
        out.sequential = torrent
            .info
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_pad())
            .map(|(i, _)| (u32::try_from(i).expect("fits"), 0))
            .collect();
    }
    out.unfinished_ending = d
        .unfinished_ending
        .clone()
        .filter(|ending| d.renamed.values().any(|n| n.ends_with(ending.as_str())));
    out.first_last = o.first_last && d.first_last;
    out.super_seed = o.super_seed && d.super_seed;
    out
}

/// The storage root a path is in: `Some(root)`, `Some("")` when the space has none (any
/// path), `None` when it is outside all of them.
pub(crate) fn root_of<'r>(roots: &'r [String], path: &Path) -> Option<&'r str> {
    if roots.is_empty() {
        return Some("");
    }
    roots
        .iter()
        .find(|r| path.starts_with(r.as_str()))
        .map(String::as_str)
}

fn now_ms() -> i64 {
    crate::now_ms()
}

/// What one of the client's torrents is, for previewing and filtering an import.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// The info-hash id apitorrent will give it (the client's own id when it can't be read).
    pub id: String,
    /// The client's id for it.
    pub client_id: String,
    pub name: String,
    pub label: Option<String>,
    pub tags: Vec<String>,
    /// Its trackers' hosts, lowercase, without duplicates.
    pub hosts: Vec<String>,
    /// Where its files are, after the path mapping.
    pub save_path: PathBuf,
    pub size: u64,
    /// Done, 0 to 1, from the resume data.
    pub progress: Option<f64>,
    /// Not running there (paused, or a leftover).
    pub paused: bool,
    /// A `.torrent` file left in the client's folder that it doesn't list.
    pub leftover: bool,
    /// Why it can't be read.
    pub error: Option<Text>,
    /// What else it has that an import may carry over.
    pub details: Details,
}

/// A torrent's options there, as the import's choices see them.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the client's own per-torrent switches"
)]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Details {
    pub private: bool,
    pub limits: TorrentLimits,
    pub seed_limits: Option<SeedLimits>,
    /// Files not downloaded there.
    pub skipped_files: u32,
    pub renamed_files: u32,
    pub downloaded: u64,
    pub uploaded: u64,
    pub seeding_secs: u64,
    pub queue: Option<u32>,
    /// Milliseconds since the epoch.
    pub added_at: Option<i64>,
    /// Its tracker list there differs from the `.torrent` file's.
    pub edited_trackers: bool,
    /// Where the client moves it when it completes, after the path mapping.
    pub move_completed: Option<String>,
    pub sequential: bool,
    pub first_last: bool,
    pub super_seed: bool,
    pub not_carried: Vec<Text>,
}

/// Tracker tiers without empty tiers or blank URLs, for comparing.
fn tiers(t: &[Vec<String>]) -> Vec<Vec<&str>> {
    t.iter()
        .map(|tier| {
            tier.iter()
                .map(|u| u.trim())
                .filter(|u| !u.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|tier| !tier.is_empty())
        .collect()
}

impl Summary {
    pub fn complete(&self) -> bool {
        self.progress.is_some_and(|p| p >= 1.0)
    }
}

/// A client's data as the API shows it, with how many of its torrents were imported.
pub fn install_view(
    f: apitorrent_import::Found,
    here: u32,
    elsewhere: u32,
) -> apitorrent_types::ClientInstall {
    apitorrent_types::ClientInstall {
        client: f.client,
        config_dir: f.config_dir.display().to_string(),
        suggested_slug: suggested_slug(f.client, Path::new(&f.name)),
        name: f.name,
        running: f.running,
        units: f.units,
        control_port: f.control_port,
        torrents: f.torrents,
        problem: f.problem,
        imported_here: here,
        imported_elsewhere: elsewhere,
    }
}

/// The host of a tracker URL, lowercase.
pub fn tracker_host(url: &str) -> Option<String> {
    url::Url::parse(url.trim())
        .ok()?
        .host_str()
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
}

fn hosts<'a>(urls: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut out: Vec<String> = urls.into_iter().filter_map(|u| tracker_host(u)).collect();
    out.sort();
    out.dedup();
    out
}

/// Each of the client's torrents, described (in its order).
pub fn summarize(
    state: &ClientState,
    map: &[(String, String)],
    download_dir: &Path,
) -> Vec<Summary> {
    state
        .torrents
        .iter()
        .map(|d| {
            let save_path = import::save_path(
                d.save_path.as_deref(),
                state.settings.download_location.as_deref(),
                download_dir,
                map,
            );
            let mut out = Summary {
                id: d.id.to_ascii_lowercase(),
                client_id: d.id.to_ascii_lowercase(),
                name: d.id.clone(),
                label: d.label.clone(),
                tags: apitorrent_types::tags::imported(&d.tags),
                hosts: d
                    .trackers
                    .as_ref()
                    .map(|t| hosts(t.iter().flatten()))
                    .unwrap_or_default(),
                save_path,
                size: 0,
                progress: None,
                paused: d.paused || d.leftover,
                leftover: d.leftover,
                error: None,
                details: Details {
                    private: false,
                    limits: TorrentLimits {
                        download_rate: d.max_download_rate.unwrap_or(0),
                        upload_rate: d.max_upload_rate.unwrap_or(0),
                        max_connections: d.max_connections,
                        upload_slots: d.max_upload_slots,
                    },
                    seed_limits: d.seed_limits,
                    skipped_files: 0,
                    renamed_files: u32::try_from(d.renamed.len()).unwrap_or(u32::MAX),
                    downloaded: d.total_downloaded,
                    uploaded: d.total_uploaded,
                    seeding_secs: d.seeding_secs,
                    queue: d.queue,
                    added_at: d.added_at.map(|s| s.saturating_mul(1000)),
                    edited_trackers: false,
                    move_completed: d.move_completed.as_deref().map(|p| import::remap(p, map)),
                    sequential: d.sequential,
                    first_last: d.first_last,
                    super_seed: d.super_seed,
                    not_carried: d.not_carried.clone(),
                },
            };
            match Torrent::from_bytes(&d.torrent) {
                Ok(t) => {
                    out.details.private = t.info.private;
                    out.details.edited_trackers = d
                        .trackers
                        .as_ref()
                        .is_some_and(|mine| tiers(mine) != tiers(&t.trackers));
                    let files = t.info.files.len();
                    out.details.skipped_files = d
                        .file_priorities
                        .as_ref()
                        .filter(|p| p.len() == files)
                        .map_or(0, |p| p.iter().map(|&x| u32::from(x == 0)).sum());
                    out.id = t.info.info_hashes().id_string();
                    out.name.clone_from(&t.info.name);
                    out.size = t.info.content_length();
                    if d.trackers.is_none() {
                        out.hosts = hosts(t.trackers.iter().flatten());
                    }
                    let count = t.info.piece_count();
                    out.progress = d
                        .pieces
                        .as_deref()
                        .filter(|p| p.len() as u64 == count && count > 0)
                        .map(|p| {
                            #[allow(clippy::cast_precision_loss, reason = "a fraction for display")]
                            let f = p.iter().filter(|&&b| b != 0).count() as f64 / count as f64;
                            f
                        });
                }
                Err(e) => match d.magnet.as_deref().map(Magnet::parse) {
                    Some(Ok(m)) => {
                        out.id = m.info_hashes.id_string();
                        if let Some(n) = m.display_name {
                            out.name = n;
                        }
                        if d.trackers.is_none() {
                            out.hosts = hosts(&m.trackers);
                        }
                        out.progress = Some(0.0);
                    }
                    _ => out.error = Some(unreadable(d, &e)),
                },
            }
            out
        })
        .collect()
}

/// What is wrong with the files of the client's torrents, by id (as apitorrent has it): the
/// data the client says it has isn't where its files should be, or can't be read. Started
/// here, those torrents would download it again. Looks at the disk, and reads none of it.
pub fn files_problems(
    state: &ClientState,
    map: &[(String, String)],
    download_dir: &Path,
) -> std::collections::HashMap<String, Text> {
    let target = Target {
        space: apitorrent_types::spaces::DEFAULT_SPACE,
        slug: "",
        roots: &[],
        download_dir,
        present: &HashSet::new(),
        map,
        paused: true,
        limits_per_torrent: false,
        options: &ImportOptions::default(),
        first_position: 0,
        i2p: false,
    };
    // Such a path (a Windows one on Linux, say) isn't used: the plan has the default folder.
    let elsewhere: std::collections::HashMap<String, &str> = state
        .torrents
        .iter()
        .filter_map(|d| {
            let there = d.save_path.as_deref()?;
            let here = import::remap(there, map);
            (!Path::new(&here).is_absolute()).then(|| (d.id.to_ascii_lowercase(), there))
        })
        .collect();
    plan(state, &target)
        .torrents
        .iter()
        .filter_map(|t| {
            let why = match elsewhere.get(&t.client_id) {
                Some(there) => text!("{folder} isn't a folder on this server", folder = there),
                None => files_problem(t)?,
            };
            Some((t.row.id.clone(), why))
        })
        .collect()
}

fn files_problem(t: &PlannedTorrent) -> Option<Text> {
    let have = t.have.as_ref().filter(|h| !h.none_set())?;
    let layout = apitorrent_engine::layout::Layout::from_info(&t.torrent.info);
    let wanted = |file: usize| {
        let prios = t.row.file_priorities.as_ref();
        prios.and_then(|p| p.get(file)).is_none_or(|&p| p != 0)
    };
    // How long each file has to be for the pieces the client has. Pieces at the edge of a
    // skipped file may be kept elsewhere, so only wanted files count.
    let mut needed = vec![0u64; layout.files().len()];
    for piece in have.iter_ones() {
        let size = layout.piece_size(piece) as usize;
        for s in layout.segments(layout.piece_offset(piece), size) {
            if !s.pad && wanted(s.file) {
                needed[s.file] = needed[s.file].max(s.file_offset + s.len as u64);
            }
        }
    }
    let names: Vec<Vec<String>> = t.file_paths.clone().unwrap_or_else(|| {
        let files = t.torrent.info.files.iter();
        files.map(|f| f.path.clone()).collect()
    });
    let ending = t.files.unfinished_ending.as_deref();
    let save_path = Path::new(&t.row.save_path);
    let paths = paths_in(save_path, &names);
    let (mut checked, mut missing) = (0usize, 0usize);
    for (path, &needed) in paths.iter().zip(&needed).filter(|(_, n)| **n > 0) {
        // The name it saved can be older than the one the file got once finished.
        let finished = ending.and_then(|ending| {
            let name = path.file_name()?.to_str()?;
            Some(path.with_file_name(crate::files::finished_name(name, ending)?))
        });
        let mut at = path.as_path();
        let mut found = std::fs::metadata(at);
        if found.is_err()
            && let Some(finished) = &finished
            && let Ok(m) = std::fs::metadata(finished)
        {
            at = finished;
            found = Ok(m);
        }
        match found {
            Ok(m) if m.is_file() && m.len() >= needed => {
                // The first one found tells whether what the client saved can be read.
                if checked == missing
                    && let Err(e) = std::fs::File::open(at)
                {
                    return Some(text!("can't read {path}", path = at.display(); e));
                }
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Some(text!("can't read {path}", path = at.display(); e));
            }
            _ => missing += 1,
        }
        checked += 1;
    }
    let dir = save_path.display();
    if missing == 0 {
        None
    } else if missing == checked {
        Some(text!("its files aren't in {dir}", dir))
    } else {
        Some(text!(
            "{missing} of its {checked} files are missing from {dir}, or are smaller than expected",
            missing,
            checked,
            dir
        ))
    }
}

/// Whether a host matches a filter entry: the same host, or a subdomain of it.
fn host_matches(host: &str, entry: &str) -> bool {
    let entry = entry.trim().trim_end_matches('.').to_ascii_lowercase();
    !entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}")))
}

/// Whether a torrent passes a filter.
pub fn matches(s: &Summary, f: &ImportFilter) -> bool {
    let label = s.label.as_deref().unwrap_or("");
    let same = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    if !f.labels.is_empty() && !f.labels.iter().any(|l| same(l, label)) {
        return false;
    }
    if f.exclude_labels.iter().any(|l| same(l, label)) {
        return false;
    }
    if !f.trackers.is_empty()
        && !s
            .hosts
            .iter()
            .any(|h| f.trackers.iter().any(|e| host_matches(h, e)))
    {
        return false;
    }
    if !f.save_paths.is_empty()
        && !f
            .save_paths
            .iter()
            .any(|p| !p.trim().is_empty() && s.save_path.starts_with(p.trim()))
    {
        return false;
    }
    if f.complete.is_some_and(|c| c != s.complete()) {
        return false;
    }
    if f.paused.is_some_and(|p| p != s.paused) {
        return false;
    }
    if let Some(words) = &f.name {
        let name = s.name.to_lowercase();
        if !words
            .split_whitespace()
            .all(|w| name.contains(&w.to_lowercase()))
        {
            return false;
        }
    }
    if !f.ids.is_empty() {
        let wanted = |id: &str| f.ids.iter().any(|w| w.trim().eq_ignore_ascii_case(id));
        if !wanted(&s.id) && !wanted(&s.client_id) {
            return false;
        }
    }
    true
}

/// Keep only the torrents the filter takes; returns how many were left out.
pub fn select(
    state: &mut ClientState,
    filter: &ImportFilter,
    map: &[(String, String)],
    download_dir: &Path,
) -> u32 {
    if filter.is_empty() {
        return 0;
    }
    let keep: Vec<bool> = summarize(state, map, download_dir)
        .iter()
        .map(|s| matches(s, filter))
        .collect();
    let before = state.torrents.len();
    let mut i = 0;
    state.torrents.retain(|_| {
        i += 1;
        keep[i - 1]
    });
    u32::try_from(before - state.torrents.len()).unwrap_or(u32::MAX)
}

/// A space slug from a client's config directory's name (`deluge-tv` → `deluge-tv`,
/// `.config/deluge` → `deluge`), or the client's own name when that gives none.
pub fn suggested_slug(client: ClientKind, config_dir: &Path) -> String {
    let name = config_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(40).collect();
    let slug = slug.trim_end_matches('-').to_owned();
    if slug.is_empty() {
        client.slug().to_owned()
    } else {
        slug
    }
}

/// Why a torrent with no magnet link to go by can't be imported.
fn unreadable(d: &apitorrent_import::ClientTorrent, e: &dyn std::fmt::Display) -> Text {
    if d.torrent.is_empty() && d.magnet.is_none() {
        text!("it has neither a .torrent file nor a magnet link there")
    } else {
        text!("unreadable .torrent"; e)
    }
}

/// Plan importing what the client has into `t`'s space.
pub fn plan(state: &ClientState, t: &Target<'_>) -> Plan {
    let o = t.options;
    let mut out = Plan::default();
    let mut position = t.first_position;
    let mut seen: HashSet<String> = HashSet::new();
    // The client's queue order (the order `load` gives), or the order they were added in.
    let mut order: Vec<&apitorrent_import::ClientTorrent> = state.torrents.iter().collect();
    if !o.queue_order {
        order.sort_by_key(|d| (d.added_at.is_none(), d.added_at.unwrap_or(0), d.id.clone()));
    }
    let added_at = |d: &apitorrent_import::ClientTorrent| match d.added_at {
        Some(s) if o.added_dates => s.saturating_mul(1000),
        _ => now_ms(),
    };
    // This goes with the added date: a torrent dated now can't have completed before.
    let completed = |d: &apitorrent_import::ClientTorrent| match d.completed_at {
        Some(s) if o.added_dates => Completed::At(s.saturating_mul(1000)),
        _ => Completed::Unknown,
    };
    for d in order {
        let label = o.label_for(d.label.as_deref());
        let tags = o.tags_for(&d.tags);
        let bytes = match &d.trackers {
            Some(tiers) if o.trackers => {
                import::with_trackers(&d.torrent, tiers).unwrap_or_else(|| d.torrent.clone())
            }
            _ => d.torrent.clone(),
        };
        let torrent = match Torrent::from_bytes(&bytes) {
            Ok(parsed) => Arc::new(parsed),
            Err(e) => {
                // A magnet that never got its metadata there: add it as a magnet.
                let Some(uri) = &d.magnet else {
                    out.skipped.push(ImportSkip {
                        name: d.id.clone(),
                        reason: unreadable(d, &e),
                    });
                    continue;
                };
                let magnet = match Magnet::parse(uri) {
                    Ok(m) => m,
                    Err(e) => {
                        out.skipped.push(ImportSkip {
                            name: d.id.clone(),
                            reason: text!("no metadata, and its magnet link doesn't parse"; e),
                        });
                        continue;
                    }
                };
                let id = magnet.info_hashes.id_string();
                let name = magnet.display_name.clone().unwrap_or_else(|| id.clone());
                if t.present.contains(&id) || !seen.insert(id.clone()) {
                    out.already.push(name);
                    continue;
                }
                let save = import::save_path(
                    d.save_path.as_deref(),
                    state.settings.download_location.as_deref(),
                    t.download_dir,
                    t.map,
                );
                if root_of(t.roots, &save).is_none() {
                    out.skipped.push(ImportSkip {
                        name,
                        reason: text!(
                            "{folder} is outside space {space}'s storage roots",
                            folder = save.display(),
                            space = t.slug
                        ),
                    });
                    continue;
                }
                let row = TorrentRow {
                    space: t.space,
                    id: id.clone(),
                    info_hash_v1: magnet.info_hashes.get_v1().map(|h| h.to_hex()),
                    info_hash_v2: magnet.info_hashes.get_v2().map(|h| h.to_hex()),
                    name: name.clone(),
                    torrent: Vec::new(),
                    save_path: save.to_string_lossy().into_owned(),
                    label: label.clone(),
                    tags,
                    added_at: added_at(d),
                    completed: Completed::NotYet,
                    paused: t.paused || d.paused,
                    have: None,
                    file_priorities: None,
                    downloaded_total: 0,
                    uploaded_total: 0,
                    placements: None,
                    held_path: None,
                    unwanted_policy: 0,
                    queue_position: position,
                    download_rate: 0,
                    upload_rate: 0,
                    max_connections: None,
                    upload_slots: None,
                    magnet: Some(uri.clone()),
                    naming: 0,
                    linked: None,
                    file_paths: None,
                    trackers: None,
                    network: crate::i2p::guess(crate::i2p::places(&magnet), t.i2p),
                };
                position += 1;
                out.magnets.push(PlannedMagnet {
                    name,
                    client_id: d.id.to_ascii_lowercase(),
                    uri: uri.clone(),
                    row,
                    there: There::running(!d.paused),
                });
                continue;
            }
        };
        let name = torrent.info.name.clone();
        let id = torrent.info.info_hashes().id_string();
        if t.present.contains(&id) || !seen.insert(id.clone()) {
            out.already.push(name);
            continue;
        }
        let save_path = import::save_path(
            d.save_path.as_deref(),
            state.settings.download_location.as_deref(),
            t.download_dir,
            t.map,
        );
        if root_of(t.roots, &save_path).is_none() {
            out.skipped.push(ImportSkip {
                name,
                reason: text!(
                    "{folder} is outside space {space}'s storage roots",
                    folder = save_path.display(),
                    space = t.slug
                ),
            });
            continue;
        }
        let files = torrent.info.files.len();
        let mut prios = d
            .file_priorities
            .clone()
            .filter(|p| p.len() == files)
            .unwrap_or_else(|| vec![4; files]);
        if !o.skipped_files {
            for p in prios.iter_mut().filter(|p| **p == 0) {
                *p = 4;
            }
        }
        let pieces = u32::try_from(torrent.info.piece_count()).unwrap_or(0);
        let have = d
            .pieces
            .as_deref()
            .and_then(|p| import::pieces_bitfield(p, pieces));
        let file_paths = import::file_layout(&torrent, &save_path, &d.renamed);
        let limits = if o.torrent_limits {
            TorrentLimits {
                download_rate: d.max_download_rate.unwrap_or(0),
                upload_rate: d.max_upload_rate.unwrap_or(0),
                max_connections: d.max_connections,
                upload_slots: d.max_upload_slots,
            }
        } else {
            TorrentLimits::default()
        };
        let (downloaded, uploaded, seeding_secs) = if o.totals {
            (d.total_downloaded, d.total_uploaded, d.seeding_secs)
        } else {
            (0, 0, 0)
        };
        let mut not_carried = d.not_carried.clone();
        let mut files_options = file_options(d, &torrent, t, &mut not_carried);
        // Complete there: no setting here moves it. Without its pieces, nobody knows yet.
        files_options.leave_complete(&torrent, &prios, have.as_ref());
        let certificate = d
            .certificate
            .clone()
            .filter(|_| torrent.info.ssl_cert.is_some())
            .filter(|c| match crate::certificates::read(c) {
                Ok(_) => true,
                Err(e) => {
                    not_carried.push(text!("its SSL certificate"; e));
                    false
                }
            });
        let hashes = torrent.info.info_hashes();
        let row = TorrentRow {
            space: t.space,
            id: id.clone(),
            info_hash_v1: hashes.get_v1().map(|h| h.to_hex()),
            info_hash_v2: hashes.get_v2().map(|h| h.to_hex()),
            name: name.clone(),
            torrent: bytes,
            save_path: save_path.to_string_lossy().into_owned(),
            label: label.clone(),
            tags,
            added_at: added_at(d),
            completed: completed(d),
            // A leftover never ran there; it waits here to be looked at.
            paused: t.paused || d.paused || d.leftover,
            have: have.as_ref().map(|h| h.as_bytes().to_vec()),
            file_priorities: Some(prios),
            downloaded_total: downloaded,
            uploaded_total: uploaded,
            placements: None,
            held_path: None,
            unwanted_policy: 0,
            queue_position: position,
            download_rate: limits.download_rate,
            upload_rate: limits.upload_rate,
            max_connections: limits.max_connections,
            upload_slots: limits.upload_slots,
            magnet: None,
            naming: 0,
            linked: None,
            file_paths: file_paths
                .as_ref()
                .map(|p| serde_json::to_string(p).expect("paths serialize")),
            trackers: None,
            network: crate::i2p::guess(crate::tracker_urls(&torrent), t.i2p),
        };
        position += 1;
        // A torrent's limits include the global ones it follows, so only one that differs
        // from the global setting gets limits of its own (or every one, the global
        // setting's, where the global setting has nowhere to go).
        let global = state.settings.seed_limits;
        let own = if o.seed_limits && d.seed_limits != global {
            Some(d.seed_limits.unwrap_or_default())
        } else {
            t.limits_per_torrent.then(|| global.unwrap_or_default())
        };
        out.torrents.push(PlannedTorrent {
            name,
            client_id: d.id.to_ascii_lowercase(),
            torrent,
            row,
            have,
            check_missing: false,
            saved_at: d.saved_at,
            file_paths,
            limits,
            seed: SeedState {
                seed_ms: seeding_secs.saturating_mul(1000),
                limits: own,
                ..SeedState::default()
            },
            label,
            not_carried,
            leftover: d.leftover,
            files: files_options,
            there: There::running(!d.paused && !d.leftover),
            certificate,
        });
    }
    out
}

/// Store a plan's torrents for the daemon to start on its next start, each recorded as
/// imported from `origin`. Those that start running were taken
/// over at `taken_over_at` (see [`take_over_running`]); paused ones wait to be. Returns how
/// many were written; one that fails is skipped with its reason.
pub fn write(
    db: &mut Database,
    plan: &Plan,
    origin: &ImportOrigin,
    taken_over_at: Option<i64>,
    choices: &ImportChoices,
) -> (usize, Vec<ImportSkip>) {
    let mut written = 0;
    let mut failed = Vec::new();
    let imported = |db: &Database, row: &TorrentRow, client_id: &str, leftover, there| {
        let r = imported_row(
            row,
            client_id,
            origin,
            taken_over_at,
            leftover,
            there,
            choices,
        );
        if let Err(e) = db.set_imported(&r) {
            tracing::warn!(torrent = %row.name, error = %e, "could not record it as imported");
        }
    };
    for t in &plan.torrents {
        match db.insert_torrent(&t.row) {
            Ok(()) => {
                let key = Key::new(t.row.space, t.row.id.clone());
                if t.files != crate::files::FileOptions::default() {
                    let json = serde_json::to_string(&t.files).expect("file options serialize");
                    if let Err(e) = db.set_file_options(&key, Some(&json)) {
                        tracing::warn!(torrent = %t.name, error = %e, "could not store file options");
                    }
                }
                if let Err(e) = db.save_seed_states(&[(key, t.seed)]) {
                    tracing::warn!(torrent = %t.name, error = %e, "could not store seeding time");
                }
                imported(db, &t.row, &t.client_id, t.leftover, t.there);
                written += 1;
            }
            Err(e) => failed.push(ImportSkip {
                name: t.name.clone(),
                reason: Text::raw(e),
            }),
        }
    }
    for m in &plan.magnets {
        match db.insert_torrent(&m.row) {
            Ok(()) => {
                imported(db, &m.row, &m.client_id, false, m.there);
                written += 1;
            }
            Err(e) => failed.push(ImportSkip {
                name: m.name.clone(),
                reason: Text::raw(e),
            }),
        }
    }
    (written, failed)
}

/// The record of one imported torrent: taken over at `taken_over_at` if it starts running,
/// waiting to be if it is added paused. A `leftover` (a `.torrent` file the client doesn't
/// list) has nothing to take over, so it counts as taken over at once. `there` says whether
/// the client runs it, and `choices` what the import was told.
pub fn imported_row(
    row: &TorrentRow,
    client_id: &str,
    origin: &ImportOrigin,
    taken_over_at: Option<i64>,
    leftover: bool,
    there: There,
    choices: &ImportChoices,
) -> crate::db::ImportedRow {
    let now = now_ms();
    let skipped = row.file_priorities.iter().flatten().zip(0..);
    let choices = ImportChoices {
        skipped: skipped
            .filter_map(|(&p, i)| (p == 0).then_some(i))
            .collect(),
        ..choices.clone()
    };
    crate::db::ImportedRow {
        key: Key::new(row.space, row.id.clone()),
        origin: origin.clone(),
        imported_at: now,
        taken_over_at: if leftover {
            Some(now)
        } else if row.paused {
            None
        } else {
            taken_over_at
        },
        source_id: (client_id != row.id).then(|| client_id.to_owned()),
        leftover,
        // The client doesn't list a leftover: there is nothing to ask it about later.
        released_at: leftover.then_some(now),
        there,
        choices: Some(serde_json::to_string(&choices).expect("choices serialize")),
    }
}

/// The client's ids of the plan's torrents that would start running here.
#[must_use]
pub fn running_ids(plan: &Plan) -> Vec<String> {
    plan.torrents
        .iter()
        .filter(|t| !t.row.paused)
        .map(|t| t.client_id.clone())
        .chain(
            plan.magnets
                .iter()
                .filter(|m| !m.row.paused)
                .map(|m| m.client_id.clone()),
        )
        .collect()
}

/// The tracker hosts of the plan's private torrents, sorted: the trackers that may only
/// accept clients on a list, and knew these torrents as the other client's.
#[must_use]
pub fn private_tracker_hosts(plan: &Plan) -> Vec<String> {
    hosts(
        plan.torrents
            .iter()
            .filter(|t| t.torrent.info.private)
            .flat_map(|t| t.torrent.trackers.iter().flatten()),
    )
}

/// Before an import starts any torrent here, pause the client's copies (see `clients`).
/// `None` when nothing starts. Those it turns out to have stopped come in paused. If it runs
/// but can't be made to stop them, everything is imported paused instead, with a warning.
pub async fn take_over_running(
    plan: &mut Plan,
    origin: &ImportOrigin,
    login: Option<&apitorrent_types::ClientLogin>,
    warnings: &mut Vec<Text>,
) -> Option<Stopped> {
    let running = running_ids(plan);
    if running.is_empty() {
        return None;
    }
    let mut asked = HashSet::new();
    let done = async {
        let mut seen =
            crate::clients::look(&crate::clients::Host::here(), origin, &running, login).await?;
        let busy: Vec<String> = runs(&seen);
        let held = crate::clients::until_closed(&crate::clients::Host::here(), origin, &busy).await;
        seen.retain(|id, _| !held.contains(id));
        for t in planned(plan) {
            if *t.paused {
                continue;
            }
            if held.contains(t.client_id) {
                *t.paused = true;
            } else if seen.get(t.client_id) == Some(&false) {
                *t.paused = true;
                *t.there = There::Stopped;
            }
        }
        if !held.is_empty() {
            warnings.push(text!("{count, plural, one {# magnet link came in paused: {client} is still fetching its metadata. Resume it here once {client} has the metadata or is closed.} other {# magnet links came in paused: {client} is still fetching their metadata. Resume them here once {client} has the metadata or is closed.}}", count = held.len(), client = origin.client));
        }
        asked.extend(seen.into_iter().filter_map(|(id, runs)| runs.then_some(id)));
        crate::clients::pause(
            &crate::clients::Host::here(),
            origin,
            &running_ids(plan),
            login,
        )
        .await
    }
    .await;
    match done {
        Ok(_) => Some(Stopped {
            at: now_ms(),
            ran: !asked.is_empty(),
        }),
        Err(e) => {
            for t in planned(plan) {
                *t.paused = true;
                if asked.contains(t.client_id) {
                    *t.there = There::AskedToStop;
                }
            }
            warnings.push(text!(
                "{why}. Everything was imported paused; resuming a torrent here tries again to \
                 pause it in {client} first.",
                why = e,
                client = origin.client
            ));
            None
        }
    }
}

/// The ids of those that run, from what [`crate::clients::look`] saw.
pub(crate) fn runs(seen: &std::collections::HashMap<String, bool>) -> Vec<String> {
    seen.iter()
        .filter(|&(_, &runs)| runs)
        .map(|(id, _)| id.clone())
        .collect()
}

/// What both kinds of planned torrent have.
struct PlannedMut<'a> {
    client_id: &'a str,
    paused: &'a mut bool,
    there: &'a mut There,
}

fn planned(plan: &mut Plan) -> impl Iterator<Item = PlannedMut<'_>> {
    let torrents = plan.torrents.iter_mut().map(|t| PlannedMut {
        client_id: &t.client_id,
        paused: &mut t.row.paused,
        there: &mut t.there,
    });
    let magnets = plan.magnets.iter_mut().map(|m| PlannedMut {
        client_id: &m.client_id,
        paused: &mut m.row.paused,
        there: &mut m.there,
    });
    torrents.chain(magnets)
}

/// The client has stopped the torrents that start here.
#[derive(Debug, Clone, Copy)]
pub struct Stopped {
    pub at: i64,
    /// It was running some of them until it was asked to stop them.
    pub ran: bool,
}

impl Stopped {
    /// Plan again with what the client saved as it stopped them: it may have downloaded more
    /// since its files were first read. `state` is what `plan` was made from, by `planner`.
    pub fn catch_up(
        self,
        state: &mut ClientState,
        origin: &ImportOrigin,
        plan: Plan,
        planner: &dyn Fn(&ClientState) -> Plan,
    ) -> Plan {
        let mut plan = plan;
        if self.ran {
            let running: HashSet<String> = running_ids(&plan).into_iter().collect();
            let which = apitorrent_import::Which::These(&running);
            match crate::clients::load_some(origin, which) {
                Ok(fresh) => {
                    let mut fresh: std::collections::HashMap<_, _> = fresh
                        .torrents
                        .into_iter()
                        .map(|t| (t.id.to_ascii_lowercase(), t))
                        .collect();
                    for t in &mut state.torrents {
                        let id = t.id.to_ascii_lowercase();
                        if let Some(now) = fresh.remove(&id) {
                            *t = now;
                        }
                        t.paused = !running.contains(&id);
                    }
                    plan = planner(state);
                }
                Err(e) => {
                    tracing::warn!(client = %origin.client, error = %e, "couldn't read again what it saved");
                }
            }
        }
        for t in plan.torrents.iter_mut().filter(|t| !t.row.paused) {
            let Some(have) = t.have.as_ref().filter(|h| !h.is_full()) else {
                continue;
            };
            let files = || {
                let own = || {
                    t.torrent
                        .info
                        .files
                        .iter()
                        .map(|f| f.path.clone())
                        .collect()
                };
                let names: Vec<Vec<String>> = t.file_paths.clone().unwrap_or_else(own);
                paths_in(Path::new(&t.row.save_path), &names)
            };
            if self.ran || written_since(t.saved_at, &files()) {
                tracing::debug!(torrent = %t.name, saved = have.count_ones(), "checking for more than was saved");
                t.check_missing = true;
                // Until that is done, the next start checks all of it.
                t.row.have = None;
            }
        }
        plan
    }
}

/// Run a future to completion from synchronous code, inside a multi-threaded runtime or
/// outside any.
fn block_on<F: std::future::Future>(f: F) -> F::Output {
    match tokio::runtime::Handle::try_current() {
        Ok(h) => tokio::task::block_in_place(|| h.block_on(f)),
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime for the call to the other client")
            .block_on(f),
    }
}

fn rate(bytes_per_sec: Option<u64>) -> String {
    match bytes_per_sec {
        None | Some(0) => "no limit".to_owned(),
        Some(b) if b >= 1024 * 1024 => format!("{:.1} MiB/s", to_f64(b) / 1_048_576.0),
        Some(b) => format!("{:.0} KiB/s", to_f64(b) / 1024.0),
    }
}

#[allow(clippy::cast_precision_loss)]
fn to_f64(v: u64) -> f64 {
    v as f64
}

fn count(n: Option<u32>) -> String {
    n.map_or_else(|| "no limit".to_owned(), |n| n.to_string())
}

/// Seed limits in words: `ratio 2 (then pause)`.
fn limits_in_words(l: Option<SeedLimits>) -> String {
    let Some(l) = l.filter(SeedLimits::active) else {
        return "off".to_owned();
    };
    let mut parts = Vec::new();
    if l.ratio > 0.0 {
        parts.push(format!("ratio {}", l.ratio));
    }
    if l.seed_minutes > 0 {
        parts.push(format!("{} minutes seeded", l.seed_minutes));
    }
    if l.idle_minutes > 0 {
        parts.push(format!("{} minutes without uploading", l.idle_minutes));
    }
    let then = match l.action {
        SeedLimitAction::Pause => "pause",
        SeedLimitAction::Remove => "remove",
        SeedLimitAction::RemoveWithData => "remove with its files",
    };
    format!("{} (then {then})", parts.join(" or "))
}

/// What the report needs to know besides the plan.
#[derive(Debug, Clone)]
pub struct ReportContext<'a> {
    pub config_dir: &'a Path,
    pub slug: &'a str,
    /// The space doesn't exist yet: the import creates it.
    pub creates_space: bool,
    pub roots: &'a [String],
    pub download_dir: &'a Path,
    /// What of each torrent, and of the client's settings, the import takes.
    pub options: &'a ImportOptions,
    /// Save path prefixes to rewrite.
    pub map: &'a [(String, String)],
    pub dry_run: bool,
    /// After a real import: how many rows were written.
    pub written: Option<usize>,
    pub failed: &'a [ImportSkip],
    /// How many torrents the filter left out.
    pub not_selected: u32,
}

/// A plain-text report of a plan, to paste into a chat.
#[allow(clippy::too_many_lines)]
pub fn report(state: &ClientState, plan: &Plan, c: &ReportContext<'_>) -> String {
    let client = state.client;
    let mut out = String::new();
    let line = "=".repeat(60);
    let _ = writeln!(out, "{line}");
    if c.dry_run {
        let _ = writeln!(
            out,
            "apitorrent {client} import: DRY RUN (nothing was changed)"
        );
    } else {
        let _ = writeln!(out, "apitorrent {client} import");
    }
    let _ = writeln!(out, "{line}");
    let _ = writeln!(
        out,
        "{:<16}{}",
        format!("{client} config:"),
        c.config_dir.display()
    );
    let _ = writeln!(
        out,
        "Into space:     {}{}",
        c.slug,
        if c.creates_space {
            if c.dry_run {
                " (doesn't exist yet: would be created)"
            } else {
                " (created)"
            }
        } else {
            ""
        }
    );
    let _ = writeln!(out, "Default folder: {}", c.download_dir.display());
    if c.not_selected > 0 {
        let _ = writeln!(
            out,
            "Filter:         left out {} torrent{}",
            c.not_selected,
            if c.not_selected == 1 { "" } else { "s" }
        );
    }
    let private = private_tracker_hosts(plan);
    if !private.is_empty() {
        let _ = writeln!(
            out,
            "Private:        {} (they see apitorrent; check that each allows it)",
            private.join(", ")
        );
    }
    let _ = writeln!(
        out,
        "Storage roots:  {}",
        if c.roots.is_empty() {
            "none (any path)".to_owned()
        } else {
            c.roots.join(", ")
        }
    );

    let with_resume = plan.torrents.iter().filter(|t| t.have.is_some()).count();
    let verb = if c.dry_run {
        "would import:"
    } else {
        "to import:"
    };
    let _ = writeln!(
        out,
        "
COUNTS"
    );
    let _ = writeln!(
        out,
        "  {:<26}{}",
        format!("torrents in {client}:"),
        state.torrents.len()
    );
    let _ = writeln!(
        out,
        "  {verb:<26}{} ({with_resume} with progress from {client}, {} to check)",
        plan.torrents.len(),
        plan.torrents.len() - with_resume,
    );
    let _ = writeln!(out, "  magnets without metadata: {}", plan.magnets.len());
    let _ = writeln!(out, "  already in this space:    {}", plan.already.len());
    let _ = writeln!(out, "  can't import:             {}", plan.skipped.len());
    if let Some(n) = c.written {
        let _ = writeln!(out, "  written:                  {n}");
    }

    // Save paths, each with its storage root.
    let mut paths: BTreeMap<String, usize> = BTreeMap::new();
    for t in &plan.torrents {
        *paths.entry(t.row.save_path.clone()).or_default() += 1;
    }
    for m in &plan.magnets {
        *paths.entry(m.row.save_path.clone()).or_default() += 1;
    }
    let _ = writeln!(out, "\nSAVE PATHS ({})", paths.len());
    for (path, n) in &paths {
        let root = match root_of(c.roots, Path::new(path)) {
            Some("") => "any path allowed".to_owned(),
            Some(r) => format!("in storage root {r}"),
            None => "outside the storage roots".to_owned(),
        };
        let what = if *n == 1 { "torrent" } else { "torrents" };
        let _ = writeln!(out, "  {path}  ({n} {what}, {root})");
    }
    let outside: Vec<&ImportSkip> = plan
        .skipped
        .iter()
        .filter(|s| s.reason.to_string().contains("outside"))
        .collect();
    if !outside.is_empty() {
        let _ = writeln!(
            out,
            "  {} more outside the space's storage roots (see CAN'T IMPORT)",
            outside.len()
        );
    }

    let mut labels: BTreeMap<String, usize> = BTreeMap::new();
    for t in &plan.torrents {
        *labels
            .entry(t.label.clone().unwrap_or_else(|| "(none)".to_owned()))
            .or_default() += 1;
    }
    for m in &plan.magnets {
        *labels
            .entry(m.row.label.clone().unwrap_or_else(|| "(none)".to_owned()))
            .or_default() += 1;
    }
    let _ = writeln!(out, "\nLABELS ({})", labels.len());
    for (label, n) in &labels {
        let _ = writeln!(out, "  {label}: {n}");
    }
    let mut tags: BTreeMap<&str, usize> = BTreeMap::new();
    let rows = plan.torrents.iter().map(|t| &t.row);
    for tag in rows
        .chain(plan.magnets.iter().map(|m| &m.row))
        .flat_map(|r| &r.tags)
    {
        *tags.entry(tag).or_default() += 1;
    }
    if !tags.is_empty() {
        let _ = writeln!(out, "\nTAGS ({})", tags.len());
        for (tag, n) in &tags {
            let _ = writeln!(out, "  {tag}: {n}");
        }
    }

    let d = &state.settings;
    let _ = writeln!(out, "\nGLOBAL LIMITS ({client})");
    let _ = writeln!(
        out,
        "  download {}, upload {}, connections {}",
        rate(d.max_download_rate),
        rate(d.max_upload_rate),
        count(d.max_connections)
    );
    let _ = writeln!(
        out,
        "  active torrents: downloading {}, seeding {}, in all {}; slow ones {}",
        count(d.max_active_downloading),
        count(d.max_active_seeding),
        count(d.max_active_limit),
        if d.dont_count_slow {
            "don't count"
        } else {
            "count"
        }
    );
    let _ = writeln!(out, "  stop seeding at: {}", limits_in_words(d.seed_limits));
    let _ = writeln!(
        out,
        "  encryption: {}{}",
        encryption_name(encryption_policy(d.encryption)),
        encryption_note(client, d.encryption)
            .map(|n| format!(" ({n})"))
            .unwrap_or_default()
    );
    let on_off = |on: bool| if on { "on" } else { "off" };
    let [dht, lsd, upnp, natpmp] = d.discovery;
    let _ = writeln!(
        out,
        "  DHT {}, local discovery {}, UPnP {}, NAT-PMP {}",
        on_off(dht),
        on_off(lsd),
        on_off(upnp),
        on_off(natpmp)
    );
    let changed = changed(client, d);
    let changed_names: Vec<&str> = setting_names(changed, true);
    if !changed_names.is_empty() {
        let _ = writeln!(
            out,
            "  changed from {client}'s defaults: {}",
            changed_names.join(", ")
        );
    }
    let _ = writeln!(out, "  proxy: {}", describe_proxy(d.proxy.as_ref()));
    let _ = writeln!(
        out,
        "  move completed torrents to: {}",
        d.move_completed
            .as_deref()
            .map_or_else(|| "nowhere".to_owned(), |to| import::remap(to, c.map))
    );
    let pick = c.options.settings;
    let default_space = c.slug == apitorrent_types::spaces::DEFAULT_SLUG;
    // Moving completed torrents is up to the space, the default one too.
    let moves =
        setting_names(pick, default_space).len() > 1 && default_space && pick.move_completed;
    let taken = setting_names(
        ImportSettingsPick {
            move_completed: pick.move_completed && !moves,
            ..pick
        },
        default_space,
    );
    let where_to = if taken.is_empty() {
        "not taken (pass --settings, or --setting NAME, to take them)".to_owned()
    } else if moves {
        format!(
            "{} become the instance's settings; move when complete becomes space {}'s",
            taken.join(", "),
            c.slug
        )
    } else if default_space && pick.move_completed {
        format!("move when complete becomes space {}'s", c.slug)
    } else if default_space {
        format!("{} become the instance's settings", taken.join(", "))
    } else if pick.seed_limits {
        format!(
            "{} become space {}'s; the seed limits become each torrent's own",
            taken.join(", "),
            c.slug
        )
    } else {
        format!("{} become space {}'s", taken.join(", "), c.slug)
    };
    let _ = writeln!(out, "  -> {where_to}");

    let o = c.options;
    let keep = |on: bool| if on { "kept" } else { "left out" };
    let _ = writeln!(out, "\nPER-TORRENT OPTIONS");
    let renames: Vec<String> = o
        .label_renames
        .iter()
        .map(
            |r| match r.to.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                Some(to) => format!("{} -> {to}", r.from),
                None => format!("{} dropped", r.from),
            },
        )
        .collect();
    let renamed = if o.labels && !renames.is_empty() {
        format!(" ({})", renames.join(", "))
    } else {
        String::new()
    };
    let _ = writeln!(out, "  labels:            {}{renamed}", keep(o.labels));
    let _ = writeln!(out, "  tags:              {}", keep(o.tags));
    let _ = writeln!(
        out,
        "  queue order:       {}",
        if o.queue_order {
            format!("{client}'s")
        } else {
            "by date added".to_owned()
        }
    );
    let _ = writeln!(out, "  added dates:       {}", keep(o.added_dates));
    let _ = writeln!(out, "  totals, seed time: {}", keep(o.totals));
    let _ = writeln!(
        out,
        "  skipped files:     {}",
        if o.skipped_files {
            "stay skipped"
        } else {
            "downloaded"
        }
    );
    let _ = writeln!(
        out,
        "  trackers:          {}",
        if o.trackers {
            format!("{client}'s lists")
        } else {
            "each .torrent's own".to_owned()
        }
    );
    let _ = writeln!(out, "  speed limits:      {}", keep(o.torrent_limits));
    let _ = writeln!(out, "  seed limits:       {}", keep(o.seed_limits));
    let _ = writeln!(out, "  move completed:    {}", keep(o.move_completed));
    let _ = writeln!(out, "  sequential:        {}", keep(o.sequential));
    let _ = writeln!(out, "  first/last pieces: {}", keep(o.first_last));
    let _ = writeln!(out, "  super-seeding:     {}", keep(o.super_seed));

    let limited: Vec<&PlannedTorrent> = plan
        .torrents
        .iter()
        .filter(|t| {
            t.limits != TorrentLimits::default()
                || (t.seed.limits.is_some()
                    && t.seed.limits != Some(d.seed_limits.unwrap_or_default()))
        })
        .collect();
    let _ = writeln!(out, "\nPER-TORRENT LIMITS ({})", limited.len());
    for t in &limited {
        let mut parts = Vec::new();
        if t.limits.download_rate > 0 {
            parts.push(format!("down {}", rate(Some(t.limits.download_rate))));
        }
        if t.limits.upload_rate > 0 {
            parts.push(format!("up {}", rate(Some(t.limits.upload_rate))));
        }
        if let Some(n) = t.limits.max_connections {
            parts.push(format!("{n} connections"));
        }
        if let Some(n) = t.limits.upload_slots {
            parts.push(format!("{n} upload slots"));
        }
        if let Some(l) = t.seed.limits {
            parts.push(if l.active() {
                format!("stop at {}", limits_in_words(Some(l)))
            } else {
                "seeds without a limit".to_owned()
            });
        }
        let _ = writeln!(out, "  {}: {}", t.name, parts.join(", "));
    }

    let notes: Vec<(String, String)> = plan
        .torrents
        .iter()
        .flat_map(|t| {
            t.not_carried
                .iter()
                .map(move |n| (t.name.clone(), n.to_string()))
        })
        .collect();
    let problems = plan.skipped.len() + c.failed.len() + notes.len() + state.label_options.len();
    let _ = writeln!(out, "\nCAN'T IMPORT OR CARRY OVER ({problems})");
    for s in plan.skipped.iter().chain(c.failed) {
        let _ = writeln!(out, "  skipped {}: {}", s.name, s.reason);
    }
    for (name, n) in &notes {
        let _ = writeln!(out, "  {name}: {n}");
    }
    for n in &state.label_options {
        let _ = writeln!(out, "  {n}");
    }

    if !plan.already.is_empty() {
        let _ = writeln!(
            out,
            "\nALREADY IN THIS SPACE ({}, left as they are)",
            plan.already.len()
        );
        for name in &plan.already {
            let _ = writeln!(out, "  {name}");
        }
    }
    if !state.warnings.is_empty() {
        let _ = writeln!(out, "\nWARNINGS ({})", state.warnings.len());
        for w in &state.warnings {
            let _ = writeln!(out, "  {w}");
        }
    }
    let _ = writeln!(out, "\n{line}");
    if c.dry_run {
        let _ = writeln!(out, "Run again without --dry-run to import.");
    } else if c.written.is_some() {
        let _ = writeln!(
            out,
            "Start (or restart) apitorrentd to start them; progress from {client} is checked \
             against the files, not rehashed."
        );
    }
    let _ = writeln!(out, "{line}");
    out
}

/// The folder a space's torrents go to by default, as the running core decides it (see
/// `Core::download_dir`).
pub fn default_folder(
    space: SpaceId,
    slug: &str,
    settings: &SpaceSettings,
    instance: &Path,
) -> PathBuf {
    if let Some(d) = &settings.download_dir {
        return PathBuf::from(d);
    }
    if space == apitorrent_types::spaces::DEFAULT_SPACE {
        return instance.to_path_buf();
    }
    settings
        .storage_roots
        .first()
        .map_or_else(|| instance.join(slug), PathBuf::from)
}

/// What `apitorrentd import <client>` asks for.
#[derive(Debug, Clone)]
pub struct OfflineImport {
    pub client: ClientKind,
    /// The client's config directory.
    pub config_dir: PathBuf,
    /// The space to import into, created if missing.
    pub space: String,
    /// Report only; change nothing.
    pub dry_run: bool,
    /// Save path prefixes to rewrite.
    pub map: Vec<(String, String)>,
    pub paused: bool,
    /// What of each torrent, and of the client's settings, comes over.
    pub options: ImportOptions,
    /// Which torrents to take.
    pub filter: ImportFilter,
    /// The login of the client's web interface, for one that asks for it.
    pub login: Option<apitorrent_types::ClientLogin>,
}

/// Import into the instance in `data_dir` without a running daemon: rows the daemon starts
/// on its next start. A dry run opens nothing for writing. Returns the plain-text report.
pub fn run_offline(
    data_dir: &Path,
    instance_download_dir: &Path,
    req: &OfflineImport,
) -> Result<String, Text> {
    use apitorrent_types::spaces::{DEFAULT_SLUG, DEFAULT_SPACE, valid_slug};
    if !valid_slug(&req.space) {
        return Err(text!(
            "\"{space}\" isn't a space slug: 1 to 40 lowercase letters, digits and dashes",
            space = req.space
        ));
    }
    let origin = ImportOrigin::here(req.client, req.config_dir.to_string_lossy().into_owned());
    let state = crate::clients::load(&origin)?;
    let db_path = data_dir.join("apitorrent.db");
    let mut db = if req.dry_run {
        Database::open_read_only(&db_path)
            .map_err(|e| text!("{db_path}", db_path = db_path.display(); e))?
    } else {
        std::fs::create_dir_all(data_dir)
            .map_err(|e| text!("{data_dir}", data_dir = data_dir.display(); e))?;
        Some(
            Database::open(&db_path)
                .map_err(|e| text!("{db_path}", db_path = db_path.display(); e))?,
        )
    };
    let mut warnings = Vec::new();
    if req.dry_run && db.is_none() {
        warnings.push(text!(
            "{file} doesn't exist yet or is from another version of apitorrent: the report \
             assumes the space is empty",
            file = db_path.display()
        ));
    }
    let spaces = match &db {
        Some(db) => db.spaces().map_err(Text::raw)?,
        None => Vec::new(),
    };
    let existing = spaces.iter().find(|s| s.slug == req.space).cloned();
    let creates_space = existing.is_none() && req.space != DEFAULT_SLUG;
    // A new space keeps the client's default folder as its own.
    let mut settings = existing.as_ref().map_or_else(
        || SpaceSettings {
            download_dir: state
                .settings
                .download_location
                .as_deref()
                .map(|p| import::remap(p, &req.map))
                .filter(|p| Path::new(p).is_absolute()),
            ..SpaceSettings::default()
        },
        |s| s.settings.clone(),
    );
    let space_id = match (&existing, req.space == DEFAULT_SLUG) {
        (Some(s), _) => s.id,
        (None, true) => DEFAULT_SPACE,
        (None, false) => match (&db, req.dry_run) {
            (Some(db), false) => db
                .insert_space(&req.space, &req.space, "", &settings, now_ms())
                .map_err(|e| text!("could not create space {space}", space = req.space; e))?,
            // Not created in a dry run; any id will do for the plan.
            _ => SpaceId::MAX,
        },
    };
    // A dry run says what couldn't be taken, too.
    let server = match &db {
        Some(db) => {
            let stored = db.meta(crate::SETTINGS_KEY).map_err(Text::raw)?;
            let session = apitorrent_engine::SessionConfig::default();
            crate::settings::from_stored(stored.as_deref(), &session)?.move_completed
        }
        None => MoveCompleted::default(),
    };
    warnings.extend(apply_space_move(
        &mut settings,
        &req.space,
        &server,
        &state,
        req.options.settings,
        &req.map,
    ));
    if req.options.settings.any()
        && !req.dry_run
        && let Some(db) = &db
    {
        if space_id == DEFAULT_SPACE {
            let stored = db.meta(crate::SETTINGS_KEY).map_err(Text::raw)?;
            let mut s = crate::settings::from_stored(
                stored.as_deref(),
                &apitorrent_engine::SessionConfig::default(),
            )?;
            apply_instance_settings(&mut s, &state.settings, req.options.settings);
            let json = serde_json::to_string(&s).expect("settings serialize");
            db.set_meta(crate::SETTINGS_KEY, &json).map_err(Text::raw)?;
        } else {
            apply_space_settings(&mut settings, &state.settings, req.options.settings);
        }
        if existing.as_ref().is_none_or(|s| s.settings != settings) {
            let name = existing
                .as_ref()
                .map_or(req.space.as_str(), |s| s.name.as_str());
            let description = existing.as_ref().map_or("", |s| s.description.as_str());
            db.update_space(space_id, name, description, &settings)
                .map_err(Text::raw)?;
        }
    }
    let present = match &db {
        Some(db) => db.torrent_ids(space_id).map_err(Text::raw)?,
        None => HashSet::new(),
    };
    let i2p = match &db {
        Some(db) => {
            let stored = db.meta(crate::SETTINGS_KEY).map_err(Text::raw)?;
            let session = apitorrent_engine::SessionConfig::default();
            let settings = crate::settings::from_stored(stored.as_deref(), &session)?;
            crate::i2p::config(&settings).is_some()
        }
        None => false,
    };
    let first_position = match &db {
        Some(db) => db.next_queue_position(space_id).map_err(Text::raw)?,
        None => 0,
    };
    let download_dir = default_folder(space_id, &req.space, &settings, instance_download_dir);
    let target = Target {
        space: space_id,
        slug: &req.space,
        roots: &settings.storage_roots,
        download_dir: &download_dir,
        present: &present,
        map: &req.map,
        paused: req.paused,
        limits_per_torrent: space_id != DEFAULT_SPACE && req.options.settings.seed_limits,
        options: &req.options,
        first_position,
        i2p,
    };
    let mut state = state;
    let not_selected = select(&mut state, &req.filter, &req.map, &download_dir);
    let planner = |state: &ClientState| plan(state, &target);
    let mut plan = planner(&state);
    let (written, failed) = if let (Some(db), false) = (&mut db, req.dry_run) {
        let stopped = block_on(take_over_running(
            &mut plan,
            &origin,
            req.login.as_ref(),
            &mut warnings,
        ));
        if let Some(stopped) = stopped {
            plan = stopped.catch_up(&mut state, &origin, plan, &planner);
        }
        let choices = ImportChoices {
            path_map: req.map.clone(),
            options: req.options.clone(),
            skipped: Vec::new(),
        };
        let (n, failed) = write(db, &plan, &origin, stopped.map(|s| s.at), &choices);
        (Some(n), failed)
    } else {
        let n = running_ids(&plan).len();
        if n > 0 {
            warnings.push(text!(
                "{n, plural, one {# torrent} other {# torrents}} would start running: the import first pauses them in \
                 {client}, if it is running",
                n,
                client = req.client
            ));
        }
        (None, Vec::new())
    };
    state.warnings.extend(warnings);
    Ok(report(
        &state,
        &plan,
        &ReportContext {
            config_dir: &req.config_dir,
            slug: &req.space,
            creates_space,
            roots: &settings.storage_roots,
            download_dir: &download_dir,
            options: &req.options,
            map: &req.map,
            dry_run: req.dry_run,
            written,
            failed: &failed,
            not_selected,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> Summary {
        Summary {
            id: "aa".into(),
            client_id: "aa".into(),
            name: "Some.Show.S01E02.1080p".into(),
            label: Some("TV".into()),
            tags: Vec::new(),
            hosts: vec!["tracker.example.org".into(), "udp.other.net".into()],
            save_path: PathBuf::from("/srv/torrents/tv"),
            size: 10,
            progress: Some(1.0),
            paused: false,
            leftover: false,
            error: None,
            details: Details::default(),
        }
    }

    fn f() -> ImportFilter {
        ImportFilter::default()
    }

    #[test]
    fn filters() {
        let s = summary();
        assert!(matches(&s, &f()));
        assert!(matches(
            &s,
            &ImportFilter {
                labels: vec!["tv".into()],
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                labels: vec![String::new()],
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                exclude_labels: vec!["Tv".into()],
                ..f()
            }
        ));
        assert!(matches(
            &s,
            &ImportFilter {
                trackers: vec!["example.org".into()],
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                trackers: vec!["ample.org".into()],
                ..f()
            }
        ));
        assert!(matches(
            &s,
            &ImportFilter {
                save_paths: vec!["/srv/torrents".into()],
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                save_paths: vec!["/srv/tor".into()],
                ..f()
            }
        ));
        assert!(matches(
            &s,
            &ImportFilter {
                complete: Some(true),
                paused: Some(false),
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                complete: Some(false),
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                paused: Some(true),
                ..f()
            }
        ));
        assert!(matches(
            &s,
            &ImportFilter {
                name: Some("show s01e02".into()),
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                name: Some("show s02".into()),
                ..f()
            }
        ));
        assert!(matches(
            &s,
            &ImportFilter {
                ids: vec!["AA".into()],
                ..f()
            }
        ));
        assert!(!matches(
            &s,
            &ImportFilter {
                ids: vec!["bb".into()],
                ..f()
            }
        ));
        // Kinds combine with "and".
        assert!(!matches(
            &s,
            &ImportFilter {
                labels: vec!["tv".into()],
                complete: Some(false),
                ..f()
            }
        ));
        let unknown = Summary {
            progress: None,
            ..summary()
        };
        assert!(!matches(
            &unknown,
            &ImportFilter {
                complete: Some(true),
                ..f()
            }
        ));
    }

    #[test]
    fn hosts_and_slugs() {
        assert_eq!(
            tracker_host("https://Tracker.Example.org:443/abc/announce").as_deref(),
            Some("tracker.example.org")
        );
        assert_eq!(tracker_host("udp://t.net:1337").as_deref(), Some("t.net"));
        assert_eq!(tracker_host("not a url"), None);
        assert_eq!(
            suggested_slug(ClientKind::Deluge, Path::new("/home/u/.config/deluge")),
            "deluge"
        );
        assert_eq!(
            suggested_slug(ClientKind::Deluge, Path::new("/srv/Deluge TV_2")),
            "deluge-tv-2"
        );
        assert_eq!(
            suggested_slug(ClientKind::Deluge, Path::new("/srv/...")),
            "deluge"
        );
    }

    fn stop_at(ratio: f64) -> SeedLimits {
        SeedLimits {
            ratio,
            ..SeedLimits::default()
        }
    }

    /// A Deluge state with two private torrents: `b` added first but queued second, `a`
    /// labelled "tv" with limits, totals, an edited tracker and a skipped file.
    fn two_torrents() -> ClientState {
        use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
        let make = |name: &str, host: &str| {
            let bytes = TorrentBuilder::new(name, Version::V1)
                .piece_length(16 * 1024)
                .file(FileSource::from_bytes(&["one"], vec![1u8; 100]))
                .file(FileSource::from_bytes(&["two"], vec![2u8; 100]))
                .tracker_tier(vec![format!("https://{host}/announce")])
                .private(true)
                .build()
                .unwrap();
            let id = Torrent::from_bytes(&bytes)
                .unwrap()
                .info
                .info_hashes()
                .get_v1()
                .unwrap()
                .to_hex();
            apitorrent_import::ClientTorrent {
                save_path: Some("/srv/t".into()),
                ..apitorrent_import::ClientTorrent::new(id, bytes)
            }
        };
        let mut a = make("a", "a.example.org");
        a.label = Some("TV".into());
        a.queue = Some(0);
        a.added_at = Some(2_000);
        a.completed_at = Some(2_500);
        a.file_priorities = Some(vec![4, 0]);
        a.total_downloaded = 10;
        a.total_uploaded = 20;
        a.seeding_secs = 30;
        a.max_upload_rate = Some(1024);
        a.seed_limits = Some(stop_at(3.0));
        a.trackers = Some(vec![vec!["https://new.example.org/announce".into()]]);
        let mut b = make("b", "b.example.org");
        b.queue = Some(1);
        b.added_at = Some(1_000);
        ClientState {
            torrents: vec![a, b],
            ..ClientState::new(ClientKind::Deluge)
        }
    }

    fn plan_with(state: &ClientState, options: &ImportOptions) -> Plan {
        let present = HashSet::new();
        plan(
            state,
            &Target {
                space: 1,
                slug: "tv",
                roots: &[],
                download_dir: Path::new("/dl"),
                present: &present,
                map: &[],
                paused: false,
                limits_per_torrent: false,
                options,
                first_position: 0,
                i2p: false,
            },
        )
    }

    /// A `.torrent` file Deluge left but doesn't list comes over paused, keeps its file's
    /// date, and is recorded as a leftover with nothing to take over.
    #[test]
    fn leftovers_come_over_paused() {
        let mut state = two_torrents();
        state.torrents[1].leftover = true;
        let summaries = summarize(&state, &[], Path::new("/dl"));
        assert!(summaries[1].leftover && summaries[1].paused);
        assert!(!summaries[0].leftover);

        let p = plan_with(&state, &ImportOptions::default());
        let b = p.torrents.iter().find(|t| t.name == "b").unwrap();
        assert!(b.leftover && b.row.paused);
        assert_eq!(b.row.added_at, 1_000_000);
        assert_eq!(b.row.completed, Completed::Unknown);
        let origin = ImportOrigin::here(ClientKind::Deluge, "/deluge".into());
        let choices = ImportChoices::default();
        let r = imported_row(&b.row, &b.client_id, &origin, None, true, b.there, &choices);
        assert!(r.leftover);
        assert!(
            r.taken_over_at.is_some(),
            "Deluge never had it: nothing to take over"
        );

        let a = p.torrents.iter().find(|t| t.name == "a").unwrap();
        assert!(!a.leftover && !a.row.paused);
        let r = imported_row(
            &a.row,
            &a.client_id,
            &origin,
            None,
            false,
            a.there,
            &choices,
        );
        assert_eq!(r.choices().skipped, [1], "b.bin");
        assert!(!r.leftover && r.taken_over_at.is_none());
        assert_eq!(r.there, There::Running);
    }

    #[test]
    fn everything_comes_over_by_default() {
        let state = two_torrents();
        let p = plan_with(&state, &ImportOptions::default());
        let a = &p.torrents[0];
        assert_eq!(a.name, "a", "Deluge's queue order");
        assert_eq!(a.row.queue_position, 0);
        assert_eq!(a.label.as_deref(), Some("TV"));
        assert_eq!(a.row.added_at, 2_000_000);
        assert_eq!(a.row.completed, Completed::At(2_500_000));
        assert_eq!((a.row.downloaded_total, a.row.uploaded_total), (10, 20));
        assert_eq!(a.seed.seed_ms, 30_000);
        assert_eq!(a.row.file_priorities.as_deref(), Some(&[4, 0][..]));
        assert_eq!(a.limits.upload_rate, 1024);
        assert_eq!(a.seed.limits.map(|l| l.ratio), Some(3.0));
        assert_eq!(a.torrent.trackers, [["https://new.example.org/announce"]]);
        assert_eq!(
            private_tracker_hosts(&p),
            ["b.example.org", "new.example.org"]
        );

        // The preview sees the same options.
        let s = summarize(&state, &[], Path::new("/dl"));
        assert!(s[0].details.private);
        assert!(s[0].details.edited_trackers);
        assert!(!s[1].details.edited_trackers);
        assert_eq!(s[0].details.skipped_files, 1);
        assert_eq!(s[0].details.seed_limits, Some(stop_at(3.0)));
    }

    /// Upload slots, first and last pieces first, and super-seeding come over, each unless
    /// left out.
    #[test]
    fn upload_slots_first_last_and_super_seeding_come_over() {
        let mut state = two_torrents();
        state.torrents[0].max_upload_slots = Some(3);
        state.torrents[0].first_last = true;
        state.torrents[0].super_seed = true;
        let p = plan_with(&state, &ImportOptions::default());
        let a = p.torrents.iter().find(|t| t.name == "a").unwrap();
        assert_eq!(a.limits.upload_slots, Some(3));
        assert!(a.files.first_last && a.files.super_seed);
        let b = p.torrents.iter().find(|t| t.name == "b").unwrap();
        assert!(!b.files.first_last && !b.files.super_seed);

        let off = ImportOptions {
            first_last: false,
            super_seed: false,
            torrent_limits: false,
            ..ImportOptions::default()
        };
        let p = plan_with(&state, &off);
        let a = p.torrents.iter().find(|t| t.name == "a").unwrap();
        assert_eq!(a.limits.upload_slots, None);
        assert!(!a.files.first_last && !a.files.super_seed);
    }

    /// Tags come over as tags, a comma in one as a space, unless left out.
    #[test]
    fn tags_come_over() {
        let mut state = two_torrents();
        state.torrents[0].tags = vec!["old".into(), "a, b".into(), "old".into()];
        let p = plan_with(&state, &ImportOptions::default());
        let a = p.torrents.iter().find(|t| t.name == "a").unwrap();
        assert_eq!(a.label.as_deref(), Some("TV"));
        assert_eq!(a.row.tags, ["a b", "old"]);
        assert_eq!(summarize(&state, &[], Path::new("/dl"))[0].tags, a.row.tags);

        let off = ImportOptions {
            tags: false,
            ..ImportOptions::default()
        };
        let p = plan_with(&state, &off);
        assert!(p.torrents.iter().all(|t| t.row.tags.is_empty()));
    }

    /// Deluge's "move completed" becomes a whole-torrent move, and its sequential download
    /// the torrent's file order with every file front to back. A destination outside the
    /// space's storage roots stays behind, and says so.
    #[test]
    fn move_completed_and_sequential_come_over() {
        use apitorrent_types::files::{FileOrder, MoveWhen};
        #[cfg(windows)]
        const DONE: &str = r"C:\srv\done";
        #[cfg(not(windows))]
        const DONE: &str = "/srv/done";
        let mut state = two_torrents();
        state.torrents[0].move_completed = Some(DONE.into());
        state.torrents[0].sequential = true;
        let p = plan_with(&state, &ImportOptions::default());
        let a = p.torrents.iter().find(|t| t.name == "a").unwrap();
        let m = a.files.move_completed.as_ref().expect("carried");
        assert!(m.enabled && m.rules.is_empty());
        assert_eq!((m.to.as_str(), m.when), (DONE, MoveWhen::WholeTorrent));
        assert_eq!(a.files.order, Some(FileOrder::Torrent));
        assert_eq!(a.files.sequential, [(0, 0), (1, 0)]);
        let b = p.torrents.iter().find(|t| t.name == "b").unwrap();
        // Its pieces are unknown, so no default moves its files until it is seen downloading.
        let stays = |files| crate::files::FileOptions {
            stay: vec![(0, files)],
            ..crate::files::FileOptions::default()
        };
        assert_eq!(b.files, stays(2));

        let off = ImportOptions {
            move_completed: false,
            sequential: false,
            ..ImportOptions::default()
        };
        let p = plan_with(&state, &off);
        let a = p.torrents.iter().find(|t| t.name == "a").unwrap();
        assert_eq!(a.files, stays(1), "the other file isn't wanted");

        let present = HashSet::new();
        let roots = ["/srv/t".to_owned()];
        let p = plan(
            &state,
            &Target {
                space: 1,
                slug: "tv",
                roots: &roots,
                download_dir: Path::new("/srv/t"),
                present: &present,
                map: &[],
                paused: false,
                limits_per_torrent: false,
                options: &ImportOptions::default(),
                first_position: 0,
                i2p: false,
            },
        );
        let a = p.torrents.iter().find(|t| t.name == "a").unwrap();
        assert!(a.files.move_completed.is_none());
        assert!(
            a.not_carried
                .iter()
                .any(|n| n.to_string().contains(DONE) && n.to_string().contains("storage roots")),
            "{:?}",
            a.not_carried
        );
    }

    #[test]
    fn options_leave_things_out() {
        let state = two_torrents();
        let o = ImportOptions {
            labels: true,
            tags: false,
            label_renames: vec![apitorrent_types::LabelRename {
                from: "tv".into(),
                to: Some("Shows".into()),
            }],
            queue_order: false,
            added_dates: false,
            totals: false,
            skipped_files: false,
            trackers: false,
            torrent_limits: false,
            seed_limits: false,
            move_completed: false,
            sequential: false,
            first_last: false,
            super_seed: false,
            settings: ImportSettingsPick::default(),
        };
        let p = plan_with(&state, &o);
        assert_eq!(p.torrents[0].name, "b", "in the order they were added");
        let a = &p.torrents[1];
        assert_eq!(a.row.queue_position, 1);
        assert_eq!(a.label.as_deref(), Some("Shows"));
        assert_eq!(a.row.label.as_deref(), Some("Shows"));
        assert!(a.row.added_at > 2_000_000);
        assert_eq!(a.row.completed, Completed::Unknown);
        assert_eq!((a.row.downloaded_total, a.row.uploaded_total), (0, 0));
        assert_eq!(a.seed.seed_ms, 0);
        assert_eq!(a.row.file_priorities.as_deref(), Some(&[4, 4][..]));
        assert_eq!(a.limits, TorrentLimits::default());
        assert_eq!(a.seed.limits, None);
        assert_eq!(a.torrent.trackers, [["https://a.example.org/announce"]]);

        let none = ImportOptions { labels: false, ..o };
        let p = plan_with(&state, &none);
        assert_eq!(p.torrents[1].label, None);
    }

    #[test]
    fn labels_dropped_or_renamed() {
        let o = ImportOptions {
            label_renames: vec![
                apitorrent_types::LabelRename {
                    from: "Junk".into(),
                    to: None,
                },
                apitorrent_types::LabelRename {
                    from: "old".into(),
                    to: Some("  ".into()),
                },
            ],
            ..ImportOptions::default()
        };
        assert_eq!(o.label_for(Some("junk")), None);
        assert_eq!(o.label_for(Some("old")), None);
        assert_eq!(o.label_for(Some("tv")).as_deref(), Some("tv"));
        assert_eq!(o.label_for(None), None);
    }

    #[test]
    fn settings_taken_one_by_one() {
        let d = ClientSettings {
            max_download_rate: Some(100),
            max_upload_rate: Some(200),
            max_connections: Some(50),
            max_active_downloading: Some(3),
            ..ClientSettings::default()
        };
        let mut s = SpaceSettings::default();
        apply_space_settings(
            &mut s,
            &d,
            ImportSettingsPick {
                upload_rate: true,
                ..ImportSettingsPick::default()
            },
        );
        assert_eq!(
            (s.download_rate, s.upload_rate, s.max_connections),
            (0, 200, 0)
        );
        apply_space_settings(&mut s, &d, ImportSettingsPick::all());
        assert_eq!(
            (s.download_rate, s.max_connections, s.max_active_downloads),
            (100, 50, 3)
        );
    }

    #[test]
    fn the_folder_for_completed_torrents_becomes_the_spaces() {
        let (from, root) = if cfg!(windows) {
            (r"C:\old", r"C:\films")
        } else {
            ("/old", "/films")
        };
        let sep = std::path::MAIN_SEPARATOR;
        let map = [(from.to_owned(), root.to_owned())];
        let state = |to: Option<String>| ClientState {
            settings: ClientSettings {
                move_completed: to,
                ..ClientSettings::default()
            },
            ..two_torrents()
        };
        let pick = ImportSettingsPick {
            move_completed: true,
            ..ImportSettingsPick::default()
        };
        let mut s = SpaceSettings {
            storage_roots: vec![root.to_owned()],
            ..SpaceSettings::default()
        };
        let off = MoveCompleted::default();
        let there = state(Some(format!("{from}{sep}done")));
        let take = |s: &mut SpaceSettings, server, state: &ClientState, pick, map: &[_]| {
            apply_space_move(s, "films", server, state, pick, map).map(|t| t.to_string())
        };
        assert_eq!(
            take(&mut s, &off, &there, ImportSettingsPick::default(), &map),
            None
        );
        assert_eq!(s.move_completed, None, "it wasn't picked");
        assert!(
            take(&mut s, &off, &there, pick, &[])
                .is_some_and(|w| w.contains("outside space films's storage roots"))
        );
        assert!(
            take(&mut s, &off, &state(Some("done".into())), pick, &map)
                .is_some_and(|w| w.contains("isn't a full path"))
        );
        assert_eq!(take(&mut s, &off, &state(None), pick, &map), None);
        assert_eq!(s.move_completed, None, "off, and nothing moves files here");

        assert_eq!(take(&mut s, &off, &there, pick, &map), None);
        let own = s.move_completed.clone().unwrap();
        assert_eq!(
            (Path::new(&own.to), own.when, own.active()),
            (
                Path::new(root).join("done").as_path(),
                MoveWhen::WholeTorrent,
                true
            )
        );
        assert_eq!(
            settings_view(ClientKind::Deluge, &there.settings, Some(&map)).move_completed,
            Some(own.to.clone())
        );
        let elsewhere = settings_view(ClientKind::Deluge, &there.settings, None);
        assert_eq!(elsewhere.move_completed, None);
        assert!(!elsewhere.changed.move_completed);

        // Off there is off here, where the server's would move them.
        s.move_completed = None;
        assert_eq!(take(&mut s, &own, &state(None), pick, &map), None);
        assert_eq!(s.move_completed, Some(off));
    }

    #[test]
    fn deluge_encryption_maps_to_the_nearest_policy() {
        use apitorrent_import::ClientEncryption as E;
        use apitorrent_types::EncryptionPolicy as P;
        let e = |in_policy, out_policy, level| E {
            in_policy,
            out_policy,
            level,
        };
        let encryption = |e| (encryption_policy(e), encryption_note(ClientKind::Deluge, e));
        assert_eq!(encryption(E::default()), (P::Enabled, None));
        assert_eq!(encryption(e(0, 0, 1)).0, P::Required);
        assert_eq!(encryption(e(2, 2, 2)), (P::Disabled, None));
        assert_eq!(encryption(e(1, 1, 0)).0, P::PreferPlaintext);
        let (p, note) = encryption(e(1, 0, 2));
        assert_eq!(p, P::Required);
        assert!(note.is_some_and(|n| {
            n.to_string()
                .contains("incoming (enabled) and outgoing (forced)")
        }));
    }

    #[test]
    fn changed_settings_are_the_ones_off_deluges_defaults() {
        let mut d = apitorrent_deluge::default_settings();
        assert!(!changed(ClientKind::Deluge, &d).any());
        d.max_connections = Some(500);
        d.encryption.in_policy = 0;
        d.discovery[2] = false;
        let c = changed(ClientKind::Deluge, &d);
        assert!(c.max_connections && c.encryption && c.discovery);
        assert!(!c.download_rate && !c.queue_slots && !c.seed_limits);
    }

    fn deluge_proxy() -> apitorrent_import::ClientProxy {
        apitorrent_import::ClientProxy {
            kind: apitorrent_import::ClientProxyKind::Socks5,
            hostname: "proxy.example".into(),
            port: 1080,
            username: "me".into(),
            password: "secret".into(),
            proxy_hostnames: true,
            proxy_peer_connections: true,
            proxy_tracker_connections: false,
            force_proxy: false,
        }
    }

    #[test]
    fn the_proxy_comes_over_only_when_ticked() {
        use apitorrent_types::ProxyType;
        let d = ClientSettings {
            proxy: Some(deluge_proxy()),
            ..ClientSettings::default()
        };
        let mut s = crate::settings::defaults(&apitorrent_engine::SessionConfig::default());
        apply_instance_settings(&mut s, &d, ImportSettingsPick::default());
        assert_eq!(s.proxy.kind, ProxyType::None);
        let pick = ImportSettingsPick {
            proxy: true,
            ..ImportSettingsPick::default()
        };
        apply_instance_settings(&mut s, &d, pick);
        assert_eq!(s.proxy.kind, ProxyType::Socks5);
        assert_eq!(
            (
                s.proxy.host.as_str(),
                s.proxy.port,
                s.proxy.username.as_str()
            ),
            ("proxy.example", 1080, "me")
        );
        assert_eq!(s.proxy.password.as_deref(), Some("secret"));
        assert!(s.proxy.proxy_peers && !s.proxy.proxy_trackers && !s.proxy.force);

        // The view never holds the password.
        let view = settings_view(ClientKind::Deluge, &d, None).proxy.unwrap();
        assert_eq!(view.password, None);
        assert!(view.password_set);

        // Deluge without a proxy turns it off here, keeping the rest for later.
        apply_instance_settings(&mut s, &ClientSettings::default(), pick);
        assert_eq!(s.proxy.kind, ProxyType::None);
        assert_eq!(s.proxy.host, "proxy.example");

        // One the settings would refuse is left out, not a failed import.
        let mut bad = deluge_proxy();
        bad.username = "x".repeat(300);
        let d = ClientSettings {
            proxy: Some(bad),
            ..ClientSettings::default()
        };
        apply_instance_settings(&mut s, &d, pick);
        assert_eq!(s.proxy.kind, ProxyType::None);
    }

    #[test]
    fn proxy_in_words() {
        assert_eq!(describe_proxy(None), "none");
        assert_eq!(
            describe_proxy(Some(&deluge_proxy())),
            "SOCKS5 proxy.example:1080 as me (with a password); names and peers through it"
        );
        let forced = apitorrent_import::ClientProxy {
            kind: apitorrent_import::ClientProxyKind::Http,
            username: String::new(),
            password: String::new(),
            proxy_hostnames: false,
            force_proxy: true,
            ..deluge_proxy()
        };
        assert_eq!(
            describe_proxy(Some(&forced)),
            "HTTP proxy.example:1080; peers and trackers through it; forced"
        );
    }
}
