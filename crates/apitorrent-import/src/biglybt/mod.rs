//! Reading a BiglyBT or Vuze installation, to bring its torrents into apitorrent. BiglyBT
//! continues Vuze's code, and keeps the same files with more in them.
//!
//! What it keeps in its folder, all of it bencoded, with a `.bak` beside each file for when
//! that is cut short:
//!
//! - `downloads.config`: the list of downloads, with where each is and whether it runs.
//! - `active/<HASH>.dat`: each download's `.torrent` with its state added: which pieces it
//!   has, its trackers as they are now, its category, and its own options.
//! - `tag.config`, `categories.config`: which downloads have a tag, and the options of tags
//!   and categories.
//! - `dlarchive.config`, `dlarchive/`: the same two for archived downloads.
//! - `biglybt.config` (`azureus.config`): its settings (see [`settings`]), and the magnet
//!   links it still fetches the metadata of.
//!
//! Nothing here writes to its files.

pub mod discover;
mod files;
pub mod settings;
mod tags;

use apitorrent_text::{Text, text};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use apitorrent_bencode::{DecodeOptions, Dict, List, Value};
use apitorrent_metainfo::{InfoHashes, Magnet, Sha1Hash, Torrent};
use apitorrent_types::ClientKind;

use crate::files::Files;
use crate::system::Places;
use crate::{ClientSettings, ClientState, ClientTorrent, Which};
pub use discover::{Biglybt, Install, Vuze};
use settings::Settings;
use tags::Tags;

const DOWNLOADS: &str = "downloads.config";
const ARCHIVED: &str = "dlarchive.config";
const MAGNETS: &[u8] = b"MagnetPlugin.active.magnets";

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum Error {
    NotIts {
        kind: ClientKind,
        dir: PathBuf,
    },
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Format {
        path: PathBuf,
        why: Text,
    },
}

impl Error {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotIts { kind, dir } => text!(
                "{dir} isn't a {kind} folder: give the one with {file} in it",
                dir,
                kind,
                file = DOWNLOADS
            ),
            Self::Io { path, source } => text!("couldn't read {path}", path; source),
            Self::Format { path, why } => text!("couldn't read {path}", path; why),
        }
    }
}

apitorrent_text::told!(Error);

/// Its settings as it starts with, for telling which were changed.
#[must_use]
pub fn default_settings() -> ClientSettings {
    Settings::default().neutral()
}

/// Read everything in `dir` that apitorrent can use.
///
/// # Errors
///
/// `dir` isn't one, or its list of downloads can't be read.
pub fn load(kind: ClientKind, dir: &Path) -> Result<ClientState, Error> {
    load_some(kind, dir, Which::All)
}

/// [`load`], with only some of its torrents.
///
/// # Errors
///
/// As [`load`].
pub fn load_some(kind: ClientKind, dir: &Path, which: Which<'_>) -> Result<ClientState, Error> {
    load_on(kind, &discover::places(kind), dir, which)
}

