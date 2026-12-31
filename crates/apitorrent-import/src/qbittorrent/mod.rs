//! Reading a qBittorrent installation, to bring its torrents into apitorrent.
//!
//! What qBittorrent keeps:
//!
//! - In its data directory, `BT_backup/<id>.fastresume`: each torrent's libtorrent resume
//!   data (see [`crate::libtorrent`]) with qBittorrent's own options in `qBt-…` keys;
//!   `BT_backup/<id>.torrent`: its metadata, which in current versions is little more than
//!   the info dictionary; and `BT_backup/queue`: the queue's order.
//! - Or, when it is set to use SQLite, all of that in `torrents.db` (see [`database`]).
//! - In its config directory, `qBittorrent.conf` (`.ini` on Windows and macOS): its
//!   settings, and `categories.json`.
//!
//! `<id>` is the v1 info-hash, or the first 20 bytes of the v2 one.
//!
//! Nothing here writes to qBittorrent's files. [`web`] talks to a running qBittorrent, to
//! stop the torrents apitorrent takes over. [`discover`] finds the installations on this
//! machine, and where one keeps its two directories.

mod database;
pub mod discover;
pub mod web;

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use apitorrent_bencode::{DecodeOptions, Dict, Value};
use apitorrent_types::ssl::CertificateFiles;
use apitorrent_types::{ClientKind, SeedLimitAction, SeedLimits};

use crate::files::Files;
use crate::ini::Ini;
use crate::system::Places;
use crate::{
    ClientEncryption, ClientProxy, ClientProxyKind, ClientSettings, ClientState, ClientTorrent,
    Which, libtorrent,
};
pub use discover::Install;

/// A limit that follows the category's, or else the global one.
const FOLLOW: f64 = -2.0;
/// What qBittorrent adds to the names of unfinished files, when it is set to.
const UNFINISHED: &str = ".!qB";

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum Error {
    NotQbittorrent(PathBuf),
    NoTorrents(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Database {
        path: PathBuf,
        source: rusqlite::Error,
    },
}

impl Error {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotQbittorrent(path) => text!(
                "{path} isn't a qBittorrent folder: give the one with qBittorrent.conf (or qBittorrent.ini) or BT_backup in it, or its --profile folder",
                path
            ),
            Self::NoTorrents(path) => text!(
                "{path} has qBittorrent's settings, but its torrents weren't found: give the folder with BT_backup or torrents.db in it",
                path
            ),
            Self::Io { path, source } => text!("couldn't read {path}", path; source),
            Self::Database { path, source } => text!("couldn't read {path}", path; source),
        }
    }
}

apitorrent_text::told!(Error);

/// One torrent as either store keeps it.
#[derive(Debug, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "qBittorrent's own per-torrent switches"
)]
struct Stored {
    id: String,
    /// libtorrent's resume data.
    resume: Vec<u8>,
    /// When it was saved, where that is known.
    saved_at: Option<std::time::SystemTime>,
    /// The `.torrent`; `None` while it is still fetching metadata.
    metadata: Option<Vec<u8>>,
    category: String,
    tags: Vec<String>,
    /// Where it goes when done; `None` when its category decides.
    save_path: Option<String>,
    /// Where it is while unfinished, if not there.
    download_path: Option<String>,
    limits: ShareLimits,
    first_last: bool,
    stopped: bool,
    /// Started outside the queue.
    forced: bool,
    queue: Option<u32>,
    certificate: Option<CertificateFiles>,
}

/// qBittorrent's share limits, of a torrent, of a category or global. A value below zero is
/// no limit, except -2, which follows the next level up.
#[derive(Debug, Clone, PartialEq)]
struct ShareLimits {
    ratio: f64,
    /// Minutes.
    seeding: f64,
    /// Minutes without activity.
    inactive: f64,
    /// `MatchAny`, `MatchAll` or `Default`.
    mode: String,
    /// `Stop`, `Remove`, `RemoveWithContent`, `EnableSuperSeeding` or `Default`.
    action: String,
}

