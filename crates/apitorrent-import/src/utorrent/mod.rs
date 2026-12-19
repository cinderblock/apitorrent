//! Reading a µTorrent or BitTorrent installation, to bring its torrents into apitorrent.
//! They are one program under two names, with the same files.
//!
//! What it keeps in its settings folder:
//!
//! - `resume.dat`: a bencoded dictionary with an entry for each torrent, from the name of its
//!   `.torrent` file (or its magnet link, while it has no metadata) to everything about it.
//! - the `.torrent` files, unless it is set to keep them in a folder of their own.
//! - `settings.dat`: its settings (see [`settings`]).
//!
//! There is no official description of these files. What is read here is what several
//! independent readers of them agree on.
//!
//! Nothing here writes to its files.

pub mod discover;
pub mod settings;

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use apitorrent_bencode::{DecodeOptions, Dict, List, Value};
use apitorrent_metainfo::{Magnet, Torrent};
use apitorrent_types::ClientKind;

use crate::{ClientSettings, ClientState, ClientTorrent, Which};
pub use discover::Install;
use settings::{Goal, Settings};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{} isn't a {kind} folder: give the one with resume.dat in it", dir.display())]
    NotIts { kind: ClientKind, dir: PathBuf },
    #[error("reading {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("reading {}: {why}", path.display())]
    Format { path: PathBuf, why: String },
}

/// Its settings as it starts with, for telling which were changed.
#[must_use]
pub fn default_settings() -> ClientSettings {
    Settings::default().neutral()
}

/// What it adds to the names of unfinished files, when it is set to.
fn unfinished_ending(kind: ClientKind) -> &'static str {
    if kind == ClientKind::Bittorrent {
        ".!bt"
    } else {
        ".!ut"
    }
}

/// Read an installation of `kind`, from its settings folder.
///
/// # Errors
///
/// `dir` isn't one, or its list of torrents can't be read.
pub fn load(kind: ClientKind, dir: &Path) -> Result<ClientState, Error> {
    load_some(kind, dir, Which::All)
}

