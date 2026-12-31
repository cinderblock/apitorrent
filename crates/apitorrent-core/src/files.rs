//! File order and moving completed files: which setting applies to a torrent, the order
//! its files download in, and where each completed file goes.
//!
//! Both settings come from the torrent itself, else its group (found by label), else the
//! instance, like seed limits; moving asks the space too, after the group. The engine only
//! gets the result: an order of file indexes and, file by file, a path to move to.
//!
//! A setting that isn't the torrent's own moves what completes from then on. So each entry
//! remembers which of its files stay where they are ([`FileOptions::stay`]): those that were
//! moved, or that nothing moved when the torrent completed, or that someone moved since. A
//! wanted, complete file that isn't among them is due, also after a failure or a restart.

use apitorrent_text::{Text, text};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::layout::Layout;
use apitorrent_engine::storage::Placement;
use apitorrent_engine::{FileEvent, FilePieces, TorrentHandle};
use apitorrent_metainfo::Torrent;
use apitorrent_types::Settings;
use apitorrent_types::files::{FileOrder, MoveCompleted, MoveWhen, SequentialFile, TopFolder};
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::unpack::Unpack;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

use crate::automation::matcher::FileGlob;
use crate::db::{Completed, TorrentRow};
use crate::journal::{Job, Place};
use crate::{Core, CoreError, Key};
use apitorrent_media::natural::natural;

/// The file order that applies to a torrent in `group`, given its own.
pub fn effective_order(
    settings: &Settings,
    group: Option<&str>,
    own: Option<&FileOrder>,
) -> FileOrder {
    own.cloned()
        .or_else(|| {
            settings
                .groups
                .iter()
                .find(|g| Some(g.name.as_str()) == group)?
                .file_order
                .clone()
        })
        .unwrap_or_else(|| settings.file_order.clone())
}

/// The move-when-complete setting that applies to a torrent in `group`, given its own and
/// its space's.
pub fn effective_move(
    settings: &Settings,
    space: Option<&MoveCompleted>,
    group: Option<&str>,
    own: Option<&MoveCompleted>,
) -> MoveCompleted {
    own.cloned()
        .or_else(|| {
            settings
                .groups
                .iter()
                .find(|g| Some(g.name.as_str()) == group)?
                .move_completed
                .clone()
        })
        .or_else(|| space.cloned())
        .unwrap_or_else(|| settings.move_completed.clone())
}

/// One file as the order sees it.
#[derive(Debug)]
pub struct OrderFile<'a> {
    /// Its path inside the torrent, `/`-separated.
    pub path: &'a str,
    pub length: u64,
    /// Pad files and files not downloaded (priority 0) are left out of the order.
    pub wanted: bool,
}

/// The engine's file order: indexes of wanted files, first first. `None` for no
/// preference.
pub fn order_files(files: &[OrderFile<'_>], order: &FileOrder) -> Option<Vec<usize>> {
    let by_name = |a: &usize, b: &usize| {
        natural(files[*a].path)
            .cmp(&natural(files[*b].path))
            .then(a.cmp(b))
    };
    let mut wanted: Vec<usize> = (0..files.len()).filter(|&i| files[i].wanted).collect();
    match order {
        FileOrder::Off => return None,
        FileOrder::Torrent => {}
        FileOrder::Name => wanted.sort_by(by_name),
        FileOrder::SmallestFirst => {
            wanted.sort_by(|a, b| {
                files[*a]
                    .length
                    .cmp(&files[*b].length)
                    .then_with(|| by_name(a, b))
            });
        }
        FileOrder::LargestFirst => {
            wanted.sort_by(|a, b| {
                files[*b]
                    .length
                    .cmp(&files[*a].length)
                    .then_with(|| by_name(a, b))
            });
        }
        FileOrder::Manual { files: first } => {
            let place = |i: usize| {
                first
                    .iter()
                    .position(|&f| f as usize == i)
                    .unwrap_or(usize::MAX)
            };
            wanted.sort_by(|a, b| match place(*a).cmp(&place(*b)) {
                Ordering::Equal => by_name(a, b),
                other => other,
            });
        }
    }
    Some(wanted)
}

/// A [`MoveCompleted`] ready to use.
#[derive(Debug)]
pub struct Mover {
    pub when: MoveWhen,
    to: Option<PathBuf>,
    rules: Vec<(FileGlob, Option<PathBuf>)>,
}

impl Mover {
    /// `None` when the setting moves nothing. A rule that doesn't compile is skipped
    /// (settings are validated when saved, so that only happens to old stored ones).
    pub fn new(m: &MoveCompleted) -> Option<Self> {
        if !m.active() {
            return None;
        }
        let dir = |s: &str| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim()));
        Some(Self {
            when: m.when,
            to: dir(&m.to),
            rules: m
                .rules
                .iter()
                .filter_map(|r| Some((FileGlob::compile(&r.pattern).ok()?, dir(&r.to))))
                .collect(),
        })
    }

    /// Where a file goes, or `None` to leave it in place. Rules match `path`, its path
    /// inside the torrent (`/`-separated); it keeps `relative`, its path under the save
    /// directory (also `/`-separated), under its destination.
    pub fn destination(&self, path: &str, relative: &str) -> Option<PathBuf> {
        let dir = self
            .rules
            .iter()
            .find(|(glob, _)| glob.is_match(path))
            .map_or(self.to.as_ref(), |(_, to)| to.as_ref())?;
        Some(relative.split('/').fold(dir.clone(), |p, c| p.join(c)))
    }
}

/// Check a setting before it is saved: patterns compile, and destinations are absolute.
pub fn validate_move(m: &MoveCompleted) -> Result<(), Text> {
    let full = |s: &str| s.trim().is_empty() || Path::new(s.trim()).is_absolute();
    if !full(&m.to) {
        return Err(text!(
            "the destination must be a full path: {path}",
            path = m.to.trim()
        ));
    }
    for r in &m.rules {
        if r.pattern.trim().is_empty() {
            return Err(text!("a move rule needs a pattern"));
        }
        FileGlob::compile(&r.pattern)
            .map_err(|e| text!("move rule {pattern}", pattern = r.pattern; e))?;
        if !full(&r.to) {
            return Err(text!(
                "a move rule's destination must be a full path: {path}",
                path = r.to.trim()
            ));
        }
    }
    Ok(())
}

/// Only some files of an archive are downloaded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Picks {
    /// The archive's first part.
    pub archive: u32,
    /// Their paths in it.
    pub files: Vec<String>,
    /// For each of the archive's parts, the pieces that takes, and what says which files are in
    /// the archive: from one, up to another that isn't included.
    pub parts: Vec<(u32, Vec<(u32, u32)>)>,
}