const DEFAULT: &str = "Default";

impl Default for ShareLimits {
    /// Follow the next level up in everything.
    fn default() -> Self {
        Self {
            ratio: FOLLOW,
            seeding: FOLLOW,
            inactive: FOLLOW,
            mode: DEFAULT.to_owned(),
            action: DEFAULT.to_owned(),
        }
    }
}

impl ShareLimits {
    /// With what it leaves to the next level up taken from there.
    fn over(&self, up: &Self) -> Self {
        #[allow(clippy::float_cmp, reason = "a marker, stored as the same number")]
        let number = |own: f64, up: f64| if own == FOLLOW { up } else { own };
        let word = |own: &str, up: &str| if own == DEFAULT { up } else { own }.to_owned();
        Self {
            ratio: number(self.ratio, up.ratio),
            seeding: number(self.seeding, up.seeding),
            inactive: number(self.inactive, up.inactive),
            mode: word(&self.mode, &up.mode),
            action: word(&self.action, &up.action),
        }
    }

    /// As apitorrent's seed limits, and what of them can't come over. Where it can't be
    /// told when to stop, it seeds on: that loses nothing.
    fn carried(&self) -> (Option<SeedLimits>, Vec<Text>) {
        let mut notes = Vec::new();
        let set = [self.ratio, self.seeding, self.inactive]
            .iter()
            .filter(|&&n| n >= 0.0)
            .count();
        if set == 0 {
            return (None, notes);
        }
        if self.mode == "MatchAll" && set > 1 {
            notes.push(text!("seeding until every one of its limits is reached"));
            return (None, notes);
        }
        let action = match self.action.as_str() {
            "Remove" => SeedLimitAction::Remove,
            "RemoveWithContent" => SeedLimitAction::RemoveWithData,
            "EnableSuperSeeding" => {
                notes.push(text!("super-seeding from its share limit on"));
                return (None, notes);
            }
            _ => SeedLimitAction::Pause,
        };
        if self.inactive >= 0.0 {
            notes.push(text!(
                "stop after {inactive} minutes without activity",
                inactive = self.inactive
            ));
        }
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to a whole number of minutes in range"
        )]
        let mut minutes = self.seeding.clamp(0.0, f64::from(u32::MAX)) as u32;
        // A limit of zero stops it as soon as it is done. Zero is no limit here; a minute is
        // the nearest there is.
        if self.ratio == 0.0 || self.seeding == 0.0 {
            minutes = 1;
        }
        let limits = SeedLimits {
            ratio: self.ratio.max(0.0),
            seed_minutes: minutes,
            idle_minutes: 0,
            action,
        };
        (limits.active().then_some(limits), notes)
    }
}

/// Where a category keeps unfinished downloads.
#[derive(Debug, Default)]
enum Unfinished {
    /// As its parent category, or else the settings, say; or with the finished ones.
    #[default]
    NotSaid,
    /// In this folder; an empty path is one named after the category.
    In(String),
}

/// A category's options (`categories.json`).
#[derive(Debug, Default)]
struct Category {
    save_path: String,
    unfinished: Unfinished,
    limits: ShareLimits,
}

/// What decides where a torrent goes when its category manages it.
struct Folders {
    save_path: Option<String>,
    categories: BTreeMap<String, Category>,
}

impl Folders {
    /// Where finished downloads of a category go.
    fn save_path(&self, category: &str) -> Option<String> {
        let base = self.save_path.clone();
        if category.is_empty() {
            return base;
        }
        let own = self.categories.get(category).map(|c| c.save_path.as_str());
        match own.filter(|p| !p.is_empty()) {
            Some(p) if is_absolute(p) => Some(p.to_owned()),
            Some(p) => Some(join(&base?, p)),
            None => {
                let (parent, name) = category.rsplit_once('/').unwrap_or(("", category));
                Some(join(&self.save_path(parent)?, &valid_file_name(name)))
            }
        }
    }