/// [`load`], with only some of its torrents.
///
/// # Errors
///
/// As [`load`].
pub fn load_some(kind: ClientKind, dir: &Path, which: Which<'_>) -> Result<ClientState, Error> {
    let install = Install::locate(dir).ok_or_else(|| Error::NotIts {
        kind,
        dir: dir.to_path_buf(),
    })?;
    let mut out = ClientState::new(kind);
    let settings = Settings::read(&install.dir).unwrap_or_else(|e| {
        out.warnings.push(format!(
            "settings.dat couldn't be read, so {kind}'s own settings and limits are taken as \
             its defaults: {e}"
        ));
        Settings::default()
    });
    out.settings = settings.neutral();
    out.label_options = settings.notes(&install.dir);

    let saved_at = crate::written_at(&install.resume());
    let bytes = read_resume(&install)?;
    for (key, item) in entries(&install, &bytes)?.iter().filter_map(entry) {
        if item
            .get_bytes(b"info")
            .is_some_and(|id| !which.has(&hex::encode(id)))
        {
            continue;
        }
        let reader = Reader {
            kind,
            install: &install,
            settings: &settings,
            item,
        };
        match reader.torrent(&key) {
            Ok(mut t) if which.has(&t.id) => {
                t.saved_at = saved_at;
                out.torrents.push(t);
            }
            Ok(_) => {}
            Err(e) => {
                // A magnet link can be long, and what it is for is at its start.
                let name: String = key.chars().take(100).collect();
                out.warnings.push(format!("{name}: {e}"));
            }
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

/// Those of `ids` that its list has.
///
/// # Errors
///
/// The list can't be read.
pub fn listed(install: &Install, ids: &[String]) -> Result<Vec<String>, Error> {
    let bytes = read_resume(install)?;
    let entries = entries(install, &bytes)?;
    let there: Vec<String> = entries
        .iter()
        .filter_map(entry)
        .filter_map(|(key, item)| match item.get_bytes(b"info") {
            Some(id) => Some(hex::encode(id)),
            None => id_by_key(install, &key),
        })
        .collect();
    Ok(ids
        .iter()
        .filter(|id| there.iter().any(|t| t.eq_ignore_ascii_case(id)))
        .cloned()
        .collect())
}

/// How many torrents its list has.
fn count(install: &Install) -> Result<usize, Error> {
    let bytes = read_resume(install)?;
    Ok(entries(install, &bytes)?.iter().filter_map(entry).count())
}

fn read_resume(install: &Install) -> Result<Vec<u8>, Error> {
    let path = install.resume();
    match std::fs::read(&path) {
        Ok(b) => Ok(b),
        // Never used for a torrent.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(b"de".to_vec()),
        Err(source) => Err(Error::Io { path, source }),
    }
}

/// The dictionary in `resume.dat`.
fn entries<'a>(install: &Install, bytes: &'a [u8]) -> Result<Dict<'a>, Error> {
    let wrong = |why: String| Error::Format {
        path: install.resume(),
        why,
    };
    match apitorrent_bencode::decode_with(bytes, &DecodeOptions::lenient()) {
        Ok(Value::Dict(d)) => Ok(d),
        Ok(_) => Err(wrong("it isn't a dictionary".to_owned())),
        Err(e) => Err(wrong(e.to_string())),
    }
}

/// A torrent's entry. The others (`.fileguard`, `rec`) are the program's own. Its id can be
/// missing: what it is named by says that it is a torrent too.
fn entry<'d, 'a>((key, value): (&'a [u8], &'d Value<'a>)) -> Option<(String, &'d Dict<'a>)> {
    let (key, item) = (text(key), value.as_dict()?);
    (item.contains_key(b"info") || key.starts_with("magnet:") || is_torrent_file(&key))
        .then(|| (key.into_owned(), item))
}

/// The id of a torrent whose entry doesn't say it: from its magnet link, or its `.torrent`
/// file.
fn id_by_key(install: &Install, key: &str) -> Option<String> {
    let hashes = if key.starts_with("magnet:") && !is_torrent_file(key) {
        Magnet::parse(key).ok()?.info_hashes
    } else {
        let settings = Settings::read(&install.dir).unwrap_or_default();
        let bytes = torrent_file(install, &settings, key).ok()?;
        Torrent::from_bytes(&bytes).ok()?.info_hashes()
    };
    hashes.get_v1().map(|h| h.to_hex())
}

/// A torrent's `.torrent` file. `key` is its name, or its path where it is kept apart.
fn torrent_file(install: &Install, settings: &Settings, key: &str) -> Result<Vec<u8>, String> {
    let name = split(key).1;
    let mut places = vec![install.dir.join(key), install.dir.join(name)];
    if let Some(dir) = settings.torrent_files() {
        places.push(Path::new(&dir).join(name));
    }
    for path in &places {
        match std::fs::read(path) {
            Ok(b) => return Ok(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("its .torrent file: {e}")),
        }
    }
    Err("its .torrent file isn't there".to_owned())
}

/// Text as it writes it: UTF-8, except that a character outside the basic plane (an emoji)
/// is the two halves of its UTF-16 form, each encoded by itself.
fn text(bytes: &[u8]) -> Cow<'_, str> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.into();
    }
    let half = |at: usize| match bytes.get(at..at + 3) {
        Some(&[0xED, b @ 0xA0..=0xBF, c @ 0x80..=0xBF]) => {
            Some(0xD000 | (u16::from(b & 0x3F) << 6) | u16::from(c & 0x3F))
        }
        _ => None,
    };
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let (mut plain, mut at) = (0, 0);
    while at < bytes.len() {
        if let Some(unit) = half(at) {
            units.extend(String::from_utf8_lossy(&bytes[plain..at]).encode_utf16());
            units.push(unit);
            at += 3;
            plain = at;
        } else {
            at += 1;
        }
    }
    units.extend(String::from_utf8_lossy(&bytes[plain..]).encode_utf16());
    String::from_utf16_lossy(&units).into()
}

/// One torrent's entry, and what it takes to read it.
struct Reader<'r, 'a> {
    kind: ClientKind,
    install: &'r Install,
    settings: &'r Settings,
    item: &'r Dict<'a>,
}

impl Reader<'_, '_> {
    fn int(&self, key: &str) -> i64 {
        self.item.get_int(key.as_bytes()).unwrap_or(0)
    }

    /// A number that counts something, so not below zero.
    fn total(&self, key: &str) -> u64 {
        u64::try_from(self.int(key)).unwrap_or(0)
    }

    /// A limit of the torrent's own; 0 and below is none.
    fn limit(&self, key: &str) -> Option<u32> {
        u32::try_from(self.int(key)).ok().filter(|&n| n > 0)
    }

    fn text(&self, key: &str) -> Option<String> {
        let t = text(self.item.get_bytes(key.as_bytes())?);
        Some(t.trim().to_owned()).filter(|t| !t.is_empty())
    }