/// One entry's own file settings, and the files it moved. Stored as JSON per entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[allow(clippy::struct_excessive_bools, reason = "independent choices")]
pub struct FileOptions {
    /// Its own file order; `None` follows its group's or the instance's.
    pub order: Option<FileOrder>,
    /// Files downloaded front to back, each with the byte its reader needs next.
    pub sequential: Vec<(u32, u64)>,
    /// Its own move-when-complete setting; `None` follows its group's, its space's, or the
    /// instance's.
    pub move_completed: Option<MoveCompleted>,
    /// Files that stay where they are now that they are complete, as ranges of indexes: from
    /// one, up to another that isn't included.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stay: Vec<(u32, u32)>,
    /// Its own setting for unpacking its archives; `None` follows its group's or the
    /// instance's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpack: Option<Unpack>,
    /// The password of its archives, tried before those in the settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_password: Option<String>,
    /// The archives of which only some files are wanted. All others are wanted whole, or not at
    /// all, as their priority says.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub picks: Vec<Picks>,
    /// Files moved out of the save path when they completed, and where to.
    pub moved: Vec<(u32, String)>,
    /// Each wanted file's first and last piece first.
    pub first_last: bool,
    /// Super-seeding (BEP 16).
    pub super_seed: bool,
    /// Pending sequential-all request for a magnet whose files aren't known yet; expanded
    /// into `sequential` once metadata arrives.
    pub sequential_all: bool,
    /// What a magnet's request says about [`Settings::skip_files`], until its files are
    /// known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_files: Option<bool>,
    /// Files those patterns skipped, each with its pattern. One that is wanted after all
    /// leaves the list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<(u32, String)>,
    /// What a magnet's request says about [`Settings::top_folder`], until its files are known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_folder: Option<TopFolder>,
    /// See [`apitorrent_types::TorrentDetail::top_folder_clash`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_folder_clash: Option<String>,
    /// What the client it was imported from adds to the names of unfinished files
    /// (`.!qB`, `.part`). Each file that has it loses it once complete; `None` when no
    /// file has it.
    pub unfinished_ending: Option<String>,
    /// Files a move left behind when it was cut short, and where they are. Used there until
    /// the mover brings them to their place.
    pub strays: Vec<(u32, String)>,
    /// The name it is shown under, when it isn't its own.
    pub name: Option<String>,
    /// Files that are in the folder for unfinished files until the torrent is complete, and
    /// where. Empty for torrents added while there was no such folder.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unfinished: Vec<(u32, String)>,
    /// The torrent's own folder in there, removed once it is empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unfinished_dir: Option<String>,
    /// Its files' space is reserved before they download (see
    /// [`apitorrent_types::Settings::reserve_space`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reserve: bool,
    /// The torrent it was added for, to seed the same files elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cross_seed: Option<crate::cross_seed::CrossSeed>,
}

/// `name` without the ending a client marks unfinished files with; `None` when it doesn't
/// have it.
pub(crate) fn finished_name<'a>(name: &'a str, ending: &str) -> Option<&'a str> {
    name.strip_suffix(ending).filter(|n| !n.is_empty())
}

impl FileOptions {
    /// Expand a pending `sequential_all` flag into per-file sequential entries for every
    /// wanted non-pad file. Returns whether anything changed.
    pub fn expand_sequential_all(
        &mut self,
        torrent: &apitorrent_metainfo::Torrent,
        priorities: &[u8],
    ) -> bool {
        if !self.sequential_all {
            return false;
        }
        self.sequential_all = false;
        for (i, f) in torrent.info.files.iter().enumerate() {
            if f.is_pad() || priorities.get(i).copied().unwrap_or(4) == 0 {
                continue;
            }
            let idx = u32::try_from(i).expect("fits");
            if self.sequential.iter().all(|&(g, _)| g != idx) {
                self.sequential.push((idx, 0));
            }
        }
        self.sequential.sort_unstable();
        true
    }

    /// Whether a file stays where it is, whatever the settings say.
    pub fn stays(&self, file: usize) -> bool {
        self.stay
            .iter()
            .any(|&(from, to)| (from as usize..to as usize).contains(&file))
    }