    /// A category's share limits, with its parents' and the global ones where it leaves
    /// them to those.
    fn limits(&self, category: &str, global: &ShareLimits) -> ShareLimits {
        if category.is_empty() {
            return global.clone();
        }
        let parent = category.rsplit_once('/').map_or("", |(p, _)| p);
        let up = self.limits(parent, global);
        match self.categories.get(category) {
            Some(c) => c.limits.over(&up),
            None => up,
        }
    }
}

/// qBittorrent's settings as it starts with, for telling which were changed.
#[must_use]
pub fn default_settings() -> ClientSettings {
    settings_from(&Ini::default(), Path::new("")).0
}

/// Read a qBittorrent installation, from any folder of its (see [`Install::locate`]).
pub fn load(dir: &Path) -> Result<ClientState, Error> {
    load_some(dir, Which::All)
}

/// [`load`], with only some of its torrents.
///
/// # Errors
///
/// As [`load`].
pub fn load_some(dir: &Path, which: Which<'_>) -> Result<ClientState, Error> {
    load_on(&discover::places(), dir, which)
}

/// [`load_some`], on the machine that `places` are on.
///
/// # Errors
///
/// As [`load`].
pub fn load_on(places: &Places, dir: &Path, which: Which<'_>) -> Result<ClientState, Error> {
    let install = Install::locate(&places.files, dir)
        .ok_or_else(|| Error::NotQbittorrent(dir.to_path_buf()))?;
    let data = install
        .data
        .as_deref()
        .ok_or_else(|| Error::NoTorrents(dir.to_path_buf()))?;
    let mut out = ClientState::new(ClientKind::Qbittorrent);
    let ini = match install.settings() {
        Ok(ini) => ini,
        Err(e) => {
            out.warnings.push(
                text!("qBittorrent's settings couldn't be read, so its own settings and limits are \
                 taken as its defaults"; e),
            );
            Ini::default()
        }
    };
    let (settings, global, notes) = settings_from(&ini, &install.base);
    out.settings = settings;
    out.label_options = notes;

    let folders = Folders {
        save_path: out.settings.download_location.clone(),
        categories: match install.categories() {
            Ok(c) => c,
            Err(e) => {
                out.warnings
                    .push(text!("couldn't read {path}", path = "categories.json"; e));
                BTreeMap::new()
            }
        },
    };
    for (name, c) in &folders.categories {
        for note in category_notes(c, &global) {
            out.label_options
                .push(text!("category {name}: {note}", name, note));
        }
    }

    let stored = if install.uses_database(&ini) {
        let path = data.join("torrents.db");
        database::read(&install.files, &path).map_err(|e| match e {
            database::ReadError::Io(source) => Error::Io { path, source },
            database::ReadError::Database(source) => Error::Database { path, source },
        })?
    } else {
        read_backup(
            &install.files,
            &data.join("BT_backup"),
            which,
            &mut out.warnings,
        )?
    };
    let queued = ini.flag("BitTorrent/Session/QueueingSystemEnabled") == Some(true);
    for s in stored {
        if !which.has(&s.id) {
            continue;
        }
        let id = s.id.clone();
        match torrent(s, &install.base, &folders, &global, queued) {
            Ok(t) => out.torrents.push(t),
            Err(e) => out.warnings.push(text!("{id}", id; e)),
        }
    }
    // The queue's order first; torrents outside it (seeds) after, oldest first.
    out.torrents.sort_by_key(|t| {
        (
            t.queue.is_none(),
            t.queue.unwrap_or(0),
            t.added_at.unwrap_or(0),
            t.id.clone(),
        )
    });
    Ok(out)
}

