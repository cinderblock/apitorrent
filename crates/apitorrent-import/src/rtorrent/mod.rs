//! Reading an rTorrent installation, to bring its torrents into apitorrent, with what
//! ruTorrent and other web interfaces keep in it.
//!
//! What rTorrent keeps in its session directory, for each torrent:
//!
//! - `<ID>.torrent`: the `.torrent`, named by the id in capitals.
//! - `<ID>.torrent.rtorrent`: its state, totals and directory, and values that a web
//!   interface gave it.
//! - `<ID>.torrent.libtorrent_resume`: its pieces, file priorities and trackers.
//!
//! Older versions keep the last two inside the `.torrent`. Where the session directory is,
//! and every setting, is in its configuration (see [`config`]).
//!
//! Nothing here writes to rTorrent's files. [`rpc`] talks to a running rTorrent, to take
//! torrents over from it.

pub mod config;
pub mod discover;
pub mod rpc;

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use apitorrent_bencode::{DecodeOptions, Dict, List, OwnedValue, Value};
use apitorrent_metainfo::{Magnet, Torrent};
use apitorrent_types::ClientKind;

use crate::files::Files;
use crate::system::Places;
use crate::{ClientSettings, ClientState, ClientTorrent, Which};
use config::Config;
pub use discover::Install;

/// What ruTorrent puts before a comment it keeps in `custom2`.
const COMMENT: &str = "VRS24mrker";

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum Error {
    NotRTorrent(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Error {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotRTorrent(path) => text!(
                "{path} isn't an rTorrent folder: give its session folder, or the one with its rtorrent.rc",
                path
            ),
            Self::Io { path, source } => text!("couldn't read {path}", path; source),
        }
    }
}

apitorrent_text::told!(Error);

/// rTorrent's settings as it starts with, for telling which were changed.
#[must_use]
pub fn default_settings() -> ClientSettings {
    Config::default().neutral()
}

/// Read an rTorrent installation, from its session directory or the one with its
/// configuration.
///
/// # Errors
///
/// `dir` isn't one, or its torrents can't be read.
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
    let files = &places.files;
    let install =
        Install::locate(places, dir).ok_or_else(|| Error::NotRTorrent(dir.to_path_buf()))?;
    let mut out = ClientState::new(ClientKind::Rtorrent);
    let config = install.read_config().unwrap_or_else(|| {
        out.warnings.push(text!(
            "rTorrent's rtorrent.rc wasn't found, so its own settings and limits are taken as its \
             defaults"
        ));
        Config::default()
    });
    out.settings = config.neutral();
    out.label_options = config.notes();
    for file in torrent_files(files, &install.session)? {
        if !id_of(&file).is_some_and(|id| which.has(&id)) {
            continue;
        }
        match torrent(files, &file, &config) {
            Ok(t) => out.torrents.push(t),
            Err(e) => out.warnings.push(text!("{file_name}", file_name = file.file_name().unwrap_or_default().to_string_lossy(); e)),
        }
    }
    out.torrents
        .sort_by_key(|t| (t.added_at.unwrap_or(0), t.id.clone()));
    Ok(out)
}

/// Which of these torrents the installation's own files have. None counts as stopped: what
/// they say can be 20 minutes old.
///
/// # Errors
///
/// Its session directory can't be read.
pub fn saved_states(install: &Install, ids: &[String]) -> Result<HashMap<String, bool>, Error> {
    let have: HashSet<String> = torrent_files(&install.files, &install.session)?
        .iter()
        .filter_map(|f| id_of(f))
        .collect();
    Ok(ids
        .iter()
        .filter(|id| have.contains(*id))
        .map(|id| (id.clone(), false))
        .collect())
}

/// The id a file is named by: `<40 digits in capitals>.torrent`.
fn id_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let id = name.strip_suffix(".torrent")?;
    (id.len() == 40
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)))
    .then(|| id.to_ascii_lowercase())
}

/// Whether this is one of the files rTorrent keeps a torrent in.
fn is_torrent_file(path: &Path) -> bool {
    id_of(path).is_some()
}