    /// Leave files where they are from now on. Returns whether anything changed.
    pub(crate) fn leave(&mut self, files: impl IntoIterator<Item = usize>) -> bool {
        let mut all = self.stay.clone();
        all.extend(files.into_iter().map(|f| {
            let f = u32::try_from(f).expect("fits");
            (f, f + 1)
        }));
        all.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::new();
        for (from, to) in all {
            match merged.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        let changed = merged != self.stay;
        if changed {
            self.stay = merged;
        }
        changed
    }

    /// Leave a torrent's files where they are if it is complete: `have` has every piece of
    /// every file it wants. Without `have`, nobody knows yet, and they stay unless it is seen
    /// downloading (see [`Core::note_completed`]). Returns whether anything changed.
    pub(crate) fn leave_complete(
        &mut self,
        torrent: &Torrent,
        priorities: &[u8],
        have: Option<&Bitfield>,
    ) -> bool {
        let files = &torrent.info.files;
        let wanted: Vec<usize> = (0..files.len())
            .filter(|&i| !files[i].is_pad() && priorities.get(i).copied().unwrap_or(4) > 0)
            .filter(|&i| self.pieces_of(i).is_none())
            .collect();
        if let Some(have) = have {
            let layout = Layout::from_info(&torrent.info);
            let complete = |&i: &usize| layout.file_pieces(i).all(|p| have.get(p));
            if !wanted.iter().all(complete) {
                return false;
            }
        }
        self.leave(wanted)
    }

    pub fn is_sequential(&self, file: usize) -> bool {
        self.sequential.iter().any(|&(f, _)| f as usize == file)
    }

    /// The pattern that skipped a file.
    pub fn skipped_by(&self, file: usize) -> Option<&str> {
        self.skipped
            .iter()
            .find(|(f, _)| *f as usize == file)
            .map(|(_, p)| p.as_str())
    }

    /// The only pieces wanted of a file, when it is part of an archive that isn't wanted whole.
    /// Such a file never completes.
    pub fn pieces_of(&self, file: usize) -> Option<&[(u32, u32)]> {
        self.picks
            .iter()
            .flat_map(|p| &p.parts)
            .find(|(f, _)| *f as usize == file)
            .map(|(_, pieces)| pieces.as_slice())
    }

    /// The same for all such files, as the engine takes it.
    pub(crate) fn wanted_pieces(&self) -> FilePieces {
        let parts = self.picks.iter().flat_map(|p| &p.parts);
        parts
            .map(|(file, pieces)| {
                let pieces = pieces.iter().map(|&(from, to)| from..to).collect();
                (*file as usize, pieces)
            })
            .collect()
    }

    /// What is wanted of the archive whose first part is `file`, when that isn't all of it.
    pub fn picks_of(&self, file: usize) -> Option<&Picks> {
        self.picks.iter().find(|p| p.archive as usize == file)
    }

    pub fn moved_to(&self, file: usize) -> Option<&str> {
        self.moved
            .iter()
            .find(|(f, _)| *f as usize == file)
            .map(|(_, p)| p.as_str())
    }

    /// Where a file is that a move left behind.
    pub fn stray_at(&self, file: usize) -> Option<&str> {
        self.strays
            .iter()
            .find(|(f, _)| *f as usize == file)
            .map(|(_, p)| p.as_str())
    }

    /// The engine's resume data for files that aren't in the save path: one entry per file,
    /// `None` when all are.
    pub fn locations(&self, files: usize) -> Option<Vec<Option<PathBuf>>> {
        if self.moved.is_empty() && self.unfinished.is_empty() && self.strays.is_empty() {
            return None;
        }
        let mut out = vec![None; files];
        for (f, p) in self
            .moved
            .iter()
            .chain(&self.unfinished)
            .chain(&self.strays)
        {
            if let Some(slot) = out.get_mut(*f as usize) {
                *slot = Some(PathBuf::from(p));
            }
        }
        Some(out)
    }

    /// Note where a file is that still has to get to its place; `None` once it is there.
    pub(crate) fn set_stray(&mut self, file: usize, at: Option<&Path>) {
        let file = u32::try_from(file).expect("fits");
        self.strays.retain(|(f, _)| *f != file);
        if let Some(at) = at {
            self.strays.push((file, at.to_string_lossy().into_owned()));
            self.strays.sort_unstable();
        }
    }

    /// Where a file is until the torrent is complete, when that isn't its final place.
    pub fn unfinished_at(&self, file: usize) -> Option<&str> {
        self.unfinished
            .iter()
            .find(|(f, _)| *f as usize == file)
            .map(|(_, p)| p.as_str())
    }

    /// Whether a wanted file of a complete torrent still has to get its own name, or to leave
    /// the folder for unfinished files. One that can't (`errors`) isn't waited for.
    pub(crate) fn settling(
        &self,
        names: Option<&[Vec<String>]>,
        priorities: &[u8],
        errors: &HashMap<usize, Text>,
    ) -> bool {
        let marked = |f: usize| {
            self.unfinished_ending
                .as_ref()
                .zip(names.and_then(|n| n.get(f)?.last()))
                .is_some_and(|(ending, name)| finished_name(name, ending).is_some())
        };
        if self.unfinished.is_empty() && self.unfinished_ending.is_none() {
            return false;
        }
        (0..priorities.len())
            .filter(|f| priorities[*f] > 0 && !errors.contains_key(f))
            .filter(|f| self.pieces_of(*f).is_none())
            .any(|f| self.unfinished_at(f).is_some() || marked(f))
    }

    /// What a file's place is to the torrent now.
    pub(crate) fn place(&self, file: usize) -> Place {
        if self.moved_to(file).is_some() {
            Place::Moved
        } else if self.unfinished_at(file).is_some() {
            Place::Unfinished
        } else {
            Place::Home
        }
    }

    /// Note a file's place in the unfinished folder; `None` once it has left it.
    pub(crate) fn set_unfinished(&mut self, file: usize, at: Option<&Path>) {
        let file = u32::try_from(file).expect("fits");
        self.unfinished.retain(|(f, _)| *f != file);
        if let Some(at) = at {
            self.unfinished
                .push((file, at.to_string_lossy().into_owned()));
            self.unfinished.sort_unstable();
        }
    }

    /// As stored; `None` when there is nothing to store.
    pub(crate) fn to_json(&self) -> Option<String> {
        (*self != Self::default())
            .then(|| serde_json::to_string(self).expect("file options serialize"))
    }

    pub(crate) fn set_moved(&mut self, file: usize, to: String) {
        let file = u32::try_from(file).expect("fits");
        self.moved.retain(|(f, _)| *f != file);
        self.moved.push((file, to));
        self.moved.sort_unstable();
    }
}

/// How often completed files are looked at again, in case an event was missed (a torrent
/// still checking when its files completed, say). Failed moves wait for a restart or a
/// change of setting instead.
const SWEEP_EVERY: Duration = Duration::from_secs(300);

impl Core {
    /// Set a torrent's own file order (`None` follows its group's or the instance's).
    pub async fn set_file_order(
        &self,
        key: &Key,
        order: Option<FileOrder>,
    ) -> Result<(), CoreError> {
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            if let Some(FileOrder::Manual { files }) = &order
                && let Some(bad) = files
                    .iter()
                    .find(|&&f| f as usize >= e.torrent.info.files.len())
            {
                return Err(CoreError::InvalidRequest(text!("no file {bad}", bad)));
            }
            e.files.order = order;
        }
        self.save_file_options(key).await?;
        self.sync_file_handling(&key.id).await;
        Ok(())
    }