/// Whether the installation's own files have each of these torrents, and have it stopped:
/// what it saved last, which it does as soon as one is stopped or started. Ids it doesn't
/// have aren't in the answer.
pub fn saved_states(install: &Install, ids: &[String]) -> Result<HashMap<String, bool>, Error> {
    let Some(data) = install.data.as_deref() else {
        return Ok(HashMap::new());
    };
    let ini = install.settings().unwrap_or_default();
    if install.uses_database(&ini) {
        let path = data.join("torrents.db");
        let wanted: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
        let stored = database::read(&install.files, &path).map_err(|e| match e {
            database::ReadError::Io(source) => Error::Io { path, source },
            database::ReadError::Database(source) => Error::Database { path, source },
        })?;
        return Ok(stored
            .into_iter()
            .filter(|s| wanted.contains(s.id.as_str()))
            .map(|s| (s.id, s.stopped))
            .collect());
    }
    let mut out = HashMap::new();
    for id in ids.iter().filter(|id| is_id(id)) {
        let path = data.join("BT_backup").join(format!("{id}.fastresume"));
        let bytes = match install.files.read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => return Err(Error::Io { path, source }),
        };
        // One that can't be parsed isn't known to be stopped.
        let stopped = apitorrent_bencode::decode_with(&bytes, &DecodeOptions::lenient())
            .ok()
            .and_then(|v| v.as_dict().map(stopped))
            .unwrap_or(false);
        out.insert(id.clone(), stopped);
    }
    Ok(out)
}

/// Stopped by the user: `paused` and `auto_managed` together is only waiting in the queue.
fn stopped(d: &Dict<'_>) -> bool {
    libtorrent::flag(d, b"paused") && !libtorrent::flag(d, b"auto_managed")
}