fn torrent_files(files: &Files, dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let entries = files.read_dir(dir).map_err(|source| Error::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut files: Vec<PathBuf> = entries
        .into_iter()
        .map(|e| e.path)
        .filter(|p| is_torrent_file(p))
        .collect();
    files.sort();
    Ok(files)
}

/// The file kept beside a `.torrent` with this ending. `None` when there is none.
fn beside(files: &Files, file: &Path, ending: &str) -> std::io::Result<Option<Vec<u8>>> {
    match files.read(&path_beside(file, ending)) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn path_beside(file: &Path, ending: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(ending);
    PathBuf::from(name)
}

fn decoded(bytes: &[u8]) -> Result<Value<'_>, Text> {
    apitorrent_bencode::decode_with(bytes, &DecodeOptions::lenient()).map_err(Text::raw)
}

/// One torrent, from its `.torrent` and what rTorrent keeps about it.
fn torrent(files: &Files, file: &Path, config: &Config) -> Result<ClientTorrent, Text> {
    let id = id_of(file).ok_or_else(|| text!("it isn't named by an id"))?;
    let bytes = files.read(file);
    let state = beside(files, file, ".rtorrent");
    let resume = beside(files, file, ".libtorrent_resume");
    let bytes = bytes.map_err(Text::from)?;
    let root = decoded(&bytes)?;
    let root = root.as_dict().ok_or_else(|| text!("it isn't a .torrent"))?;
    let state = state.map_err(|e| text!("its state can\'t be read"; e))?;
    let resume = resume.map_err(|e| text!("its resume data can\'t be read"; e))?;
    let state = state
        .as_deref()
        .map(decoded)
        .transpose()
        .map_err(|e| text!("its state can\'t be read"; e))?;
    let resume = resume
        .as_deref()
        .map(decoded)
        .transpose()
        .map_err(|e| text!("its resume data can\'t be read"; e))?;
    let state = state
        .as_ref()
        .and_then(Value::as_dict)
        .or_else(|| root.get_dict(b"rtorrent"));
    let resume = resume
        .as_ref()
        .and_then(Value::as_dict)
        .or_else(|| root.get_dict(b"libtorrent_resume"));

    let (mut t, info) = if let Some(uri) = magnet(root, &id)? {
        let mut t = ClientTorrent::new(id, Vec::new());
        t.magnet = Some(uri);
        (t, None)
    } else {
        let clean = without_its_own(root);
        let info = Torrent::from_bytes(&clean).map_err(Text::from)?;
        if info.info_hashes().get_v1().map(|h| h.to_hex()).as_ref() != Some(&id) {
            return Err(text!("it isn't the torrent it is named for"));
        }
        (ClientTorrent::new(id, clean), Some(info))
    };

    let Some(state) = state else {
        t.paused = true;
        t.not_carried.push(text!(
            "its state: rTorrent has none saved, so it comes in paused"
        ));
        return Ok(t);
    };
    if let Some(info) = &info {
        t.saved_at = files.written_at(&path_beside(file, ".libtorrent_resume"));
        place(&mut t, state, info, config);
        if let Some(resume) = resume {
            apply_files(files, &mut t, resume, info, state.get_bytes(b"directory"));
            apply_trackers(&mut t, resume, info);
        }
    }
    apply(&mut t, state, config);
    Ok(t)
}

/// The `.torrent` without what rTorrent added to it. The info dictionary stays byte for
/// byte, so the id doesn't change.
fn without_its_own(root: &Dict<'_>) -> Vec<u8> {
    let mut out = OwnedValue::dict();
    for (k, v) in root.iter() {
        if matches!(
            k,
            b"rtorrent" | b"libtorrent_resume" | b"rtorrent_meta_download"
        ) {
            continue;
        }
        let v = match v.as_dict() {
            Some(info) if k == b"info" => OwnedValue::Raw(info.raw().to_vec()),
            _ => v.to_owned_value(),
        };
        out = out.insert(k.to_vec(), v);
    }
    out.to_bytes()
}

/// The magnet link of a torrent that is still without its metadata: rTorrent keeps a
/// stand-in for the info dictionary.
fn magnet(root: &Dict<'_>, id: &str) -> Result<Option<String>, Text> {
    if root
        .get_dict(b"info")
        .is_none_or(|i| i.get_int(b"meta_download").unwrap_or(0) == 0)
    {
        return Ok(None);
    }
    if let Some(uri) = root.get_str(b"magnet-uri") {
        let same = Magnet::parse(uri)
            .ok()
            .and_then(|m| m.info_hashes.get_v1().map(|h| h.to_hex()))
            .is_some_and(|h| h == id);
        if same {
            return Ok(Some(uri.to_owned()));
        }
    }
    let mut m = Magnet::parse(&format!("magnet:?xt=urn:btih:{id}")).map_err(Text::from)?;
    m.trackers = root
        .get_list(b"announce-list")
        .into_iter()
        .flat_map(List::iter)
        .filter_map(Value::as_list)
        .flat_map(List::iter)
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    Ok(Some(m.to_uri()))
}

/// What its state says that needs no metadata.
fn apply(t: &mut ClientTorrent, d: &Dict<'_>, config: &Config) {
    let total = |key: &[u8]| {
        d.get_int(key)
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0)
    };
    let time = |key: &[u8]| d.get_int(key).filter(|&n| n > 0);
    let custom = |key: &[u8]| {
        d.get_dict(b"custom")
            .and_then(|c| c.get_str(key))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    t.paused = d.get_int(b"state").unwrap_or(0) == 0;
    t.total_uploaded = total(b"total_uploaded");
    t.total_downloaded = total(b"total_downloaded");
    let added = custom(b"addtime")
        .and_then(|v| v.parse().ok())
        .filter(|&n: &i64| n > 0)
        .or_else(|| time(b"timestamp.started"));
    // It keeps when the torrent finished, not for how long it has seeded.
    let finished = custom(b"seedingtime")
        .and_then(|v| v.parse().ok())
        .filter(|&n: &i64| n > 0)
        .or_else(|| time(b"timestamp.finished"));
    t.completed_at = finished;
    // One whose files were there already can finish before it is ever started.
    t.added_at = added.into_iter().chain(finished).min();
    if let Some(finished) = finished.filter(|_| t.complete()) {
        let until = if t.paused {
            time(b"state_changed")
        } else {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_secs()).ok())
        };
        t.seeding_secs = until
            .and_then(|u| u64::try_from(u - finished).ok())
            .unwrap_or(0);
    }

    let mut labels = labels(d.get_str(b"custom1").unwrap_or_default());
    if !labels.is_empty() {
        t.label = Some(labels.remove(0));
    }
    t.tags = labels;
    if let Some(comment) = d
        .get_str(b"custom2")
        .and_then(|c| c.strip_prefix(COMMENT))
        .map(unescaped)
        .filter(|c| !c.trim().is_empty())
    {
        t.not_carried.push(text!("the comment {comment}", comment));
    }
    match d.get_int(b"priority") {
        Some(0) => t.not_carried.push(text!("priority off")),
        Some(1) => t.not_carried.push(text!("low priority")),
        Some(3) => t.not_carried.push(text!("high priority")),
        _ => {}
    }
    if let Some(name) = d.get_str(b"throttle_name").filter(|n| !n.is_empty()) {
        t.not_carried.push(text!("the throttle group {name}", name));
    }
    for view in d
        .get_list(b"views")
        .into_iter()
        .flat_map(List::iter)
        .filter_map(Value::as_str)
    {
        // ruTorrent counts them from 1.
        if let Some(n) = view
            .strip_prefix("rat_")
            .and_then(|n| n.parse::<u32>().ok())
        {
            t.not_carried.push(text!(
                "ruTorrent's ratio group {number}",
                number = n.saturating_add(1)
            ));
        }
    }
    if d.get_int(b"ignore_commands").unwrap_or(0) == 0 {
        t.seed_limits = config.seed_limits();
    }
}