    fn torrent(&self, key: &str) -> Result<ClientTorrent, String> {
        let id = self.item.get_bytes(b"info").map(hex::encode);
        if key.starts_with("magnet:") && !is_torrent_file(key) {
            let magnet = Magnet::parse(key).map_err(|e| e.to_string())?;
            let id = magnet
                .info_hashes
                .get_v1()
                .map(|h| h.to_hex())
                .or(id)
                .ok_or("the magnet link has no info-hash")?;
            let mut t = ClientTorrent::new(id, Vec::new());
            t.magnet = Some(key.to_owned());
            self.apply(&mut t);
            t.save_path = self.path();
            return Ok(t);
        }
        let bytes = torrent_file(self.install, self.settings, key)?;
        let torrent = Torrent::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let hashes = torrent.info_hashes();
        let v1 = hashes.get_v1().map(|h| h.to_hex());
        let v2 = hashes.get_v2().map(|h| h.to_hex());
        let id = id.or_else(|| v1.clone()).ok_or("it has no info-hash")?;
        // A v2 hash may be cut short, to the length of a v1 one.
        if v1.as_ref() != Some(&id) && !v2.is_some_and(|v2| v2.starts_with(&id)) {
            return Err("its .torrent file is for another torrent".to_owned());
        }
        let mut t = ClientTorrent::new(id, bytes);
        self.apply(&mut t);
        self.priorities(&mut t, &torrent);
        t.pieces = self.pieces(&torrent);
        self.trackers(&mut t, &torrent);
        self.place(&mut t, &torrent);
        Ok(t)
    }

    /// What needs no metadata.
    fn apply(&self, t: &mut ClientTorrent) {
        t.added_at = Some(self.int("added_on")).filter(|&n| n > 0);
        t.completed_at = Some(self.int("completed_on")).filter(|&n| n > 0);
        t.total_downloaded = self.total("downloaded");
        t.total_uploaded = self.total("uploaded");
        t.seeding_secs = self.total("seedtime");
        t.max_download_rate = Some(self.total("downspeed")).filter(|&n| n > 0);
        t.max_upload_rate = Some(self.total("upspeed")).filter(|&n| n > 0);
        t.max_connections = self
            .limit("max_connections")
            .filter(|&n| n != self.settings.peers_per_torrent());
        t.max_upload_slots = self
            .limit("ulslots")
            .filter(|&n| n != self.settings.slots_per_torrent());
        t.super_seed = self.int("superseed") != 0;
        t.first_last = self.settings.first_last();
        // -1 once it has finished.
        t.queue = u32::try_from(self.int("order")).ok();

        match self.int("started") {
            0 | 3 => t.paused = true,
            1 => t.not_carried.push(
                "started outside the queue (apitorrent's queue manages every torrent)".to_owned(),
            ),
            2 => {}
            _ => {
                t.paused = true;
                t.not_carried.push(format!(
                    "its state: {} stopped it with an error, so it comes in paused",
                    self.kind
                ));
            }
        }

        let mut labels: Vec<String> = self.text("label").into_iter().collect();
        for l in self
            .item
            .get_list(b"labels")
            .into_iter()
            .flat_map(List::iter)
        {
            let l = l.as_bytes().map(text).unwrap_or_default();
            let l = l.trim();
            if !l.is_empty() && !labels.iter().any(|have| have == l) {
                labels.push(l.to_owned());
            }
        }
        if !labels.is_empty() {
            t.label = Some(labels.remove(0));
        }
        if !labels.is_empty() {
            t.not_carried
                .push(format!("more labels: {}", labels.join(", ")));
        }

        let goal = if self.int("override_seedsettings") == 0 {
            self.settings.goal()
        } else {
            Goal {
                ratio: self.int("wanted_ratio"),
                seconds: self.int("wanted_seedtime"),
                seeds: self.int("wanted_seednum"),
            }
        };
        if self.settings.stops_at_goal() {
            match goal.limits() {
                Ok(limits) => t.seed_limits = limits,
                Err(note) => t.not_carried.push(note),
            }
        }
        if self.text("run_program").is_some() {
            t.not_carried
                .push("a program it runs when it finishes".to_owned());
        }
    }