/// [`load_some`], on the machine that `places` are on.
///
/// # Errors
///
/// As [`load`].
pub fn load_on(
    kind: ClientKind,
    places: &Places,
    dir: &Path,
    which: Which<'_>,
) -> Result<ClientState, Error> {
    let install = Install::locate(kind, &places.files, dir).ok_or_else(|| Error::NotIts {
        kind,
        dir: dir.to_path_buf(),
    })?;
    let mut out = ClientState::new(kind);
    let settings = Settings::read(&install).unwrap_or_else(|e| {
        out.warnings
            .push(text!("{kind}'s own settings and limits are taken as its defaults", kind; e));
        Settings::default()
    });
    out.settings = settings.neutral();
    out.label_options = settings.notes();
    let tags = Tags::read(&install).unwrap_or_else(|e| {
        out.warnings
            .push(text!("its tags and categories are left out"; e));
        Tags::default()
    });
    out.label_options.extend(tags.notes());

    let reader = Reader {
        kind,
        install: &install,
        settings: &settings,
        tags: &tags,
    };
    reader.magnets(&mut out, which);
    let mut its_own = 0u32;
    let bytes = read_list(&install)?;
    let root = list_of(&install, DOWNLOADS, &bytes)?;
    for item in entries(&root) {
        reader.add(&mut out, which, item, "active", None, &mut its_own);
    }
    match read(&install.files, &install.dir, ARCHIVED) {
        Ok(None) => {}
        Ok(Some(bytes)) => {
            let root = list_of(&install, ARCHIVED, &bytes)?;
            for stub in stubs(&root) {
                if let Some(item) = stub.get_dict(b"gm") {
                    reader.add(&mut out, which, item, "dlarchive", Some(stub), &mut its_own);
                }
            }
        }
        Err(e) => out
            .warnings
            .push(text!("its archived downloads are left out"; e)),
    }
    if its_own > 0 {
        out.warnings.push(text!(
            "{count, plural, one {# of {kind}'s own downloads (updates, for example) is} other {# of {kind}'s own downloads (updates, for example) are}} left out", count = its_own, kind        ));
    }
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

/// The ids of everything it lists: downloads, archived ones, and magnet links.
///
/// # Errors
///
/// A list can't be read.
pub(crate) fn listed(install: &Install) -> Result<HashSet<String>, Error> {
    let bytes = read_list(install)?;
    let root = list_of(install, DOWNLOADS, &bytes)?;
    let mut ids: HashSet<String> = entries(&root).filter_map(id_of).collect();
    if let Some(bytes) = read(&install.files, &install.dir, ARCHIVED)? {
        let root = list_of(install, ARCHIVED, &bytes)?;
        ids.extend(stubs(&root).filter_map(|s| s.get_bytes(b"hash").map(hex::encode)));
    }
    if let Some(bytes) = read(&install.files, &install.dir, install.settings_file())? {
        let root = list_of(install, install.settings_file(), &bytes)?;
        ids.extend(magnets(&root).filter_map(|m| m.get_bytes(b"hash").map(hex::encode)));
    }
    Ok(ids)
}

/// A file of its, or its `.bak` when that isn't there or is cut short. `None` when neither
/// is there.
fn read(files: &Files, dir: &Path, name: &str) -> Result<Option<Vec<u8>>, Error> {
    let mut failed = None;
    for name in [name.to_owned(), format!("{name}.bak")] {
        let path = dir.join(name);
        let e = match files.read(&path) {
            Ok(bytes) => match dictionary(&bytes) {
                Ok(_) => return Ok(Some(bytes)),
                Err(why) => Error::Format { path, why },
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(source) => Error::Io { path, source },
        };
        failed.get_or_insert(e);
    }
    failed.map_or(Ok(None), Err)
}

fn dictionary(bytes: &[u8]) -> Result<Dict<'_>, Text> {
    match apitorrent_bencode::decode_with(bytes, &DecodeOptions::lenient()) {
        Ok(Value::Dict(d)) => Ok(d),
        Ok(_) => Err(text!("it isn't a dictionary")),
        Err(e) => Err(Text::raw(e)),
    }
}

fn read_list(install: &Install) -> Result<Vec<u8>, Error> {
    // Without one it was never used for a torrent.
    Ok(read(&install.files, &install.dir, DOWNLOADS)?.unwrap_or_else(|| b"de".to_vec()))
}

fn list_of<'a>(install: &Install, name: &str, bytes: &'a [u8]) -> Result<Dict<'a>, Error> {
    dictionary(bytes).map_err(|why| Error::Format {
        path: install.dir.join(name),
        why,
    })
}

fn dicts<'d, 'a>(root: &'d Dict<'a>, key: &[u8]) -> impl Iterator<Item = &'d Dict<'a>> {
    root.get_list(key)
        .into_iter()
        .flat_map(List::iter)
        .filter_map(Value::as_dict)
}