    /// Fetch each wanted file's first and last piece first, or stop.
    pub async fn set_first_last(&self, key: &Key, on: bool) -> Result<(), CoreError> {
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            torrents
                .get_mut(key)
                .ok_or(CoreError::NotFound)?
                .files
                .first_last = on;
        }
        self.save_file_options(key).await?;
        self.sync_file_handling(&key.id).await;
        Ok(())
    }

    /// Super-seed the torrent (BEP 16), or stop.
    pub async fn set_super_seed(&self, key: &Key, on: bool) -> Result<(), CoreError> {
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            torrents
                .get_mut(key)
                .ok_or(CoreError::NotFound)?
                .files
                .super_seed = on;
        }
        self.save_file_options(key).await?;
        self.sync_file_handling(&key.id).await;
        Ok(())
    }

    /// Download files front to back (or stop), from the byte each reader needs next.
    pub async fn set_sequential(
        &self,
        key: &Key,
        updates: &[SequentialFile],
    ) -> Result<(), CoreError> {
        let (handle, changes) = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let others: Vec<(u32, u64)> = torrents
                .iter()
                .filter(|(k, _)| k.id == key.id && *k != key)
                .flat_map(|(_, e)| e.files.sequential.iter().copied())
                .collect();
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            let files = &e.torrent.info.files;
            let mut changes = Vec::new();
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
                e.files.sequential.retain(|&(f, _)| f != u.index);
                if u.sequential {
                    let from = u.from.min(files[i].length.saturating_sub(1));
                    e.files.sequential.push((u.index, from));
                    changes.push((i, Some(from)));
                } else if let Some(&(_, from)) = others.iter().find(|(f, _)| *f == u.index) {
                    // Another space still reads it.
                    changes.push((i, Some(from)));
                } else {
                    changes.push((i, None));
                }
            }
            e.files.sequential.sort_unstable();
            (e.handle.clone(), changes)
        };
        self.save_file_options(key).await?;
        for (file, from) in changes {
            handle.set_stream(file, from).await;
        }
        Ok(())
    }

    /// [`Core::set_sequential`] for every file of a torrent, each from its start.
    pub async fn set_all_sequential(&self, key: &Key, on: bool) -> Result<(), CoreError> {
        let updates: Vec<SequentialFile> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            (0..)
                .zip(&e.torrent.info.files)
                .filter(|(_, f)| !f.is_pad())
                .map(|(index, _)| SequentialFile {
                    index,
                    sequential: on,
                    from: 0,
                })
                .collect()
        };
        self.set_sequential(key, &updates).await
    }

    /// Set a torrent's own move-when-complete setting (`None` follows its group's, its
    /// space's, or the instance's). One that moves files moves those already complete
    /// straight away, the ones moved before too if it sends them elsewhere.
    pub async fn set_move_completed(
        &self,
        key: &Key,
        setting: Option<MoveCompleted>,
    ) -> Result<(), CoreError> {
        if let Some(m) = &setting {
            validate_move(m).map_err(CoreError::InvalidRequest)?;
            // Like a save path, a destination must be inside the space's storage roots.
            for to in std::iter::once(&m.to).chain(m.rules.iter().map(|r| &r.to)) {
                if !to.trim().is_empty() {
                    self.check_save_path(key.space, Path::new(to.trim()))?;
                }
            }
        }
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            if setting.as_ref().is_some_and(MoveCompleted::active) {
                e.files.stay.clear();
            }
            e.files.move_completed = setting;
            e.move_errors.clear();
        }
        self.save_file_options(key).await?;
        let core = self.clone();
        let key = key.clone();
        tokio::spawn(async move { core.move_files(&key, None, true).await });
        Ok(())
    }

    /// Move a finished torrent's files where the settings send completed files, although they
    /// finished before those settings, or were moved by hand since.
    pub async fn move_finished(&self, key: &Key) -> Result<(), CoreError> {
        let refuse = |why: Text| Err(CoreError::InvalidRequest(why));
        let settings = self.settings();
        let spaces = self.space_moves();
        let unfinished = || refuse(text!("it isn't complete yet"));
        if self
            .inner
            .pending
            .read()
            .expect("pending lock poisoned")
            .contains_key(key)
        {
            return unfinished();
        }
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            if e.waiting_in.is_some() {
                return refuse(text!("another client still has it"));
            }
            if e.moving {
                return refuse(text!("its files are already being moved"));
            }
            if !e.finished() {
                return unfinished();
            }
            if !self.is_primary(key) {
                return refuse(text!(
                    "its files belong to the same torrent in another space"
                ));
            }
            if !e.move_setting(&settings, spaces.get(&key.space)).active() {
                return refuse(text!("no folder is set for its completed files"));
            }
            e.files.stay.clear();
            e.move_errors.clear();
        }
        self.save_file_options(key).await?;
        let core = self.clone();
        let key = key.clone();
        tokio::spawn(async move { core.sweep_moves(Some(&key), true).await });
        Ok(())
    }

    /// The spaces' own move-when-complete settings.
    pub(crate) fn space_moves(&self) -> HashMap<SpaceId, MoveCompleted> {
        self.inner
            .spaces
            .read()
            .expect("spaces lock poisoned")
            .iter()
            .filter_map(|(id, s)| Some((*id, s.settings.move_completed.clone()?)))
            .collect()
    }

    /// Whether anything of a torrent was downloaded, rather than found in its folder when it
    /// was added.
    fn fetched(&self, key: &Key, e: &crate::Entry) -> bool {
        e.downloaded_base > 0
            || crate::entry_stats(&e.handle.stats(), key).downloaded > 0
            || self.inner.reuse.bytes_of(&key.id) > 0
    }

    /// At the start, before any torrent runs: the files of torrents that were complete, and
    /// that no setting moved then, stay. That is every complete torrent after an update from a
    /// version that didn't keep track, but for those a setting moves: they move as that
    /// version would have moved them now. `waiting`: imported and not taken over yet, so they
    /// were complete in the other client.
    pub(crate) async fn leave_completed(
        &self,
        rows: &[TorrentRow],
        options: &mut HashMap<Key, FileOptions>,
        waiting: &HashSet<Key>,
    ) -> Result<(), CoreError> {
        let settings = self.settings();
        let spaces = self.space_moves();
        let mut changed: Vec<(Key, Option<String>)> = Vec::new();
        for row in rows {
            if row.completed == Completed::NotYet || row.torrent.is_empty() {
                continue;
            }
            let key = Key::new(row.space, row.id.clone());
            let own = options.get(&key);
            if own.is_some_and(|o| !o.stay.is_empty()) {
                continue;
            }
            let setting = effective_move(
                &settings,
                spaces.get(&row.space),
                crate::settings::group_for(&settings, row.label.as_deref()),
                own.and_then(|o| o.move_completed.as_ref()),
            );
            if setting.active() && !waiting.contains(&key) {
                continue;
            }
            // One that doesn't parse is reported when it is started.
            let Ok(torrent) = Torrent::from_bytes(&row.torrent) else {
                continue;
            };
            let pieces = u32::try_from(torrent.info.piece_count()).expect("fits");
            let have = row
                .have
                .as_deref()
                .and_then(|b| Bitfield::from_bytes(b, pieces));
            let o = options.entry(key.clone()).or_default();
            let priorities = row.file_priorities.as_deref().unwrap_or_default();
            if o.leave_complete(&torrent, priorities, have.as_ref()) {
                changed.push((key, o.to_json()));
            }
        }
        if !changed.is_empty() {
            self.db(move |db| db.set_all_file_options(&changed)).await?;
        }
        Ok(())
    }

    /// Torrents that just completed: the files of those that no setting moves stay where they
    /// are. So do those of torrents whose files were all there when they were added, unless
    /// their own setting moves them, and the files a torrent has in another space than the
    /// one that has the swarm's.
    pub(crate) async fn leave_unmoved(&self, keys: &[Key]) {
        let settings = self.settings();
        let spaces = self.space_moves();
        let mut changed = Vec::new();
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            for key in keys {
                let Some(e) = torrents.get_mut(key) else {
                    continue;
                };
                let moves = self.is_primary(key)
                    && e.move_setting(&settings, spaces.get(&key.space)).active()
                    && (e.files.move_completed.is_some() || self.fetched(key, e));
                let files = e.wanted_whole();
                if !moves && e.files.leave(files) {
                    changed.push((key.clone(), e.files.to_json()));
                }
            }
        }
        self.save_stays(changed).await;
    }

    /// Torrents whose completion was unknown turn out to be unfinished: their files move when
    /// they complete.
    pub(crate) async fn forget_stays(&self, keys: &[Key]) {
        let mut changed = Vec::new();
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            for key in keys {
                if let Some(e) = torrents.get_mut(key)
                    && !e.files.stay.is_empty()
                {
                    e.files.stay.clear();
                    changed.push((key.clone(), e.files.to_json()));
                }
            }
        }
        self.save_stays(changed).await;
    }

    async fn save_stays(&self, changed: Vec<(Key, Option<String>)>) {
        if changed.is_empty() {
            return;
        }
        if let Err(e) = self.db(move |db| db.set_all_file_options(&changed)).await {
            // Told again at the next start, or by the next sweep.
            tracing::warn!(error = %e, "could not save which completed files stay where they are");
        }
    }

    pub(crate) async fn save_file_options(&self, key: &Key) -> Result<(), CoreError> {
        let json = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            e.files.to_json()
        };
        let k = key.clone();
        self.db(move |db| db.set_file_options(&k, json.as_deref()))
            .await?;
        Ok(())
    }

    /// Give a swarm its file order (the primary's setting, over the files any entry wants)
    /// and every entry's sequential files.
    pub(crate) async fn sync_file_handling(&self, id: &str) {
        self.send_file_handling(id, false).await;
    }

    /// [`Self::sync_file_handling`]. `fresh`: the swarm was just started without any, so it only
    /// needs to hear what differs from that.
    pub(crate) async fn send_file_handling(&self, id: &str, fresh: bool) {
        let settings = self.settings();
        let keys = self.keys_in_all_spaces(id);
        let (handle, order, streams, first_last, super_seed) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            let Some(swarm) = swarms.get(id) else { return };
            let Some(p) = torrents.get(&Key::new(swarm.primary, id.to_owned())) else {
                return;
            };
            let entries: Vec<&crate::Entry> = keys.iter().filter_map(|k| torrents.get(k)).collect();
            let display: Vec<String> = p
                .torrent
                .info
                .files
                .iter()
                .map(apitorrent_metainfo::FileEntry::display_path)
                .collect();
            let files: Vec<OrderFile<'_>> = p
                .torrent
                .info
                .files
                .iter()
                .enumerate()
                .map(|(i, f)| OrderFile {
                    path: &display[i],
                    length: f.length,
                    wanted: !f.is_pad()
                        && entries
                            .iter()
                            .any(|e| e.file_priorities.get(i).is_some_and(|&x| x > 0)),
                })
                .collect();
            let effective = effective_order(&settings, p.group.as_deref(), p.files.order.as_ref());
            let order = order_files(&files, &effective);
            let mut streams: Vec<(u32, u64)> = p.files.sequential.clone();
            for e in &entries {
                for &(f, from) in &e.files.sequential {
                    if streams.iter().all(|(g, _)| *g != f) {
                        streams.push((f, from));
                    }
                }
            }
            // Swarm-wide switches: on when any entry has them on.
            let first_last = entries.iter().any(|e| e.files.first_last);
            let super_seed = entries.iter().any(|e| e.files.super_seed);
            (swarm.handle.clone(), order, streams, first_last, super_seed)
        };
        if !fresh || order.is_some() {
            handle.set_file_order(order).await;
        }
        if !fresh || first_last {
            handle.set_first_last(first_last).await;
        }
        if !fresh || super_seed {
            handle.set_super_seed(super_seed).await;
        }
        for (file, from) in streams {
            handle.set_stream(file as usize, Some(from)).await;
        }
    }

    /// The instance's or a group's settings changed (`None`), or one torrent's label did:
    /// send the file order again, and move files the new settings want elsewhere.
    pub(crate) fn files_settings_changed(&self, key: Option<Key>) {
        let core = self.clone();
        tokio::spawn(async move {
            let ids: Vec<String> = match &key {
                Some(k) => vec![k.id.clone()],
                None => core
                    .inner
                    .swarms
                    .lock()
                    .expect("swarms lock poisoned")
                    .keys()
                    .cloned()
                    .collect(),
            };
            for id in &ids {
                core.sync_file_handling(id).await;
            }
            core.sweep_moves(key.as_ref(), true).await;
        });
    }

    /// Moves completed files as they complete, until shutdown.
    pub(crate) async fn mover(self) {
        let mut events = self.inner.session.file_events();
        self.sweep_moves(None, true).await;
        let mut tick = tokio::time::interval(SWEEP_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick.tick().await;
        loop {
            tokio::select! {
                ev = events.recv() => match ev {
                    Ok(e) => {
                        // Those that completed meanwhile go together, with one write to the
                        // journal.
                        let mut done: Vec<(Key, HashSet<usize>)> = Vec::new();
                        let mut missed = false;
                        let mut next = Some(e);
                        while let Some(e) = next {
                            if let Some(key) = self.primary_of(&e) {
                                match done.iter_mut().find(|(k, _)| *k == key) {
                                    Some((_, files)) => {
                                        files.insert(e.file);
                                    }
                                    None => done.push((key, HashSet::from([e.file]))),
                                }
                            }
                            next = match events.try_recv() {
                                Ok(e) => Some(e),
                                Err(TryRecvError::Lagged(_)) => {
                                    missed = true;
                                    None
                                }
                                Err(TryRecvError::Empty | TryRecvError::Closed) => None,
                            };
                        }
                        for (key, files) in done {
                            self.finish_names(&key, Some(&files), false).await;
                            self.move_files(&key, Some(&files), false).await;
                            self.leave_unfinished(&key, false).await;
                        }
                        if missed {
                            self.sweep_moves(None, false).await;
                        }
                    }
                    Err(RecvError::Lagged(_)) => self.sweep_moves(None, false).await,
                    Err(RecvError::Closed) => return,
                },
                _ = tick.tick() => {
                    self.retry_moves_for_room();
                    self.sweep_moves(None, false).await;
                }
                () = self.inner.stop.notified() => return,
            }
            if self.stopping() {
                return;
            }
        }
    }

    /// The primary entry of a torrent's swarm.
    pub(crate) fn primary_of_id(&self, id: &str) -> Option<Key> {
        self.inner
            .swarms
            .lock()
            .expect("swarms lock poisoned")
            .get(id)
            .map(|s| Key::new(s.primary, id.to_owned()))
    }

    /// The primary entry of the swarm an event is about.
    fn primary_of(&self, e: &FileEvent) -> Option<Key> {
        self.inner
            .swarms
            .lock()
            .expect("swarms lock poisoned")
            .iter()
            .find(|(_, s)| s.handle.info_hashes() == e.torrent)
            .map(|(id, s)| Key::new(s.primary, id.clone()))
    }

    /// Rename and move whatever is due, for one torrent (`only`) or every one with files to
    /// rename, files a move left behind, or completed files that don't stay where they are.
    pub(crate) async fn sweep_moves(&self, only: Option<&Key>, retry_errors: bool) {
        let settings = self.settings();
        let spaces = self.space_moves();
        let keys: Vec<Key> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let due = |k: &Key| {
                torrents.get(k).is_some_and(|e| {
                    e.files.unfinished_ending.is_some()
                        || !e.files.unfinished.is_empty()
                        || !e.files.strays.is_empty()
                        || (e.wanted_whole().iter().any(|&i| !e.files.stays(i))
                            && (e.move_setting(&settings, spaces.get(&k.space)).active()
                                || e.finished()))
                })
            };
            let swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            match only {
                Some(k) => swarms
                    .get(&k.id)
                    .filter(|s| s.primary == k.space && due(k))
                    .map(|_| k.clone())
                    .into_iter()
                    .collect(),
                None => swarms
                    .iter()
                    .map(|(id, s)| Key::new(s.primary, id.clone()))
                    .filter(due)
                    .collect(),
            }
        };
        for key in keys {
            if self.stopping() {
                return;
            }
            self.bring_strays(&key, retry_errors).await;
            self.finish_names(&key, None, retry_errors).await;
            self.move_files(&key, None, retry_errors).await;
            self.leave_unfinished(&key, retry_errors).await;
        }
    }

    /// Whether the mover may touch an entry's files now: the swarm uses them, nothing else
    /// is moving them, and no other client still has them.
    fn movable<'a>(
        &self,
        torrents: &'a HashMap<Key, crate::Entry>,
        key: &Key,
    ) -> Option<&'a crate::Entry> {
        torrents
            .get(key)
            .filter(|e| self.is_primary(key) && !e.moving && e.waiting_in.is_none())
    }

    /// Bring files a move left behind to their place. Files that failed before are left
    /// alone unless `retry_errors`.
    async fn bring_strays(&self, key: &Key, retry_errors: bool) {
        let _turn = self.inner.move_lock.lock().await;
        let lock = self.files_lock(&key.id);
        let _files = lock.lock().await;
        let (handle, torrent, jobs) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let Some(e) = self.movable(&torrents, key) else {
                return;
            };
            if e.files.strays.is_empty() {
                return;
            }
            let places = Self::entry_places(e, &e.save_path);
            let jobs: Vec<Job> = e
                .files
                .strays
                .iter()
                .map(|(i, at)| (*i as usize, at))
                .filter(|(i, _)| retry_errors || !e.move_errors.contains_key(i))
                .filter_map(|(i, at)| {
                    Some(Job {
                        file: i,
                        from: PathBuf::from(at),
                        to: places.get(i)?.clone(),
                        place: e.files.place(i),
                        name: None,
                    })
                })
                .collect();
            (e.handle.clone(), e.torrent.clone(), jobs)
        };
        let placements = {
            let h = handle.clone();
            tokio::task::spawn_blocking(move || h.placements())
                .await
                .unwrap_or_default()
        };
        // A deselected file is in the held area, and comes back through where it was.
        let jobs: Vec<Job> = jobs
            .into_iter()
            .filter(|j| placements.get(j.file) == Some(&Placement::Save))
            .collect();
        self.move_each(
            key,
            &handle,
            &torrent,
            jobs,
            "brought a file to its place after a move that was cut short",
        )
        .await;
    }

    /// Give completed files their own names, where the client the torrent was imported from
    /// had marked them as unfinished: files `only` (they just completed), or every file.
    /// Files that failed before are left alone unless `retry_errors`.
    async fn finish_names(&self, key: &Key, only: Option<&HashSet<usize>>, retry_errors: bool) {
        // Like `move_files`: never alongside another move.
        let _turn = self.inner.move_lock.lock().await;
        let lock = self.files_lock(&key.id);
        let _files = lock.lock().await;
        let (handle, torrent, jobs) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let Some(e) = self.movable(&torrents, key) else {
                return;
            };
            let (Some(ending), Some(names)) = (&e.files.unfinished_ending, &e.file_paths) else {
                return;
            };
            let places = Self::entry_places(e, &e.save_path);
            let jobs: Vec<Job> = names
                .iter()
                .enumerate()
                .filter(|(i, _)| only.is_none_or(|f| f.contains(i)))
                .filter(|(i, _)| e.files.moved_to(*i).is_none() && e.files.stray_at(*i).is_none())
                .filter(|(i, _)| retry_errors || !e.move_errors.contains_key(i))
                .filter_map(|(file, name)| {
                    let own = own_name(name, ending)?;
                    // Only its name changes: it stays in its folder.
                    let from = places.get(file)?.clone();
                    Some(Job {
                        file,
                        to: from.with_file_name(own.last()?),
                        from,
                        place: e.files.place(file),
                        name: Some(own),
                    })
                })
                .collect();
            (e.handle.clone(), e.torrent.clone(), jobs)
        };
        if jobs.is_empty() {
            return;
        }
        let Some(now) = self.files_in_place(&handle, &torrent).await else {
            return;
        };
        let jobs: Vec<Job> = jobs
            .into_iter()
            .filter(|j| now.saved(j.file) && now.complete(j.file))
            .collect();
        self.move_each(
            key,
            &handle,
            &torrent,
            jobs,
            "a completed file got its own name",
        )
        .await;
    }

    /// Forget the ending of an entry's unfinished files once none has it.
    pub(crate) fn forget_ending(&self, key: &Key) {
        let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
        let Some(e) = torrents.get_mut(key) else {
            return;
        };
        let left = e.files.unfinished_ending.as_ref().is_some_and(|ending| {
            e.file_paths
                .iter()
                .flatten()
                .filter_map(|p| p.last())
                .any(|n| finished_name(n, ending).is_some())
        });
        if !left {
            e.files.unfinished_ending = None;
        }
    }

    /// Move one torrent's completed files where its setting sends them: files `only` (they
    /// just completed), or every file that doesn't stay where it is. "Whole torrent" moves
    /// nothing until every wanted file is complete. Files that failed to move before are left
    /// alone unless `retry_errors`. Once the torrent is complete, the files that are where
    /// they should be stay there.
    async fn move_files(&self, key: &Key, only: Option<&HashSet<usize>>, retry_errors: bool) {
        // Never alongside a move to another save path: that stops the engine torrent and
        // changes where every file is. One waiting its turn is swept again when it's done.
        let _turn = self.inner.move_lock.lock().await;
        let lock = self.files_lock(&key.id);
        let _files = lock.lock().await;
        let settings = self.settings();
        let spaces = self.space_moves();
        let (setting, due) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let Some(e) = self.movable(&torrents, key) else {
                return;
            };
            // Nothing completed here if every file was there already: `leave_unmoved` says so.
            if e.completed == Completed::NotYet
                && e.files.move_completed.is_none()
                && !self.fetched(key, e)
            {
                return;
            }
            let setting = e.move_setting(&settings, spaces.get(&key.space));
            let due = Mover::new(&setting)
                .map(|mover| Self::due_moves(&torrents, key, e, &mover, only, retry_errors));
            (setting, due)
        };
        if let Some(due) = due
            && !due.jobs.is_empty()
        {
            let Some(now) = self.files_in_place(&due.handle, &due.torrent).await else {
                return;
            };
            if setting.when == MoveWhen::WholeTorrent
                && !due.wanted.iter().all(|&i| now.complete(i))
            {
                return;
            }
            let jobs: Vec<Job> = due
                .jobs
                .into_iter()
                .filter(|j| now.saved(j.file) && now.complete(j.file))
                .collect();
            self.move_each(
                key,
                &due.handle,
                &due.torrent,
                jobs,
                "moved a completed file",
            )
            .await;
        }
        self.leave_settled(key, &setting).await;
    }

    /// What `mover` moves of a torrent, once it is complete.
    fn due_moves(
        torrents: &HashMap<Key, crate::Entry>,
        key: &Key,
        e: &crate::Entry,
        mover: &Mover,
        only: Option<&HashSet<usize>>,
        retry_errors: bool,
    ) -> DueMoves {
        let files = &e.torrent.info.files;
        let wanted: Vec<usize> = (0..files.len())
            .filter(|&i| {
                !files[i].is_pad()
                    && torrents
                        .iter()
                        .filter(|(k, _)| k.id == key.id)
                        .any(|(_, x)| x.wants_whole(i))
            })
            .collect();
        let current = Self::entry_paths(e);
        let laid_out = Self::laid_out_paths(e);
        let jobs: Vec<Job> = wanted
            .iter()
            .filter(|&&i| {
                mover.when == MoveWhen::WholeTorrent || only.is_none_or(|f| f.contains(&i))
            })
            .filter(|&&i| !e.files.stays(i))
            .filter(|&i| retry_errors || !e.move_errors.contains_key(i))
            .filter_map(|&i| {
                let to = e.move_destination(mover, i, &laid_out[i])?;
                // The last file to complete moves the others of a whole torrent too, which
                // may not have got their own names yet.
                let name = e
                    .files
                    .unfinished_ending
                    .as_ref()
                    .zip(e.file_paths.as_ref())
                    .and_then(|(ending, names)| own_name(names.get(i)?, ending));
                (current[i] != to).then(|| Job {
                    file: i,
                    from: current[i].clone(),
                    to,
                    place: Place::Moved,
                    name,
                })
            })
            .collect();
        DueMoves {
            handle: e.handle.clone(),
            torrent: e.torrent.clone(),
            wanted,
            jobs,
        }
    }

    /// Once a torrent is complete, the files that `setting` has no other place for stay where
    /// they are. The caller holds the torrent's file lock.
    async fn leave_settled(&self, key: &Key, setting: &MoveCompleted) {
        let mover = Mover::new(setting);
        let settled = |e: &crate::Entry| -> Vec<usize> {
            // Before its completion is noted, `leave_unmoved` is still to come.
            if !e.finished() || (mover.is_none() && e.completed == Completed::NotYet) {
                return Vec::new();
            }
            let mut files = e.wanted_whole();
            files.retain(|&i| !e.files.stays(i));
            if let Some(mover) = &mover
                && !files.is_empty()
            {
                let current = Self::entry_paths(e);
                let laid_out = Self::laid_out_paths(e);
                files.retain(|&i| {
                    e.move_destination(mover, i, &laid_out[i])
                        .is_none_or(|to| to == current[i])
                });
            }
            files
        };
        let files = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            self.movable(&torrents, key)
                .map(settled)
                .unwrap_or_default()
        };
        if files.is_empty() {
            return;
        }
        let json = {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let Some(e) = torrents.get_mut(key) else {
                return;
            };
            e.files.leave(files);
            e.files.to_json()
        };
        self.save_stays(vec![(key.clone(), json)]).await;
    }
}