    /// Which files it skips, and which go first. With pad files between them (v2 and hybrid
    /// torrents), every other byte is a pad file's, even where the `.torrent` has none.
    fn priorities(&self, t: &mut ClientTorrent, torrent: &Torrent) {
        let Some(bytes) = self.item.get_bytes(b"prio") else {
            return;
        };
        let files = &torrent.info.files;
        let real = files.iter().filter(|f| !f.is_pad()).count();
        let each = |step: usize| {
            let mut rest = bytes.iter().step_by(step);
            files
                .iter()
                .map(|f| {
                    if f.is_pad() {
                        4
                    } else {
                        rest.next().map_or(4, |&p| priority(p))
                    }
                })
                .collect()
        };
        t.file_priorities = if bytes.len() == files.len() {
            Some(bytes.iter().map(|&p| priority(p)).collect())
        } else if bytes.len() == real {
            Some(each(1))
        } else if bytes.len().div_ceil(2) == real {
            Some(each(2))
        } else {
            // Nothing is fetched that was skipped there.
            t.paused = true;
            t.not_carried.push(
                "which files it skips: they can't be told apart, so it comes in paused".to_owned(),
            );
            None
        };
    }

    /// Which pieces it has: a bit for each, the lowest of a byte first. `hashed` says which
    /// of those have been checked.
    fn pieces(&self, torrent: &Torrent) -> Option<Vec<u8>> {
        let count = usize::try_from(torrent.info.piece_count()).ok()?;
        let bits = |key: &[u8]| {
            self.item
                .get_bytes(key)
                .filter(|b| b.len() >= count.div_ceil(8))
        };
        let have = bits(b"have")?;
        let hashed = bits(b"hashed").unwrap_or(have);
        Some(
            (0..count)
                .map(|i| (have[i / 8] & hashed[i / 8]) >> (i % 8) & 1)
                .collect(),
        )
    }

    fn trackers(&self, t: &mut ClientTorrent, torrent: &Torrent) {
        let Some(list) = self.item.get_list(b"trackers") else {
            return;
        };
        let url = |v: &Value<'_>| {
            v.as_bytes()
                .map(|b| text(b).trim().to_owned())
                .filter(|u| !u.is_empty())
        };
        let tiers: Vec<Vec<String>> = list
            .iter()
            .map(|v| match v.as_list() {
                Some(tier) => tier.iter().filter_map(url).collect(),
                None => url(v).into_iter().collect(),
            })
            .filter(|tier: &Vec<String>| !tier.is_empty())
            .collect();
        // Its list is flat, so the same trackers say nothing about the tiers.
        let flat = |tiers: &[Vec<String>]| {
            let mut all: Vec<String> = tiers.iter().flatten().cloned().collect();
            all.sort_unstable();
            all.dedup();
            all
        };
        if flat(&tiers) != flat(&torrent.trackers) {
            t.trackers = Some(tiers);
        }
    }

    /// Where it keeps the torrent: its folder, or its only file.
    fn path(&self) -> Option<String> {
        let path = self.text("path")?;
        Some(if is_absolute(&path) {
            path
        } else {
            self.install.dir.join(path).to_string_lossy().into_owned()
        })
    }

    /// Where its files are, what they are called, and where they go once it finishes.
    fn place(&self, t: &mut ClientTorrent, torrent: &Torrent) {
        let Some(path) = self.path() else { return };
        let (save, root) = split(&path);
        let files = &torrent.info.files;
        let mut names: Vec<String> = files.iter().map(|f| f.path.join("/")).collect();
        let mut elsewhere = 0u32;
        if torrent.info.is_single_file() {
            root.clone_into(&mut names[0]);
        } else {
            for (name, f) in names.iter_mut().zip(files) {
                *name = std::iter::once(root)
                    .chain(f.path.iter().skip(1).map(String::as_str))
                    .collect::<Vec<_>>()
                    .join("/");
            }
            for (i, target) in self.targets() {
                let Some(name) = names.get_mut(i) else {
                    continue;
                };
                if !is_absolute(&target) {
                    *name = format!("{root}/{}", target.replace('\\', "/"));
                } else if let Some(rest) = under(save, &target) {
                    *name = rest;
                } else {
                    elsewhere += 1;
                }
            }
        }
        for (i, (name, f)) in names.iter().zip(files).enumerate() {
            if !f.is_pad() && *name != f.path.join("/") {
                t.renamed.insert(i, name.clone());
            }
        }
        t.save_path = Some(save.to_owned());
        if elsewhere > 0 {
            // They would look missing here, and be fetched again.
            t.paused = true;
            t.pieces = None;
            t.not_carried.push(format!(
                "{elsewhere} of its files {} in a folder apart from the others, so it comes in \
                 paused",
                if elsewhere == 1 { "is" } else { "are" }
            ));
        }
        self.unfinished(t, torrent, &names);
        self.without_skipped(t, torrent, &names);
        if !t.complete() {
            t.move_completed = self
                .settings
                .move_completed(save, t.label.as_deref())
                .filter(|to| !same_path(to, save));
        }
    }

    /// The files it moved or renamed: the index, and the path, which unless it is absolute is
    /// in the torrent's own folder.
    fn targets(&self) -> Vec<(usize, String)> {
        self.item
            .get_list(b"targets")
            .into_iter()
            .flat_map(List::iter)
            .filter_map(|target| {
                let mut parts = target.as_list()?.iter();
                let index = usize::try_from(parts.next()?.as_int()?).ok()?;
                let path: Vec<_> = parts.filter_map(Value::as_bytes).map(text).collect();
                (!path.is_empty()).then(|| (index, path.join("/")))
            })
            .collect()
    }

    /// Mark the files that have the ending of an unfinished one. `suffixes` says which do, a
    /// bit for each; versions without it go by the setting.
    fn unfinished(&self, t: &mut ClientTorrent, torrent: &Torrent, names: &[String]) {
        let suffixes = self.item.get_bytes(b"suffixes");
        crate::unfinished::mark(
            t,
            torrent,
            names,
            unfinished_ending(self.kind),
            |i, complete| match suffixes {
                Some(bits) => bits.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 != 0),
                None => self.settings.marks_unfinished() && !complete,
            },
        );
    }

    /// Forget the pieces that reach into a skipped file that isn't there: it keeps that part
    /// in a file of its own (`~uTorrentPartFile_…`), which nothing here reads.
    fn without_skipped(&self, t: &mut ClientTorrent, torrent: &Torrent, names: &[String]) {
        let (Some(priorities), Some(pieces), Some(save)) =
            (&t.file_priorities, &mut t.pieces, &t.save_path)
        else {
            return;
        };
        let length = torrent.info.piece_length.max(1);
        for ((f, name), &priority) in torrent.info.files.iter().zip(names).zip(priorities) {
            if priority != 0 || f.length == 0 || f.is_pad() {
                continue;
            }
            let at = Path::new(save).join(name);
            let marked = format!("{name}{}", unfinished_ending(self.kind));
            if at.exists() || Path::new(save).join(marked).exists() {
                continue;
            }
            let (Ok(first), Ok(end)) = (
                usize::try_from(f.offset / length),
                usize::try_from(f.end().div_ceil(length)),
            ) else {
                continue;
            };
            if let Some(span) = pieces.get_mut(first..end) {
                span.fill(0);
            }
        }
    }
}