fn entries<'d, 'a>(root: &'d Dict<'a>) -> impl Iterator<Item = &'d Dict<'a>> {
    dicts(root, b"downloads")
}

fn stubs<'d, 'a>(root: &'d Dict<'a>) -> impl Iterator<Item = &'d Dict<'a>> {
    dicts(root, b"stubs")
}

/// The magnet links in its settings that it still fetches the metadata of.
fn magnets<'d, 'a>(root: &'d Dict<'a>) -> impl Iterator<Item = &'d Dict<'a>> {
    root.get_dict(MAGNETS)
        .into_iter()
        .flat_map(Dict::iter)
        .filter_map(|(_, v)| v.as_dict())
}

fn id_of(item: &Dict<'_>) -> Option<String> {
    item.get_bytes(b"torrent_hash").map(hex::encode)
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}

/// Text that isn't empty.
fn text(d: &Dict<'_>, key: &[u8]) -> Option<String> {
    d.get_bytes(key).map(lossy).filter(|t| !t.is_empty())
}

/// The texts in a list.
fn texts(d: &Dict<'_>, key: &[u8]) -> Option<Vec<String>> {
    Some(
        d.get_list(key)?
            .iter()
            .filter_map(Value::as_bytes)
            .map(lossy)
            .collect(),
    )
}

/// A number, 0 when it isn't there.
fn int(d: Option<&Dict<'_>>, key: &[u8]) -> i64 {
    d.and_then(|d| d.get_int(key)).unwrap_or(0)
}

/// Its times are in milliseconds.
fn seconds(ms: i64) -> Option<i64> {
    Some(ms / 1000).filter(|&s| s > 0)
}

/// Flags of a download.
mod flag {
    pub const NO_MOVE: i64 = 0x4;
    pub const MOVED: i64 = 0x8;
    /// One of the client's own.
    pub const LOW_NOISE: i64 = 0x10;
    pub const NO_IP_FILTER: i64 = 0x100;
    /// Stands in for a magnet link while its metadata is fetched.
    pub const METADATA: i64 = 0x200;
    pub const SEQUENTIAL: i64 = 0x2000;
}

/// `STATE_STOPPED`, and `STATE_ERROR`.
pub(crate) const STOPPED: [i64; 2] = [70, 100];

/// What it takes to read one download.
struct Reader<'r> {
    kind: ClientKind,
    install: &'r Install,
    settings: &'r Settings,
    tags: &'r Tags,
}

/// One download's own options, from its `.dat`.
struct Own<'d, 'a> {
    attributes: Option<&'d Dict<'a>>,
    parameters: Option<&'d Dict<'a>>,
    flags: i64,
}

impl<'d, 'a> Own<'d, 'a> {
    fn new(state: Option<&'d Dict<'a>>) -> Self {
        let attributes = state.and_then(|s| s.get_dict(b"attributes"));
        Self {
            attributes,
            parameters: attributes.and_then(|a| a.get_dict(b"parameters")),
            flags: int(attributes, b"flags"),
        }
    }

    fn has(&self, flag: i64) -> bool {
        self.flags & flag != 0
    }

    fn text(&self, key: &[u8]) -> Option<String> {
        text(self.attributes?, key)
    }

    fn texts(&self, key: &[u8]) -> Option<Vec<String>> {
        texts(self.attributes?, key)
    }

    fn parameter(&self, key: &[u8]) -> i64 {
        int(self.parameters, key)
    }
}