/// A torrent's files that a setting moves, and what has to be complete first.
struct DueMoves {
    handle: TorrentHandle,
    torrent: Arc<Torrent>,
    /// The files that the torrent's entries want whole.
    wanted: Vec<usize>,
    jobs: Vec<Job>,
}

impl crate::Entry {
    /// Whether all of a file is wanted, so that it completes.
    pub(crate) fn wants_whole(&self, file: usize) -> bool {
        self.file_priorities.get(file).is_some_and(|&p| p > 0)
            && self.files.pieces_of(file).is_none()
    }

    /// The files it wants whole.
    pub(crate) fn wanted_whole(&self) -> Vec<usize> {
        let files = &self.torrent.info.files;
        (0..files.len())
            .filter(|&i| !files[i].is_pad() && self.wants_whole(i))
            .collect()
    }

    /// Whether everything wanted of it is here, as far as its task knows. Without any file
    /// chosen there is nothing to finish.
    pub(crate) fn finished(&self) -> bool {
        let stats = self.handle.stats();
        !stats.entries.is_empty() && stats.finished && stats.wanted_total > 0
    }

    /// The move-when-complete setting that applies to it, given its space's.
    pub(crate) fn move_setting(
        &self,
        settings: &Settings,
        space: Option<&MoveCompleted>,
    ) -> MoveCompleted {
        effective_move(
            settings,
            space,
            self.group.as_deref(),
            self.files.move_completed.as_ref(),
        )
    }

