//! Reading a Transmission installation, to bring its torrents into apitorrent.
//!
//! What Transmission keeps in its config directory:
//!
//! - `torrents/<id>.torrent`: the `.torrent`, with its trackers as they are there now. A
//!   magnet link still without metadata is in `<id>.magnet`, or up to 3.0 in a `.torrent`
//!   with a `magnet-info` dictionary and no `info`.
//! - `resume/<id>.resume`: everything else about the torrent, bencoded.
//! - `queue.json`: the files in `torrents`, in the queue's order.
//! - `settings.json`: its settings (see [`settings`]).
//!
//! Up to 3.0 the files are named `<name>.<first 16 digits of the id>` instead. Keys in all
//! of them were spelled with dashes and later versions use underscores; either is found by
//! the name with underscores.
//!
//! Nothing here writes to Transmission's files. [`rpc`] talks to a running Transmission, to
//! take torrents over from it.

pub mod discover;
pub mod rpc;
pub mod settings;

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use apitorrent_bencode::{DecodeOptions, Dict, List, Value};
use apitorrent_metainfo::{Magnet, Torrent};
use apitorrent_types::ClientKind;

use crate::files::Files;
use crate::system::Places;
use crate::{ClientSettings, ClientState, ClientTorrent, Which};
pub use discover::Install;
use settings::{Settings, idle_note, rate, ratio_limit};

/// What Transmission adds to the names of unfinished files, unless it is set not to.
const UNFINISHED: &str = ".part";
/// `progress.blocks` counts these, whatever the piece size.
const BLOCK: u64 = 16 * 1024;
/// A torrent's state is saved as soon as it stops, and within six minutes of starting (see
/// `SaveInterval` in its `session.cc`). So one saved as stopped longer ago than this is.
const SAVED_WITHIN: Duration = Duration::from_mins(7);

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum Error {
    NotTransmission(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl Error {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::NotTransmission(path) => text!(
                "{path} isn't a Transmission folder: give the one with settings.json and the torrents and resume folders in it",
                path
            ),
            Self::Io { path, source } => text!("couldn't read {path}", path; source),
        }
    }
}

apitorrent_text::told!(Error);

/// Transmission's settings as it starts with, for telling which were changed.
#[must_use]
pub fn default_settings() -> ClientSettings {
    Settings::default().neutral()
}

/// Read a Transmission installation, from its config directory or a folder of it.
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
        Install::locate(files, dir).ok_or_else(|| Error::NotTransmission(dir.to_path_buf()))?;
    let dir = &install.dir;
    let mut out = ClientState::new(ClientKind::Transmission);
    let settings = match Settings::read(files, dir) {
        Ok(s) => s,
        Err(e) => {
            out.warnings.push(text!("Transmission's settings couldn't be read, so its own settings and limits are \
                 taken as its defaults"; e));
            Settings::default()
        }
    };
    if dir.ends_with("Application Support/Transmission")
        && !files.exists(&dir.join("settings.json"))
    {
        out.warnings.push(text!(
            "Transmission for Mac keeps its settings in the system's preferences, which aren't \
             read: its own settings and limits are taken as its defaults"
        ));
    }
    out.settings = settings.neutral();
    out.label_options = settings.notes();

    let queue = queue(files, dir, &mut out.warnings);
    for file in torrent_files(files, &dir.join("torrents"))? {
        let named = |ids: &HashSet<String>| {
            let stem = stem_of(&file);
            ids.contains(&stem) || ids.iter().any(|id| stem_is(&stem, id))
        };
        let wanted = match which {
            Which::All => true,
            Which::These(ids) => named(ids),
            Which::Except(ids) => !named(ids),
        };
        if !wanted {
            continue;
        }
        match torrent(files, dir, &file, &settings) {
            Ok(mut t) => {
                // One named the old way can be left beside the new one.
                if out.torrents.iter().any(|o| o.id == t.id) {
                    continue;
                }
                t.queue = file
                    .file_name()
                    .and_then(|n| queue.get(n.to_string_lossy().as_ref()))
                    .copied();
                out.torrents.push(t);
            }
            Err(e) => out.warnings.push(text!("{what}", what = name_of(&file); e)),
        }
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

/// Whether the installation's own files have each of these torrents, and have it stopped.
/// Ids it doesn't have aren't in the answer.
///
/// # Errors
///
/// Its folders can't be read.
pub fn saved_states(install: &Install, ids: &[String]) -> Result<HashMap<String, bool>, Error> {
    let mut out = HashMap::new();
    for file in torrent_files(&install.files, &install.dir.join("torrents"))? {
        let stem = stem_of(&file);
        let Some(id) = ids
            .iter()
            .find(|id| stem_is(&stem, &id.to_ascii_lowercase()))
        else {
            continue;
        };
        // One that can't be read isn't known to be stopped.
        let stopped = read_resume(&install.files, &install.dir, &stem, id)
            .ok()
            .flatten()
            .is_some_and(|(path, bytes)| is_stopped(install.files.written_at(&path), &bytes));
        out.insert(id.clone(), stopped);
    }
    Ok(out)
}

/// Saved as stopped, and long enough ago that a start since would have been saved too.
fn is_stopped(saved_at: Option<SystemTime>, resume: &[u8]) -> bool {
    let settled = saved_at
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .is_some_and(|age| age >= SAVED_WITHIN);
    settled
        && apitorrent_bencode::decode_with(resume, &DecodeOptions::lenient())
            .ok()
            .and_then(|v| v.as_dict().map(|d| Keys(d).flag("paused")))
            .unwrap_or(false)
}

/// Whether this is one of the files Transmission keeps a torrent in.
fn is_torrent_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x == "torrent" || x == "magnet")
}