impl Reader<'_> {
    /// Add one entry of a list, or say why it can't be.
    fn add(
        &self,
        out: &mut ClientState,
        which: Which<'_>,
        item: &Dict<'_>,
        folder: &str,
        stub: Option<&Dict<'_>>,
        its_own: &mut u32,
    ) {
        let id = id_of(item).or_else(|| stub?.get_bytes(b"hash").map(hex::encode));
        let name = || {
            text(item, b"save_file")
                .or_else(|| text(stub?, b"name"))
                .or_else(|| id.clone())
                .unwrap_or_else(|| "a download".to_owned())
        };
        let Some(id) = &id else {
            out.warnings
                .push(text!("{name}: it has no info-hash", name = name()));
            return;
        };
        if !which.has(id) || out.torrents.iter().any(|t| &t.id == id) {
            return;
        }
        match self.torrent(id, item, folder, stub) {
            Ok(Some(t)) => out.torrents.push(t),
            Ok(None) => *its_own += 1,
            Err(e) => out.warnings.push(text!("{name}", name = name(); e)),
        }
    }

    /// One download; `None` for one the client made for itself.
    fn torrent(
        &self,
        id: &str,
        item: &Dict<'_>,
        folder: &str,
        stub: Option<&Dict<'_>>,
    ) -> Result<Option<ClientTorrent>, Text> {
        let folder = self.install.dir.join(folder);
        let name = format!("{}.dat", id.to_ascii_uppercase());
        let saved_at = self.install.files.written_at(&folder.join(&name));
        let dat = read(&self.install.files, &folder, &name);
        let state = match &dat {
            Ok(Some(bytes)) => Some(dictionary(bytes)?),
            _ => None,
        };
        let state = state.as_ref();
        let own = Own::new(state);
        if own.has(flag::METADATA) {
            let mut t = Self::stand_in(id, state)?;
            self.apply(&mut t, item, &own, stub);
            return Ok(Some(t));
        }
        // Ones that aren't persistent are forgotten when it closes.
        if own.has(flag::LOW_NOISE) || item.get_int(b"persistent") == Some(0) {
            return Ok(None);
        }

        // The state has all that the `.torrent` does, and what was changed since.
        let current = state.map(metadata);
        let current = current.and_then(|bytes| Some((its(id, &bytes)?, bytes)));
        let original = text(item, b"torrent")
            .and_then(|path| self.install.files.read(Path::new(&path)).ok())
            .and_then(|bytes| Some((its(id, &bytes)?, bytes)));
        let trackers = current.as_ref().map(|(t, _)| trackers(t));
        let Some((torrent, bytes)) = original.or(current) else {
            return Err(match dat {
                Err(e) => Text::from(e),
                Ok(None) => text!("its .torrent file isn't there"),
                Ok(Some(_)) => text!("its .torrent file is for another torrent"),
            });
        };
        let mut t = ClientTorrent::new(id.to_owned(), bytes);
        t.trackers = trackers.filter(|now| !same_tiers(now, &self::trackers(&torrent)));
        self.apply(&mut t, item, &own, stub);
        t.pieces = state.and_then(|s| pieces(s, &torrent));
        t.saved_at = saved_at;
        t.file_priorities = priorities(item, torrent.info.files.len());
        self.place(&mut t, &torrent, item, &own);
        if t.complete() {
            // It is in another queue there, of those that seed.
            t.queue = None;
        }
        Ok(Some(t))
    }

    /// What needs no metadata.
    fn apply(
        &self,
        t: &mut ClientTorrent,
        item: &Dict<'_>,
        own: &Own<'_, '_>,
        stub: Option<&Dict<'_>>,
    ) {
        let total = |key: &[u8]| u64::try_from(int(Some(item), key)).unwrap_or(0);
        let added = own.parameter(b"stats.download.added.time");
        t.added_at = seconds(added).or_else(|| seconds(int(Some(item), b"creationTime")));
        t.completed_at = seconds(own.parameter(b"stats.download.completed.time"));
        t.total_downloaded = total(b"downloaded");
        t.total_uploaded = total(b"uploaded");
        t.seeding_secs = total(b"secondsOnlySeeding");
        t.max_download_rate = Some(total(b"maxdl")).filter(|&n| n > 0);
        t.max_upload_rate = Some(total(b"maxul")).filter(|&n| n > 0);
        let limit = |key: &[u8], global: u32| {
            u32::try_from(own.parameter(key))
                .ok()
                .filter(|&n| n > 0 && n != global)
        };
        t.max_connections = limit(b"max.peers", self.settings.peers_per_torrent());
        t.max_upload_slots = limit(b"max.uploads", self.settings.slots_per_torrent());
        t.sequential = own.has(flag::SEQUENTIAL);
        t.queue = u32::try_from(int(Some(item), b"position") - 1).ok();
        let ratio = match own.parameter(b"sr.max") {
            n if n > 0 => Some(thousandths(n)),
            _ => self.settings.stop_ratio(),
        };
        t.seed_limits = ratio.map(settings::at_ratio);

        if stub.is_some() {
            t.paused = true;
            t.not_carried
                .push(text!("that it is in the archive, so it comes in paused"));
        } else if int(Some(item), b"errorType") != 0 {
            t.paused = true;
            t.not_carried.push(text!(
                "its state: {kind} stopped it with an error, so it comes in paused",
                kind = self.kind
            ));
        } else if STOPPED.contains(&int(Some(item), b"state")) {
            t.paused = true;
        } else if int(Some(item), b"forceStart") != 0 {
            t.not_carried.push(text!(
                "started outside the queue (apitorrent's queue manages every torrent)"
            ));
        }
        self.label(t, own, stub);
        Self::not_carried(t, item, own);
    }

    /// Its category is its label, and its tags are its tags.
    fn label(&self, t: &mut ClientTorrent, own: &Own<'_, '_>, stub: Option<&Dict<'_>>) {
        t.label = own
            .text(b"category")
            .or_else(|| text(stub?, b"cat"))
            .filter(|c| !c.is_empty() && !c.starts_with("Categories."));
        let archived = stub.and_then(|s| texts(s, b"t")).unwrap_or_default();
        let tags = self.tags.of(&t.id).map(|tag| tag.name.clone());
        t.tags = each_once(tags.chain(archived));
    }

    /// Options of its own with no equivalent here.
    fn not_carried(t: &mut ClientTorrent, item: &Dict<'_>, own: &Own<'_, '_>) {
        let notes = &mut t.not_carried;
        if let Some(networks) = own.texts(b"networks") {
            let others: Vec<String> = networks
                .iter()
                .filter(|n| *n != "Public")
                .cloned()
                .collect();
            if !others.is_empty() && others.len() == networks.len() {
                // Here it would show this machine's address to everyone.
                t.paused = true;
                notes.push(text!(
                    "using only {others}, so it comes in paused",
                    others = apitorrent_text::all_of(others.iter().map(Text::raw).collect())
                ));
            }
        }
        if let Some(sources) = own.texts(b"peersources") {
            let off: Vec<Text> = [
                ("Tracker", text!("its trackers")),
                ("DHT", text!("DHT")),
                ("PeerExchange", text!("peer exchange")),
            ]
            .into_iter()
            .filter(|(key, _)| !sources.iter().any(|s| s == key))
            .map(|(_, what)| what)
            .collect();
            // A private torrent has none of the others anyway.
            if !off.is_empty() && sources.iter().any(|s| s != "Tracker")
                || !sources.iter().any(|s| s == "Tracker")
            {
                notes.push(text!(
                    "{off} turned off for it",
                    off = apitorrent_text::all_of(off)
                ));
            }
        }
        if own.has(flag::NO_IP_FILTER) {
            notes.push(text!("the IP filter turned off for it"));
        }
        let n = own.parameter(b"sr.min");
        if n > 0 {
            notes.push(text!(
                "seeding first until a ratio of {ratio}",
                ratio = thousandths(n)
            ));
        }
        let n = own.parameter(b"max.seeds");
        if n > 0 {
            notes.push(text!("at most {n} seeds", n));
        }
        let n = own.parameter(b"max.upload.when.busy");
        if n > 0 {
            notes.push(text!(
                "its upload rate when other torrents are busy ({n} B/s)",
                n
            ));
        }
        if own.parameter(b"up.pri") > 0 {
            notes.push(text!("its upload priority"));
        }
        // Renaming one can set both, and the name of its files comes over.
        if let Some(name) = own
            .text(b"displayname")
            .filter(|n| text(item, b"save_file").as_ref() != Some(n))
        {
            notes.push(text!("its display name: {name}", name));
        }
        if own.text(b"comment").is_some() {
            notes.push(text!("your comment on it"));
        }
        if let Some(prefix) = own.text(b"dnd_pfx") {
            notes.push(text!(
                "adding {prefix} before the names of skipped files",
                prefix
            ));
        }
    }

    /// The magnet link one of its downloads stands in for.
    fn stand_in(id: &str, state: Option<&Dict<'_>>) -> Result<ClientTorrent, Text> {
        let mut magnet = magnet_for(id).ok_or(text!("it has no info-hash"))?;
        let tiers = state
            .and_then(|s| Torrent::from_bytes(&metadata(s)).ok())
            .map(|t| trackers(&t));
        magnet.trackers = tiers.into_iter().flatten().flatten().collect();
        let mut t = ClientTorrent::new(id.to_owned(), Vec::new());
        t.magnet = Some(magnet.to_uri());
        Ok(t)
    }

    /// The magnet links it keeps in its settings.
    fn magnets(&self, out: &mut ClientState, which: Which<'_>) {
        let name = self.install.settings_file();
        // Not being able to read it has been said already.
        let Ok(Some(bytes)) = read(&self.install.files, &self.install.dir, name) else {
            return;
        };
        let Ok(root) = dictionary(&bytes) else {
            return;
        };
        for m in magnets(&root) {
            let Some(id) = m.get_bytes(b"hash").map(hex::encode) else {
                continue;
            };
            if !which.has(&id) {
                continue;
            }
            let args = text(m, b"args").unwrap_or_default();
            let link = if args.starts_with("magnet:") {
                args
            } else {
                format!("magnet:?{args}")
            };
            let link = if Magnet::parse(&link).is_ok() {
                link
            } else if let Some(plain) = magnet_for(&id) {
                plain.to_uri()
            } else {
                out.warnings
                    .push(text!("a magnet link for {id} can't be used", id));
                continue;
            };
            let mut t = ClientTorrent::new(id, Vec::new());
            t.magnet = Some(link);
            t.added_at = seconds(int(Some(m), b"added"));
            t.paused = int(Some(m), b"ss") == MAGNET_STOPPED;
            t.tags = each_once(texts(m, b"tags").unwrap_or_default());
            out.torrents.push(t);
        }
    }
}