    /// Where `mover` sends a file that is laid out at `at`; `None` to leave it in place.
    fn move_destination(&self, mover: &Mover, file: usize, at: &Path) -> Option<PathBuf> {
        // Rules go by the torrent's own names, so a rename moves nothing.
        let path = self.torrent.info.files.get(file)?.display_path();
        let mut relative = at.strip_prefix(&self.save_path).map_or_else(
            |_| path.clone(),
            |r| {
                r.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            },
        );
        // It gets its own name on the way.
        if let Some(ending) = &self.files.unfinished_ending
            && let Some(own) = finished_name(&relative, ending).map(str::len)
        {
            relative.truncate(own);
        }
        mover.destination(&path, &relative)
    }
}

/// What the entries of a torrent want of it together: the highest priority that any gives each
/// file, and of the files that none wants whole, the pieces.
pub(crate) fn wanted_by<'a>(
    entries: impl Iterator<Item = &'a crate::Entry>,
) -> (Vec<u8>, FilePieces) {
    let entries: Vec<_> = entries.collect();
    let files = entries.iter().map(|e| e.file_priorities.len()).max();
    let mut priorities = vec![0; files.unwrap_or_default()];
    let mut pieces = FilePieces::new();
    for e in &entries {
        for (m, &p) in priorities.iter_mut().zip(&e.file_priorities) {
            *m = (*m).max(p);
        }
        pieces.extend(e.files.wanted_pieces().into_keys().map(|f| (f, Vec::new())));
    }
    pieces.retain(|&file, all| {
        for e in &entries {
            if e.wants_whole(file) {
                return false;
            }
            if e.file_priorities.get(file).is_some_and(|&p| p > 0) {
                let some = e.files.pieces_of(file).unwrap_or_default();
                all.extend(some.iter().map(|&(from, to)| from..to));
            }
        }
        true
    });
    (priorities, pieces)
}