fn is_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The torrents in a `BT_backup` directory.
fn read_backup(
    files: &Files,
    dir: &Path,
    which: Which<'_>,
    warnings: &mut Vec<Text>,
) -> Result<Vec<Stored>, Error> {
    let entries = files.read_dir(dir).map_err(|source| Error::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut ids: Vec<String> = entries
        .iter()
        .filter_map(|e| e.name.strip_suffix(".fastresume").map(str::to_owned))
        .filter(|id| is_id(id) && which.has(&id.to_ascii_lowercase()))
        .collect();
    ids.sort();
    let queue: HashMap<String, u32> = files
        .read_to_string(&dir.join("queue"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| is_id(l))
        .zip(0..)
        .map(|(id, n)| (id.to_ascii_lowercase(), n))
        .collect();
    let mut out = Vec::new();
    for id in ids {
        let path = dir.join(format!("{id}.fastresume"));
        let saved_at = files.written_at(&path);
        let resume = files.read(&path);
        let torrent = files.read(&dir.join(format!("{id}.torrent")));
        let resume = match resume {
            Ok(b) => b,
            Err(e) => {
                warnings.push(text!("{id}.fastresume", id; e));
                continue;
            }
        };
        let metadata = match torrent {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                warnings.push(text!("{id}.torrent", id; e));
                continue;
            }
        };
        match from_fastresume(&id, resume, metadata) {
            Ok(mut s) => {
                s.queue = queue.get(&s.id).copied();
                s.saved_at = saved_at;
                out.push(s);
            }
            Err(e) => warnings.push(text!("{id}.fastresume", id; e)),
        }
    }
    Ok(out)
}

/// qBittorrent's options from the `qBt-…` keys.
fn from_fastresume(id: &str, resume: Vec<u8>, metadata: Option<Vec<u8>>) -> Result<Stored, Text> {
    let v =
        apitorrent_bencode::decode_with(&resume, &DecodeOptions::lenient()).map_err(Text::raw)?;
    let d = v.as_dict().ok_or_else(|| text!("not a dictionary"))?;
    let text = |key: &[u8]| d.get_str(key).unwrap_or_default().to_owned();
    let filled = |key: &[u8]| d.get_str(key).filter(|s| !s.is_empty()).map(str::to_owned);
    let minutes = |key: &[u8]| d.get_int(key).map_or(FOLLOW, to_f64);
    let word = |key: &[u8]| filled(key).unwrap_or_else(|| DEFAULT.to_owned());
    let save_path = filled(b"qBt-savePath");
    let out = Stored {
        id: id.to_ascii_lowercase(),
        category: text(b"qBt-category"),
        tags: d
            .get_list(b"qBt-tags")
            .map(|l| {
                l.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        download_path: filled(b"qBt-downloadPath").filter(|_| save_path.is_some()),
        save_path,
        limits: ShareLimits {
            // A number of thousandths; older versions wrote the ratio itself, as text.
            ratio: match d.get(b"qBt-ratioLimit") {
                Some(Value::Int(n)) => to_f64(*n) / 1000.0,
                Some(v) => v.as_str().and_then(|s| s.parse().ok()).unwrap_or(FOLLOW),
                None => FOLLOW,
            },
            seeding: minutes(b"qBt-seedingTimeLimit"),
            inactive: minutes(b"qBt-inactiveSeedingTimeLimit"),
            mode: word(b"qBt-shareLimitsMode"),
            action: word(b"qBt-shareLimitAction"),
        },
        first_last: libtorrent::flag(d, b"qBt-firstLastPiecePriority"),
        stopped: stopped(d),
        forced: !libtorrent::flag(d, b"paused") && !libtorrent::flag(d, b"auto_managed"),
        queue: None,
        certificate: certificate(
            filled(b"qBt-sslCertificate"),
            filled(b"qBt-sslPrivateKey"),
            filled(b"qBt-sslDhParams"),
        ),
        metadata,
        resume: Vec::new(),
        saved_at: None,
    };
    Ok(Stored { resume, ..out })
}

#[allow(
    clippy::cast_precision_loss,
    reason = "minutes and thousandths of a ratio: far below 2^52"
)]
fn to_f64(n: i64) -> f64 {
    n as f64
}

/// A stored torrent in the neutral form.
fn torrent(
    s: Stored,
    base: &Path,
    folders: &Folders,
    global: &ShareLimits,
    queued: bool,
) -> Result<ClientTorrent, Text> {
    let resume = apitorrent_bencode::decode_with(&s.resume, &DecodeOptions::lenient())
        .map_err(|e| text!("its resume data can\'t be read"; e))?;
    let d = resume
        .as_dict()
        .ok_or_else(|| text!("its resume data isn\'t a dictionary"))?;
    let whole = match &s.metadata {
        Some(m) if !m.is_empty() => Some(
            libtorrent::complete_torrent(m, d)
                .ok_or_else(|| text!("its .torrent file can't be read"))?,
        ),
        _ => None,
    };
    let magnet = match &whole {
        Some(_) => None,
        None => Some(magnet(d).ok_or_else(|| text!("it has neither metadata nor an info-hash"))?),
    };
    let mut t = ClientTorrent::new(s.id, whole.unwrap_or_default());
    libtorrent::apply(&mut t, d);
    libtorrent::apply_options(&mut t, d);
    t.magnet = magnet;
    t.saved_at = s.saved_at;
    t.paused = s.stopped;
    t.queue = s.queue;
    t.label = Some(s.category.clone()).filter(|c| !c.is_empty());
    t.first_last = s.first_last;
    // What its own seeding limit counts.
    if let Some(n) = d
        .get_int(b"finished_time")
        .and_then(|n| u64::try_from(n).ok())
    {
        t.seeding_secs = n;
    }
    t.save_path = t.save_path.map(|p| from_portable(&p, base));

    // An unfinished torrent may be somewhere else than where it goes.
    let to = match &s.save_path {
        Some(p) => Some(from_portable(p, base)),
        None => folders.save_path(&s.category),
    };
    if !t.complete()
        && let (Some(to), Some(at)) = (&to, &t.save_path)
        && !same_path(to, at)
        && (s.download_path.is_some() || s.save_path.is_none())
    {
        t.move_completed = Some(to.clone());
    }

    let up = folders.limits(&s.category, global);
    let effective = s.limits.over(&up);
    let (limits, notes) = effective.carried();
    t.seed_limits = limits;
    // What the global limits can't carry is told once, for them.
    if effective != *global {
        t.not_carried.extend(notes);
    }
    t.tags.clone_from(&s.tags);
    if s.forced && queued {
        t.not_carried.push(text!(
            "started outside the queue (apitorrent's queue manages every torrent)"
        ));
    }
    t.unfinished_ending = t
        .renamed
        .values()
        .any(|n| n.ends_with(UNFINISHED))
        .then(|| UNFINISHED.to_owned());
    t.certificate = s.certificate;
    Ok(t)
}

/// What an SSL torrent's peers are shown, if it is all there.
fn certificate(
    certificate: Option<String>,
    key: Option<String>,
    dh_params: Option<String>,
) -> Option<CertificateFiles> {
    Some(CertificateFiles {
        certificate: certificate?,
        private_key: Some(key?),
        dh_params,
    })
}

/// The magnet link of a torrent that has no metadata yet.
fn magnet(d: &Dict<'_>) -> Option<String> {
    use std::fmt::Write as _;
    let hash = |key: &[u8], len: usize| {
        d.get_bytes(key)
            .filter(|h| h.len() == len && h.iter().any(|&b| b != 0))
            .map(hex::encode)
    };
    let mut xt = Vec::new();
    if let Some(v1) = hash(b"info-hash", 20) {
        xt.push(format!("xt=urn:btih:{v1}"));
    }
    if let Some(v2) = hash(b"info-hash2", 32) {
        // A SHA-256 multihash: its code and length come first.
        xt.push(format!("xt=urn:btmh:1220{v2}"));
    }
    if xt.is_empty() {
        // Old versions keep the link itself instead.
        return d
            .get_str(b"qBt-magnetUri")
            .filter(|m| !m.is_empty())
            .map(str::to_owned);
    }
    let enc = |s: &str| {
        percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
    };
    let mut out = format!("magnet:?{}", xt.join("&"));
    let name = [&b"qBt-name"[..], b"name"]
        .iter()
        .find_map(|k| d.get_str(k).filter(|n| !n.is_empty()));
    if let Some(name) = name {
        let _ = write!(out, "&dn={}", enc(name));
    }
    let urls = |key: &[u8]| -> Vec<String> {
        d.get_list(key)
            .into_iter()
            .flat_map(|l| l.iter())
            .flat_map(|v| match v {
                Value::List(tier) => tier.iter().filter_map(Value::as_str).collect(),
                other => other.as_str().into_iter().collect::<Vec<_>>(),
            })
            .map(str::to_owned)
            .collect()
    };
    for url in urls(b"trackers") {
        let _ = write!(out, "&tr={}", enc(&url));
    }
    for url in urls(b"url-list") {
        let _ = write!(out, "&ws={}", enc(&url));
    }
    Some(out)
}

/// A path as qBittorrent saved it: one that isn't absolute is under its profile folder.
fn from_portable(path: &str, base: &Path) -> String {
    if path.is_empty() || is_absolute(path) {
        path.to_owned()
    } else {
        base.join(path).to_string_lossy().into_owned()
    }
}

/// Absolute on the machine qBittorrent ran on, which may not be this one's kind.
fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with(['/', '\\'])
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

fn join(base: &str, rest: &str) -> String {
    format!("{}/{rest}", base.trim_end_matches(['/', '\\']))
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| {
        let p = p.replace('\\', "/");
        let p = p.trim_end_matches('/').to_owned();
        // A drive letter: Windows, where case doesn't matter.
        if p.as_bytes().get(1) == Some(&b':') {
            p.to_lowercase()
        } else {
            p
        }
    };
    norm(a) == norm(b)
}

/// A category's name as the folder qBittorrent makes for it.
fn valid_file_name(name: &str) -> String {
    let reserved = |c: char| {
        c.is_control()
            || c == '/'
            || (cfg!(windows) && matches!(c, '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    };
    let name = name.trim();
    if matches!(name, "" | "." | "..") {
        return " ".to_owned();
    }
    let mut out = String::new();
    for c in name.chars() {
        if !reserved(c) {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

/// What of a category's options apitorrent keeps somewhere else, or not at all.
fn category_notes(c: &Category, global: &ShareLimits) -> Vec<Text> {
    let mut out = Vec::new();
    if !c.save_path.is_empty() {
        out.push(text!(
            "saves in {path} (set it on a group in apitorrent's settings)",
            path = c.save_path
        ));
    }
    if let Unfinished::In(p) = &c.unfinished {
        out.push(if p.is_empty() {
            text!("keeps unfinished downloads in a folder of their own")
        } else {
            text!("keeps unfinished downloads in {path}", path = p)
        });
    }
    if c.limits.over(global) != *global {
        out.push(
            text!("its own share limits (each of its torrents gets them; set them on a group for new ones)"),
        );
    }
    out
}

/// qBittorrent's settings, its global share limits, and what of them can't come over.
fn settings_from(ini: &Ini, base: &Path) -> (ClientSettings, ShareLimits, Vec<Text>) {
    let key = |name: &str| format!("BitTorrent/Session/{name}");
    let on = |name: &str, default: bool| ini.flag(&key(name)).unwrap_or(default);
    let count =
        |name: &str, default: i64| libtorrent::count_limit(ini.int(&key(name)).unwrap_or(default));
    // Kept in KiB/s; 0 is no limit.
    let rate = |name: &str| {
        ini.int(&key(name))
            .and_then(|n| u64::try_from(n).ok())
            .filter(|&n| n > 0)
            .map(|n| n.saturating_mul(1024))
    };
    let queueing = on("QueueingSystemEnabled", false);
    let slots = |name: &str, default: i64| queueing.then(|| count(name, default)).flatten();
    let global = ShareLimits {
        ratio: ini.number(&key("GlobalMaxRatio")).unwrap_or(-1.0),
        seeding: ini.number(&key("GlobalMaxSeedingMinutes")).unwrap_or(-1.0),
        inactive: ini
            .number(&key("GlobalMaxInactiveSeedingMinutes"))
            .unwrap_or(-1.0),
        mode: ini
            .filled(&key("ShareLimitsMode"))
            .unwrap_or_else(|| "MatchAny".to_owned()),
        action: ini.filled(&key("ShareLimitAction")).unwrap_or_else(|| {
            // Before 5.0, a number.
            match ini.int(&key("MaxRatioAction")) {
                Some(1) => "Remove",
                Some(2) => "EnableSuperSeeding",
                Some(3) => "RemoveWithContent",
                _ => "Stop",
            }
            .to_owned()
        }),
    };
    let (seed_limits, mut notes) = global.carried();
    let forwarding = ini.flag("Network/PortForwardingEnabled").unwrap_or(true);
    let encryption = match ini.int(&key("Encryption")).unwrap_or(0) {
        0 => 1,
        1 => 0,
        _ => 2,
    };
    let (proxy, proxy_note) = proxy_from(ini);
    notes.extend(proxy_note);

    let alternative = |name: &str| match ini.int(&key(name)).unwrap_or(10) {
        n if n > 0 => text!("{n} KiB/s", n),
        _ => text!("no limit"),
    };
    if on("BandwidthSchedulerEnabled", false) || on("UseAlternativeGlobalSpeedLimit", false) {
        notes.push(text!(
            "its alternative rates ({down} down, {up} up) and their schedule",
            down = alternative("AlternativeGlobalDLSpeedLimit"),
            up = alternative("AlternativeGlobalUPSpeedLimit")
        ));
    }
    if let Some(name) = ini
        .filled(&key("InterfaceName"))
        .or_else(|| ini.filled(&key("Interface")))
    {
        notes.push(text!(
            "using only the network interface {name} (pick it in Settings → Network)",
            name
        ));
    }
    if let Some(address) = ini.filled(&key("InterfaceAddress")) {
        notes.push(text!("using only the address {address}", address));
    }
    if on("AnonymousModeEnabled", false) {
        notes.push(text!("anonymous mode"));
    }
    if on("IPFilteringEnabled", false) {
        notes.push(text!("its IP filter"));
    }
    for (name, what) in [
        (
            "AutoRun/enabled",
            text!("a program it runs when a torrent finishes"),
        ),
        (
            "AutoRun/OnTorrentAdded/Enabled",
            text!("a program it runs when a torrent is added"),
        ),
        (
            "RSS/AutoDownloader/EnableProcessing",
            text!("its RSS rules"),
        ),
    ] {
        if ini.flag(name) == Some(true) {
            notes.push(what);
        }
    }

    let settings = ClientSettings {
        download_location: ini
            .filled(&key("DefaultSavePath"))
            .or_else(|| ini.filled("Preferences/Downloads/SavePath"))
            .map(|p| from_portable(&p, base)),
        max_download_rate: rate("GlobalDLSpeedLimit"),
        max_upload_rate: rate("GlobalUPSpeedLimit"),
        max_connections: count("MaxConnections", 500),
        max_active_downloading: slots("MaxActiveDownloads", 3),
        max_active_seeding: slots("MaxActiveUploads", 3),
        max_active_limit: slots("MaxActiveTorrents", 5),
        dont_count_slow: queueing && on("IgnoreSlowTorrentsForQueueing", false),
        seed_limits,
        encryption: ClientEncryption {
            in_policy: encryption,
            out_policy: encryption,
            // It allows only encrypted streams to count as encrypted.
            level: 1,
        },
        discovery: [
            on("DHTEnabled", true),
            on("LSDEnabled", true),
            forwarding,
            forwarding,
        ],
        proxy,
        // It has a folder for unfinished files instead.
        move_completed: None,
    };
    (settings, global, notes)
}

/// qBittorrent's proxy when its torrents use it, or a note when it can't come over.
fn proxy_from(ini: &Ini) -> (Option<ClientProxy>, Option<Text>) {
    let text = |name: &str| {
        ini.text(&format!("Network/Proxy/{name}"))
            .unwrap_or_default()
    };
    let on = |name: &str| ini.flag(&format!("Network/Proxy/{name}"));
    // Older versions had the password in the type (`SOCKS5_PW`), and no choice of what it is
    // for.
    let (kind, auth) = match text("Type").as_str() {
        "SOCKS4" | "5" => (ClientProxyKind::Socks4, false),
        "SOCKS5" | "2" => (ClientProxyKind::Socks5, on("AuthEnabled") == Some(true)),
        "SOCKS5_PW" | "4" => (ClientProxyKind::Socks5, true),
        "HTTP" | "1" => (ClientProxyKind::Http, on("AuthEnabled") == Some(true)),
        "HTTP_PW" | "3" => (ClientProxyKind::Http, true),
        _ => return (None, None),
    };
    if on("Profiles/BitTorrent") == Some(false) {
        return (None, None);
    }
    let hostname = text("IP").trim().to_owned();
    let port = ini
        .int("Network/Proxy/Port")
        .map_or(Some(8080), |n| u16::try_from(n).ok())
        .filter(|&p| p != 0);
    let Some(port) = port.filter(|_| !hostname.is_empty()) else {
        return (None, Some(text!("the proxy (no host or port set)")));
    };
    let session = |name: &str| ini.flag(&format!("BitTorrent/Session/{name}"));
    let secret = |name: &str| if auth { text(name) } else { String::new() };
    (
        Some(ClientProxy {
            kind,
            hostname,
            port,
            username: secret("Username"),
            password: secret("Password"),
            proxy_hostnames: on("HostnameLookupEnabled")
                .or_else(|| session("ProxyHostnameLookup"))
                .unwrap_or(true),
            proxy_peer_connections: session("ProxyPeerConnections") == Some(true),
            proxy_tracker_connections: true,
            force_proxy: false,
        }),
        None,
    )
}

#[cfg(test)]
mod tests;