/// The labels in `custom1`: ruTorrent keeps one there, and others several with commas
/// between them, each escaped as in a URL.
fn labels(text: &str) -> Vec<String> {
    text.split(',')
        .map(unescaped)
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect()
}

fn unescaped(text: &str) -> String {
    percent_encoding::percent_decode_str(text)
        .decode_utf8_lossy()
        .into_owned()
}

/// Where its files are. rTorrent names the directory that holds them directly: for a
/// torrent with several files, its own folder, whatever that is called.
fn place(t: &mut ClientTorrent, d: &Dict<'_>, torrent: &Torrent, config: &Config) {
    let Some(dir) = d
        .get_str(b"directory")
        .map(|d| match d.trim_end_matches('/') {
            "" => d,
            trimmed => trimmed,
        })
        .filter(|d| !d.is_empty())
    else {
        t.save_path = config.neutral().download_location;
        return;
    };
    if torrent.info.is_single_file() {
        t.save_path = Some(dir.to_owned());
        return;
    }
    let (parent, folder) = match dir.rsplit_once('/') {
        Some(("", folder)) => ("/", folder),
        Some((parent, folder)) => (parent, folder),
        None => ("", dir),
    };
    t.save_path = Some(parent.to_owned());
    for (i, f) in torrent.info.files.iter().enumerate() {
        if f.is_pad() || f.path.first().is_some_and(|root| root == folder) {
            continue;
        }
        let mut path = vec![folder];
        path.extend(f.path.iter().skip(1).map(String::as_str));
        t.renamed.insert(i, path.join("/"));
    }
}