/// The files in the `torrents` folder. Those named by the whole id come first: up to 3.0
/// they had other names, and an old one may be left.
fn torrent_files(files: &Files, dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let entries = match files.read_dir(dir) {
        Ok(e) => e,
        // Never used for a torrent.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(Error::Io {
                path: dir.to_path_buf(),
                source,
            });
        }
    };
    let mut files: Vec<PathBuf> = entries
        .into_iter()
        .map(|e| e.path)
        .filter(|p| is_torrent_file(p))
        .collect();
    files.sort_by_key(|p| (!is_hex(&stem_of(p), 40), p.clone()));
    Ok(files)
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn is_hex(s: &str, digits: usize) -> bool {
    s.len() == digits && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether a file's name without its extension is for torrent `id`: `<id>`, or up to 3.0
/// `<name>.<first 16 digits>`.
fn stem_is(stem: &str, id: &str) -> bool {
    stem.eq_ignore_ascii_case(id)
        || stem.rsplit_once('.').is_some_and(|(_, short)| {
            is_hex(short, 16)
                && id
                    .get(..16)
                    .is_some_and(|start| start.eq_ignore_ascii_case(short))
        })
}

/// Each file's place in the queue.
fn queue(files: &Files, dir: &Path, warnings: &mut Vec<Text>) -> HashMap<String, u32> {
    let path = dir.join("queue.json");
    let bytes = match files.read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(e) => {
            warnings.push(text!("queue.json"; e));
            return HashMap::new();
        }
    };
    match serde_json::from_slice::<Vec<String>>(&bytes) {
        Ok(names) => names.into_iter().zip(0..).collect(),
        Err(e) => {
            warnings.push(text!("queue.json"; e));
            HashMap::new()
        }
    }
}