/// `SS_STOPPED`: what a magnet link's torrent does once its metadata is there.
const MAGNET_STOPPED: i64 = 3;

fn magnet_for(id: &str) -> Option<Magnet> {
    let hash = Sha1Hash::from_slice(&hex::decode(id).ok()?)?;
    Some(Magnet::new(InfoHashes::v1(hash)))
}

/// The names that aren't empty, in their order, without repeats.
fn each_once(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

#[allow(clippy::cast_precision_loss, reason = "a ratio is small")]
fn thousandths(n: i64) -> f64 {
    n as f64 / 1000.0
}

/// The `.torrent` in a download's state: what the client added to it left out.
fn metadata(state: &Dict<'_>) -> Vec<u8> {
    const ITS: [&[u8]; 11] = [
        b"announce",
        b"announce-list",
        b"comment",
        b"comment.utf-8",
        b"created by",
        b"creation date",
        b"encoding",
        b"httpseeds",
        b"nodes",
        b"piece layers",
        b"url-list",
    ];
    let mut out = b"d".to_vec();
    for (key, value) in state.iter() {
        let value = match value {
            // As it is, or it would have another hash.
            Value::Dict(info) if key == b"info" => info.raw().to_vec(),
            v if ITS.contains(&key) => v.encode(),
            _ => continue,
        };
        out.extend_from_slice(format!("{}:", key.len()).as_bytes());
        out.extend_from_slice(key);
        out.extend_from_slice(&value);
    }
    out.push(b'e');
    out
}

/// A `.torrent` file, when it is the one for `id`.
fn its(id: &str, bytes: &[u8]) -> Option<Torrent> {
    let torrent = Torrent::from_bytes(bytes).ok()?;
    let hashes = torrent.info_hashes();
    let v1 = hashes.get_v1().is_some_and(|h| h.to_hex() == id);
    // A v2 hash is cut short, to the length of a v1 one.
    let v2 = hashes.get_v2().is_some_and(|h| h.to_hex().starts_with(id));
    (v1 || v2).then_some(torrent)
}

/// A torrent's trackers. One without any has `dht://…` there.
fn trackers(torrent: &Torrent) -> Vec<Vec<String>> {
    torrent
        .trackers
        .iter()
        .map(|tier| {
            tier.iter()
                .filter(|u| !u.to_ascii_lowercase().starts_with("dht:"))
                .cloned()
                .collect::<Vec<_>>()
        })
        .filter(|tier| !tier.is_empty())
        .collect()
}

/// Whether these are the same tiers. The order in one is nothing: it is shuffled.
fn same_tiers(a: &[Vec<String>], b: &[Vec<String>]) -> bool {
    let sorted = |tiers: &[Vec<String>]| {
        let mut tiers = tiers.to_vec();
        for tier in &mut tiers {
            tier.sort_unstable();
            tier.dedup();
        }
        tiers
    };
    sorted(a) == sorted(b)
}

/// Which pieces it has: a byte for each, 1 for one that is done.
fn pieces(state: &Dict<'_>, torrent: &Torrent) -> Option<Vec<u8>> {
    let count = usize::try_from(torrent.info.piece_count()).ok()?;
    let data = state
        .get_dict(b"resume")?
        .get_dict(b"data")?
        .get_bytes(b"resume data")?;
    Some(
        data.get(..count)?
            .iter()
            .map(|&b| u8::from(b == 1))
            .collect(),
    )
}

/// Each file's priority; `None` when all are normal. They are kept as `0,3-7` for each
/// priority there is, and before that as a list.
fn priorities(item: &Dict<'_>, files: usize) -> Option<Vec<u8>> {
    let mut out = vec![4; files];
    if let Some(by_priority) = item.get_dict(b"file_priorities_c") {
        for (key, ranges) in by_priority.iter() {
            let Ok(theirs) = lossy(key).parse() else {
                continue;
            };
            for range in lossy(ranges.as_bytes().unwrap_or_default()).split(',') {
                let (first, last) = range.split_once('-').unwrap_or((range, range));
                let (Ok(first), Ok(last)) =
                    (first.trim().parse::<usize>(), last.trim().parse::<usize>())
                else {
                    continue;
                };
                for p in out.iter_mut().take(last.saturating_add(1)).skip(first) {
                    *p = priority(theirs);
                }
            }
        }
    } else {
        let list = item.get_list(b"file_priorities")?;
        for (p, theirs) in out.iter_mut().zip(list) {
            *p = priority(theirs.as_int().unwrap_or(-1));
        }
    }
    out.iter().any(|&p| p != 4).then_some(out)
}

/// Its 0 for a skipped file, -1 for a normal one, higher and lower, as libtorrent's 0 to 7.
fn priority(theirs: i64) -> u8 {
    match theirs {
        0 => 0,
        -1 => 4,
        1.. => 7,
        _ => 1,
    }
}

#[cfg(test)]
mod tests;