impl Core {
    /// Bring a torrent's files from the folder for unfinished files to their final place,
    /// once every wanted file is complete. Files that failed to move before are left alone
    /// unless `retry_errors`.
    async fn leave_unfinished(&self, key: &Key, retry_errors: bool) {
        // Like `move_files`: never alongside another move.
        let _turn = self.inner.move_lock.lock().await;
        let lock = self.files_lock(&key.id);
        let _files = lock.lock().await;
        let (handle, torrent, wanted, jobs) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let Some(e) = self.movable(&torrents, key) else {
                return;
            };
            if e.files.unfinished.is_empty() {
                return;
            }
            let files = &e.torrent.info.files;
            let wanted: Vec<usize> = (0..files.len())
                .filter(|&i| {
                    !files[i].is_pad()
                        && torrents
                            .iter()
                            .filter(|(k, _)| k.id == key.id)
                            .any(|(_, x)| x.wants_whole(i))
                })
                .collect();
            let home = Self::laid_out_paths(e);
            let jobs: Vec<Job> = e
                .files
                .unfinished
                .iter()
                .map(|(i, at)| (*i as usize, at))
                .filter(|(i, _)| e.files.stray_at(*i).is_none())
                .filter(|(i, _)| retry_errors || !e.move_errors.contains_key(i))
                .filter_map(|(i, at)| {
                    // The last file to complete brings the others, which may not have got
                    // their own names yet.
                    let name = e
                        .files
                        .unfinished_ending
                        .as_ref()
                        .zip(e.file_paths.as_ref())
                        .and_then(|(ending, names)| own_name(names.get(i)?, ending));
                    let home = home.get(i)?;
                    Some(Job {
                        file: i,
                        from: PathBuf::from(at),
                        to: match &name {
                            Some(name) => home.with_file_name(name.last()?),
                            None => home.clone(),
                        },
                        place: Place::Home,
                        name,
                    })
                })
                .collect();
            (e.handle.clone(), e.torrent.clone(), wanted, jobs)
        };
        if jobs.is_empty() {
            return;
        }
        let Some(now) = self.files_in_place(&handle, &torrent).await else {
            return;
        };
        if !wanted.iter().all(|&i| now.complete(i)) {
            return;
        }
        let jobs: Vec<Job> = jobs
            .into_iter()
            .filter(|j| now.saved(j.file) && now.complete(j.file))
            .collect();
        self.move_each(
            key,
            &handle,
            &torrent,
            jobs,
            "brought a completed file to its final place",
        )
        .await;
    }
}