/// Its 0 to 15 (with 8 in the middle), and 128 for skipped too, as libtorrent's 0 to 7.
fn priority(theirs: u8) -> u8 {
    match theirs {
        1..=7 => 1,
        8 => 4,
        9..=15 => 7,
        _ => 0,
    }
}

fn is_torrent_file(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("torrent"))
}

/// Absolute on the machine it ran on, which may not be this one's kind.
fn is_absolute(path: &str) -> bool {
    path.starts_with(['/', '\\']) || has_drive(path)
}

/// Whether this is `C:\…`, which says it is a Windows path.
fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [d, b':', b'/' | b'\\', ..] if d.is_ascii_alphabetic())
}

/// A path's folder, and the name in it. A `\` is part of a name where `/` separates.
fn split(path: &str) -> (&str, &str) {
    let separators: &[char] = if path.starts_with('/') {
        &['/']
    } else {
        &['/', '\\']
    };
    let path = path.trim_end_matches(separators);
    let Some(at) = path.rfind(separators) else {
        return ("", path);
    };
    let (folder, name) = (&path[..at], &path[at + 1..]);
    // The top of a drive, or of everything, keeps its separator.
    if folder.is_empty() || folder.ends_with(':') {
        (&path[..=at], name)
    } else {
        (folder, name)
    }
}

/// `path` from `folder` on, with `/` separators, when it is in there.
fn under(folder: &str, path: &str) -> Option<String> {
    let (folder, path) = (folder.replace('\\', "/"), path.replace('\\', "/"));
    let start = path.get(..folder.len())?;
    let same = if has_drive(&path) {
        start.eq_ignore_ascii_case(&folder)
    } else {
        start == folder
    };
    let rest = &path[folder.len()..];
    (same && (folder.ends_with('/') || rest.starts_with('/')))
        .then(|| rest.trim_start_matches('/').to_owned())
        .filter(|r| !r.is_empty())
}

fn same_path(a: &str, b: &str) -> bool {
    let plain = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_owned();
    let (a, b) = (plain(a), plain(b));
    a == b || (has_drive(&a) && a.eq_ignore_ascii_case(&b))
}

#[cfg(test)]
mod tests;