/// What the resume data says about its files and pieces.
fn apply_files(
    on: &Files,
    t: &mut ClientTorrent,
    d: &Dict<'_>,
    torrent: &Torrent,
    dir: Option<&[u8]>,
) {
    let files = &torrent.info.files;
    let saved: Option<Vec<&Dict<'_>>> = d
        .get_list(b"files")
        .filter(|l| l.len() == files.len())
        .and_then(|l| l.iter().map(Value::as_dict).collect());
    let Some(saved) = saved else {
        return;
    };
    t.file_priorities = Some(
        saved
            .iter()
            .map(|f| match f.get_int(b"priority") {
                Some(0) => 0,
                Some(2) => 7,
                _ => 4,
            })
            .collect(),
    );
    t.pieces = pieces(on, d, &saved, torrent, dir);
}

/// Which pieces it has. `None` when the files have to be checked to know, as rTorrent
/// itself would.
fn pieces(
    files: &Files,
    d: &Dict<'_>,
    saved: &[&Dict<'_>],
    torrent: &Torrent,
    dir: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let count = usize::try_from(torrent.info.piece_count()).ok()?;
    let mut have = match d.get(b"bitfield")? {
        Value::Int(0) => vec![0; count],
        Value::Int(n) if usize::try_from(*n) == Ok(count) => vec![1; count],
        v => {
            let bits = v.as_bytes().filter(|b| b.len() == count.div_ceil(8))?;
            (0..count)
                .map(|i| u8::from(bits[i / 8] & (0x80 >> (i % 8)) != 0))
                .collect()
        }
    };
    let length = torrent.info.piece_length.max(1);
    let dir = dir
        .and_then(|d| std::str::from_utf8(d).ok())
        .map(Path::new)
        .filter(|d| files.is_dir(d));
    for (f, s) in torrent.info.files.iter().zip(saved) {
        if f.is_pad() || f.length == 0 {
            continue;
        }
        let (first, last) = (f.offset / length, f.end().div_ceil(length));
        let range = usize::try_from(first).ok()?..usize::try_from(last).ok()?.min(count);
        if !have[range.clone()].contains(&1) {
            continue;
        }
        match s.get_int(b"mtime")? {
            // The file wasn't there.
            -1 | -2 => have[range].fill(0),
            // Saved by a version that didn't keep which pieces might not be written yet.
            -3 => return None,
            // It was downloading: those are in `uncertain_pieces`.
            -4 => {}
            at => {
                let path = if torrent.info.is_single_file() {
                    f.path.join("/")
                } else {
                    f.path[1..].join("/")
                };
                // Changed since, where that can be seen from here.
                if let Some(now) = dir.and_then(|d| modified(files, &d.join(path)))
                    && now != at
                {
                    return None;
                }
            }
        }
    }
    if let Some(uncertain) = d.get_bytes(b"uncertain_pieces") {
        for piece in uncertain.as_chunks::<4>().0 {
            if let Some(p) = usize::try_from(u32::from_be_bytes(*piece))
                .ok()
                .and_then(|i| have.get_mut(i))
                && *p != 0
            {
                return None;
            }
        }
    }
    Some(have)
}

fn modified(files: &Files, path: &Path) -> Option<i64> {
    let at = files.written_at(path)?;
    i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()
}

/// Trackers that were added or turned off there.
fn apply_trackers(t: &mut ClientTorrent, d: &Dict<'_>, torrent: &Torrent) {
    let Some(saved) = d.get_dict(b"trackers") else {
        return;
    };
    let mut tiers = torrent.trackers.clone();
    let mut off = 0;
    for (url, s) in saved.iter() {
        let (Ok(url), Some(s)) = (std::str::from_utf8(url), s.as_dict()) else {
            continue;
        };
        // Its stand-in for DHT.
        if url.starts_with("dht:") {
            continue;
        }
        if s.get_int(b"enabled") == Some(0) {
            let before: usize = tiers.iter().map(Vec::len).sum();
            for tier in &mut tiers {
                tier.retain(|u| u != url);
            }
            off += before - tiers.iter().map(Vec::len).sum::<usize>();
        } else if s.get_int(b"extra_tracker").unwrap_or(0) != 0
            && !tiers.iter().flatten().any(|u| u == url)
        {
            let tier = s
                .get_int(b"group")
                .and_then(|g| usize::try_from(g).ok())
                .unwrap_or(usize::MAX);
            match tiers.get_mut(tier) {
                Some(tier) => tier.push(url.to_owned()),
                None => tiers.push(vec![url.to_owned()]),
            }
        }
    }
    tiers.retain(|tier| !tier.is_empty());
    if off > 0 {
        t.not_carried.push(text!(
            "{count, plural, one {# tracker} other {# trackers}} turned off there",
            count = off
        ));
    }
    if tiers != torrent.trackers {
        t.trackers = Some(tiers);
    }
}

#[cfg(test)]
mod tests;