/// A file's path without the ending that marks it as unfinished; `None` when it doesn't
/// have it.
fn own_name(path: &[String], ending: &str) -> Option<Vec<String>> {
    let (last, above) = path.split_last()?;
    let own = finished_name(last, ending)?;
    Some(above.iter().cloned().chain([own.to_owned()]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_types::files::MoveRule;

    fn files<'a>(list: &'a [(&'a str, u64, bool)]) -> Vec<OrderFile<'a>> {
        list.iter()
            .map(|&(path, length, wanted)| OrderFile {
                path,
                length,
                wanted,
            })
            .collect()
    }

    #[test]
    fn orders_by_name_size_torrent_and_hand() {
        let list = [
            ("show/ep10.mkv", 300, true),
            ("show/ep2.mkv", 100, true),
            ("show/skipped.nfo", 1, false),
            ("show/ep1.mkv", 200, true),
        ];
        let f = files(&list);
        assert_eq!(order_files(&f, &FileOrder::Off), None);
        assert_eq!(order_files(&f, &FileOrder::Name), Some(vec![3, 1, 0]));
        assert_eq!(
            order_files(&f, &FileOrder::SmallestFirst),
            Some(vec![1, 3, 0])
        );
        assert_eq!(
            order_files(&f, &FileOrder::LargestFirst),
            Some(vec![0, 3, 1])
        );
        assert_eq!(order_files(&f, &FileOrder::Torrent), Some(vec![0, 1, 3]));
        assert_eq!(
            order_files(&f, &FileOrder::Manual { files: vec![0, 2] }),
            Some(vec![0, 3, 1]),
            "listed first (unwanted ones skipped), the rest by name"
        );
    }

    #[test]
    fn the_most_specific_setting_wins() {
        let mut s = crate::settings::defaults(&apitorrent_engine::SessionConfig::default());
        s.file_order = FileOrder::Name;
        s.groups.push(apitorrent_types::GroupSettings {
            name: "tv".into(),
            labels: vec!["tv".into()],
            download_rate: 0,
            upload_rate: 0,
            max_connections: 0,
            seed_limits: None,
            file_order: Some(FileOrder::SmallestFirst),
            move_completed: Some(MoveCompleted {
                enabled: true,
                to: "/public".into(),
                ..MoveCompleted::default()
            }),
            unpack: None,
        });
        assert_eq!(effective_order(&s, None, None), FileOrder::Name);
        assert_eq!(
            effective_order(&s, Some("tv"), None),
            FileOrder::SmallestFirst
        );
        assert_eq!(
            effective_order(&s, Some("tv"), Some(&FileOrder::Off)),
            FileOrder::Off
        );
        let to = |m: MoveCompleted| m.active().then_some(m.to);
        let own_place = |to: &str| MoveCompleted {
            enabled: true,
            to: to.into(),
            ..MoveCompleted::default()
        };
        let (space, own) = (own_place("/space"), own_place("/own"));
        let off = MoveCompleted::default();
        assert_eq!(to(effective_move(&s, None, None, None)), None);
        assert_eq!(
            to(effective_move(&s, None, Some("tv"), None)).as_deref(),
            Some("/public")
        );
        assert!(!effective_move(&s, None, Some("tv"), Some(&off)).active());
        s.move_completed = own_place("/server");
        assert_eq!(
            to(effective_move(&s, None, None, None)).as_deref(),
            Some("/server")
        );
        assert_eq!(
            to(effective_move(&s, Some(&space), None, None)).as_deref(),
            Some("/space")
        );
        assert!(!effective_move(&s, Some(&off), None, None).active());
        assert_eq!(
            to(effective_move(&s, Some(&space), Some("tv"), None)).as_deref(),
            Some("/public"),
            "a label says more than a space"
        );
        assert_eq!(
            to(effective_move(&s, Some(&space), Some("tv"), Some(&own))).as_deref(),
            Some("/own")
        );
    }

    #[test]
    fn files_that_stay_are_kept_as_ranges() {
        let mut o = FileOptions::default();
        assert!(!o.leave([]));
        assert!(o.leave([4, 0, 1]));
        assert_eq!(o.stay, [(0, 2), (4, 5)]);
        assert!(!o.leave([1, 4]), "they stay already");
        assert!(o.leave([2, 3]));
        assert_eq!(o.stay, [(0, 5)]);
        assert!(o.stays(0) && o.stays(4) && !o.stays(5));
        let stored: FileOptions = serde_json::from_str(&o.to_json().unwrap()).unwrap();
        assert_eq!(stored, o);
    }

    #[cfg(windows)]
    const ROOT: &str = r"C:\public";
    #[cfg(not(windows))]
    const ROOT: &str = "/public";

    #[test]
    fn rules_pick_destinations_and_keep_relative_paths() {
        let video = Path::new(ROOT).join("video");
        let m = MoveCompleted {
            enabled: true,
            to: ROOT.into(),
            when: MoveWhen::EachFile,
            rules: vec![
                MoveRule {
                    pattern: "*.nfo".into(),
                    to: String::new(),
                },
                MoveRule {
                    pattern: "*.MKV".into(),
                    to: video.to_string_lossy().into_owned(),
                },
            ],
        };
        validate_move(&m).unwrap();
        let mover = Mover::new(&m).unwrap();
        assert_eq!(
            mover.destination("Show/S01/ep1.mkv", "Show/S01/ep1.mkv"),
            Some(video.join("Show").join("S01").join("ep1.mkv"))
        );
        assert_eq!(
            mover.destination("Show/info.nfo", "Show/info.nfo"),
            None,
            "an empty rule keeps it"
        );
        assert_eq!(
            mover.destination("Show/cover.jpg", "Show/cover.jpg"),
            Some(Path::new(ROOT).join("Show").join("cover.jpg"))
        );
        let only_rules = MoveCompleted {
            to: String::new(),
            ..m.clone()
        };
        assert_eq!(
            Mover::new(&only_rules)
                .unwrap()
                .destination("a/b.jpg", "a/b.jpg"),
            None
        );
        assert!(
            Mover::new(&MoveCompleted {
                enabled: false,
                ..m.clone()
            })
            .is_none()
        );
    }

    #[test]
    fn bad_settings_are_refused() {
        let relative = MoveCompleted {
            enabled: true,
            to: "public".into(),
            ..MoveCompleted::default()
        };
        assert!(validate_move(&relative).is_err());
        let no_pattern = MoveCompleted {
            enabled: true,
            rules: vec![MoveRule::default()],
            ..MoveCompleted::default()
        };
        assert!(validate_move(&no_pattern).is_err());
    }
}