/// A torrent's resume file, and where it is; `None` when it has none.
fn read_resume(
    files: &Files,
    dir: &Path,
    stem: &str,
    id: &str,
) -> std::io::Result<Option<(PathBuf, Vec<u8>)>> {
    for name in [stem, id] {
        let path = dir.join("resume").join(format!("{name}.resume"));
        match files.read(&path) {
            Ok(b) => return Ok(Some((path, b))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// A dictionary of Transmission's, by keys with underscores, whichever way it spells them.
struct Keys<'d, 'a>(&'d Dict<'a>);

impl<'d, 'a> Keys<'d, 'a> {
    fn get(&self, key: &str) -> Option<&'d Value<'a>> {
        self.0
            .get(key.as_bytes())
            .or_else(|| self.0.get(key.replace('_', "-").as_bytes()))
    }

    fn int(&self, key: &str) -> Option<i64> {
        self.get(key)?.as_int()
    }

    /// A number that counts something, so not below zero.
    fn total(&self, key: &str) -> u64 {
        self.int(key)
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(0)
    }

    fn flag(&self, key: &str) -> bool {
        self.int(key).is_some_and(|n| n != 0)
    }

    fn text(&self, key: &str) -> Option<&'a str> {
        self.get(key)?
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
    }

    /// A fraction, which bencoding can only hold as text.
    fn number(&self, key: &str) -> Option<f64> {
        self.get(key)?.as_str()?.trim().parse().ok()
    }

    fn list(&self, key: &str) -> Option<&'d List<'a>> {
        self.get(key)?.as_list()
    }

    fn dict(&self, key: &str) -> Option<Keys<'d, 'a>> {
        self.get(key)?.as_dict().map(Keys)
    }
}

/// One torrent, from its file in `torrents` and its resume data.
fn torrent(
    files: &Files,
    dir: &Path,
    file: &Path,
    settings: &Settings,
) -> Result<ClientTorrent, Text> {
    let bytes = files.read(file).map_err(Text::from)?;
    let (mut t, info) = if file.extension().is_some_and(|x| x == "magnet") {
        let uri = String::from_utf8_lossy(&bytes).trim().to_owned();
        (magnet(&uri)?, None)
    } else {
        match Torrent::from_bytes(&bytes) {
            Ok(info) => {
                let id = info
                    .info_hashes()
                    .get_v1()
                    .ok_or_else(|| text!("it has no v1 info-hash, which Transmission names it by"))?
                    .to_hex();
                (ClientTorrent::new(id, bytes), Some(info))
            }
            Err(e) => match old_magnet(&bytes) {
                Some(uri) => (magnet(&uri)?, None),
                None => return Err(Text::from(e)),
            },
        }
    };
    let resume =
        read_resume(files, dir, &stem_of(file), &t.id).map_err(|e| text!("its resume file"; e))?;
    let Some((path, resume)) = resume else {
        // It would be checked there before anything else. Nothing says it was running.
        t.paused = true;
        t.seed_limits = settings.seed_limits();
        t.not_carried.push(text!(
            "its state: Transmission has none saved, so it comes in paused"
        ));
        return Ok(t);
    };
    let resume = apitorrent_bencode::decode_with(&resume, &DecodeOptions::lenient())
        .map_err(|e| text!("its resume file"; e))?;
    let d = Keys(
        resume
            .as_dict()
            .ok_or_else(|| text!("its resume file isn't a dictionary"))?,
    );
    t.saved_at = files.written_at(&path);
    apply(&mut t, &d, settings);
    if let Some(info) = &info {
        apply_files(&mut t, &d, info);
    }
    place(files, &mut t, &d, info.as_ref(), settings);
    Ok(t)
}

fn magnet(uri: &str) -> Result<ClientTorrent, Text> {
    let m = Magnet::parse(uri).map_err(Text::from)?;
    let id = m
        .info_hashes
        .get_v1()
        .ok_or_else(|| text!("the magnet link has no v1 info-hash"))?
        .to_hex();
    let mut t = ClientTorrent::new(id, Vec::new());
    t.magnet = Some(uri.to_owned());
    Ok(t)
}

/// The magnet link of a `.torrent` up to 3.0 that is still without its metadata.
fn old_magnet(bytes: &[u8]) -> Option<String> {
    let root = apitorrent_bencode::decode_with(bytes, &DecodeOptions::lenient()).ok()?;
    let root = root.as_dict()?;
    let m = root.get_dict(b"magnet-info")?;
    let hash = m.get_bytes(b"info_hash").filter(|h| h.len() == 20)?;
    let mut out = Magnet::parse(&format!("magnet:?xt=urn:btih:{}", hex::encode(hash))).ok()?;
    out.display_name = m.get_str(b"display-name").map(str::to_owned);
    if let Some(tiers) = root.get_list(b"announce-list") {
        out.trackers = tiers
            .iter()
            .filter_map(Value::as_list)
            .flat_map(List::iter)
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
    }
    if let Some(one) = root
        .get_str(b"announce")
        .filter(|a| !out.trackers.iter().any(|t| t == a))
    {
        out.trackers.insert(0, one.to_owned());
    }
    Some(out.to_uri())
}

/// What the resume data says that needs no metadata.
fn apply(t: &mut ClientTorrent, d: &Keys<'_, '_>, settings: &Settings) {
    t.paused = d.flag("paused");
    t.added_at = d.int("added_date").filter(|&n| n > 0);
    t.completed_at = d.int("done_date").filter(|&n| n > 0);
    t.total_downloaded = d.total("downloaded");
    t.total_uploaded = d.total("uploaded");
    t.seeding_secs = d.total("seeding_time_seconds");
    t.sequential = d.flag("sequential_download");
    // Every torrent has a limit, the setting's when it was added, so only another is its own.
    t.max_connections = d
        .int("max_peers")
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0 && n != settings.peers_per_torrent());

    let mut labels: Vec<&str> = d
        .list("labels")
        .into_iter()
        .flat_map(List::iter)
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if !labels.is_empty() {
        t.label = Some(labels.remove(0).to_owned());
    }
    t.tags = labels.into_iter().map(str::to_owned).collect();
    if let Some(group) = d.text("group") {
        t.not_carried
            .push(text!("the bandwidth group {group}", group));
    }
    match d.int("bandwidth_priority") {
        Some(n) if n > 0 => t.not_carried.push(text!("high bandwidth priority")),
        Some(n) if n < 0 => t.not_carried.push(text!("low bandwidth priority")),
        _ => {}
    }

    let down = d.dict("speed_limit_down");
    let up = d.dict("speed_limit_up");
    for (limit, none, own) in [
        (
            &down,
            text!("a download limit of 0"),
            &mut t.max_download_rate,
        ),
        (&up, text!("an upload limit of 0"), &mut t.max_upload_rate),
    ] {
        let Some(limit) = limit.as_ref().filter(|l| l.flag("use_speed_limit")) else {
            continue;
        };
        *own = limit.int("speed_Bps").map_or_else(
            || limit.int("speed").and_then(rate),
            |n| u64::try_from(n).ok().filter(|&n| n > 0),
        );
        if own.is_none() {
            t.not_carried.push(none);
        }
    }
    if [&down, &up].iter().any(|l| {
        l.as_ref()
            .and_then(|l| l.int("use_global_speed_limit"))
            .is_some_and(|n| n == 0)
    }) {
        t.not_carried
            .push(text!("going over the global speed limits"));
    }

    // 0 follows the setting, 1 is its own, 2 is none. The dictionary's first key was
    // `ratio-limit` before it was renamed.
    let ratio = d.dict("seed_ratio_limit").or_else(|| d.dict("ratio_limit"));
    let mode = |d: &Option<Keys<'_, '_>>, key: &str| {
        d.as_ref().and_then(|d| d.int(key)).unwrap_or_default()
    };
    t.seed_limits = match mode(&ratio, "ratio_mode") {
        1 => ratio.as_ref().map(|r| {
            ratio_limit(
                r.number("seed_ratio_limit")
                    .or_else(|| r.number("ratio_limit"))
                    .unwrap_or(2.0),
            )
        }),
        2 => None,
        _ => settings.seed_limits(),
    };
    let idle = d.dict("idle_limit");
    if mode(&idle, "idle_mode") == 1
        && let Some(minutes) = idle.as_ref().and_then(|i| i.int("idle_limit"))
    {
        t.not_carried.push(idle_note(minutes));
    }
}

/// What the resume data says about the torrent's files and pieces.
fn apply_files(t: &mut ClientTorrent, d: &Keys<'_, '_>, torrent: &Torrent) {
    let files = &torrent.info.files;
    let skipped = per_file(d.list("dnd"), torrent);
    let priority = per_file(d.list("priority"), torrent);
    let int = |list: &Option<Vec<Option<&Value<'_>>>>, i: usize| {
        list.as_ref()
            .and_then(|l| l[i])
            .and_then(Value::as_int)
            .unwrap_or(0)
    };
    if skipped.is_some() || priority.is_some() {
        t.file_priorities = Some(
            (0..files.len())
                .map(|i| match (int(&skipped, i), int(&priority, i)) {
                    (skip, _) if skip != 0 => 0,
                    (_, p) if p < 0 => 1,
                    (_, p) if p > 0 => 7,
                    _ => 4,
                })
                .collect(),
        );
    }
    if let Some(names) = per_file(d.list("files"), torrent) {
        for (i, name) in names.iter().enumerate() {
            if let Some(name) = name.and_then(Value::as_str).filter(|n| !n.is_empty())
                && name != files[i].path.join("/")
            {
                t.renamed.insert(i, name.to_owned());
            }
        }
    }
    t.pieces = d.dict("progress").and_then(|p| pieces(&p, torrent));
}

/// A list with one entry for each file, by the index it has here. Pad files may be left out
/// of it.
fn per_file<'d, 'a>(
    list: Option<&'d List<'a>>,
    torrent: &Torrent,
) -> Option<Vec<Option<&'d Value<'a>>>> {
    let list = list?;
    let files = &torrent.info.files;
    if list.len() == files.len() {
        return Some(list.iter().map(Some).collect());
    }
    if list.len() != files.iter().filter(|f| !f.is_pad()).count() {
        return None;
    }
    let mut rest = list.iter();
    Some(
        files
            .iter()
            .map(|f| if f.is_pad() { None } else { rest.next() })
            .collect(),
    )
}

/// Which pieces it has: those it has every block of.
fn pieces(progress: &Keys<'_, '_>, torrent: &Torrent) -> Option<Vec<u8>> {
    let blocks = progress
        .get("blocks")
        // The oldest versions.
        .or_else(|| progress.get("bitfield"))?
        .as_bytes()?;
    let count = torrent.info.piece_count();
    let every = |has: u8| Some(vec![has; usize::try_from(count).ok()?]);
    match blocks {
        b"all" => return every(1),
        b"none" | b"" => return every(0),
        _ => {}
    }
    let has = |block: u64| {
        usize::try_from(block / 8)
            .ok()
            .and_then(|i| blocks.get(i))
            .is_some_and(|b| b & (0x80 >> (block % 8)) != 0)
    };
    let (length, total) = (torrent.info.piece_length, torrent.info.total_length());
    Some(
        (0..count)
            .map(|p| {
                let (start, end) = (p * length, ((p + 1) * length).min(total));
                u8::from((start / BLOCK..end.div_ceil(BLOCK)).all(&has))
            })
            .collect(),
    )
}

/// Where its files are, where they go, and which have the ending of an unfinished file.
///
/// Transmission uses whichever of its two folders has the files, and the resume data names
/// both, so what is on disk here decides. When it can't be seen from here (it is under
/// another path, which the import maps later), an unfinished torrent is where those go.
fn place(
    files: &Files,
    t: &mut ClientTorrent,
    d: &Keys<'_, '_>,
    torrent: Option<&Torrent>,
    settings: &Settings,
) {
    let target = d.text("destination").map(str::to_owned);
    let unfinished = d
        .text("incomplete_dir")
        .map(str::to_owned)
        .filter(|dir| !t.complete() && Some(dir) != target.as_ref());
    let names: Vec<String> = torrent
        .iter()
        .flat_map(|x| x.info.files.iter().enumerate())
        .map(|(i, f)| {
            t.renamed
                .get(&i)
                .cloned()
                .unwrap_or_else(|| f.path.join("/"))
        })
        .collect();
    let marked = |name: &str| format!("{name}{UNFINISHED}");
    let holds = |dir: &str| {
        names.iter().any(|n| {
            let dir = Path::new(dir);
            files.exists(&dir.join(n)) || files.exists(&dir.join(marked(n)))
        })
    };
    t.save_path = match unfinished {
        Some(dir) if !target.as_deref().is_some_and(holds) => {
            t.move_completed = target;
            Some(dir)
        }
        _ => target,
    };

    if let Some(torrent) = torrent {
        crate::unfinished::mark(files, t, torrent, &names, UNFINISHED, |_, complete| {
            settings.marks_unfinished() && !complete
        });
    }
}

#[cfg(test)]
mod tests;
