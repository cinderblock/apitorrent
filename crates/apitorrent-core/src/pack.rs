//! Making one torrent of several a space already has: a season pack of single episodes.
//!
//! Their files are hard-linked into a folder of the pack's own (or cloned, or copied when
//! that was asked for), so the torrents they come from go on as before. The rest is making a
//! torrent of that folder, as [`crate::create`] does for any other. When that fails or is
//! cancelled, what was put in the folder goes again.

use apitorrent_text::text;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use apitorrent_engine::fileid::identity;
use apitorrent_engine::layout::Layout;
use apitorrent_engine::storage::Placement;
use apitorrent_metainfo::{Torrent, Version};
use apitorrent_types::create::{CreateTorrentRequest, TorrentFormat};
use apitorrent_types::pack::{CreatePackRequest, PackOrigin, PackPreview, PackTorrent};
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::{Job, JobKind, TorrentId};

use crate::create::{Plan, Stop, Until, invalid};
use crate::episode::{self, Episode};
use crate::jobs::Progress;
use crate::{Core, CoreError, Entry, Key, library, storage};

/// More torrents than any pack has.
const MAX_TORRENTS: usize = 5000;

const COPY_BUFFER: usize = 1024 * 1024;

const VIDEO: [&str; 15] = [
    "mkv", "mp4", "avi", "m4v", "ts", "m2ts", "mov", "wmv", "webm", "mpg", "mpeg", "ogm", "flv",
    "divx", "vob",
];
/// Subtitles and separate sound tracks: they belong to the video beside them.
const WITH_VIDEO: [&str; 13] = [
    "srt", "ass", "ssa", "sub", "idx", "sup", "vtt", "mka", "mks", "ac3", "eac3", "dts", "aac",
];
/// The parts of a disc, which is nothing without all of its files.
const DISC: [&str; 5] = ["ifo", "bup", "bdmv", "mpls", "clpi"];

fn ending(path: &[String]) -> String {
    path.last()
        .and_then(|name| name.rsplit_once('.'))
        .map_or_else(String::new, |(_, e)| e.to_lowercase())
}

/// A sample clip, by its name or its folder's.
fn is_sample(path: &[String]) -> bool {
    path.iter().skip(1).chain(path.last()).any(|part| {
        episode::without_ending(part)
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.eq_ignore_ascii_case("sample"))
    })
}

/// Which of a torrent's files only come along with what it is about: with a video in it,
/// everything but the videos and what plays with them.
fn extras(paths: &[&[String]]) -> Vec<bool> {
    let endings: Vec<String> = paths.iter().map(|p| ending(p)).collect();
    let video = |i: usize| VIDEO.contains(&endings[i].as_str()) && !is_sample(paths[i]);
    let disc = endings.iter().any(|e| DISC.contains(&e.as_str()));
    if disc || !(0..paths.len()).any(video) {
        return vec![false; paths.len()];
    }
    (0..paths.len())
        .map(|i| !(video(i) || (WITH_VIDEO.contains(&endings[i].as_str()) && !is_sample(paths[i]))))
        .collect()
}

/// A file of a torrent the pack is made of.
struct Part {
    /// Where it is now.
    from: PathBuf,
    /// Its path in its own torrent, whose first component is the torrent's name.
    path: Vec<String>,
    length: u64,
    extra: bool,
    /// All of it is there, in the save path.
    present: bool,
}

/// A torrent the pack may be made of.
struct Member {
    id: TorrentId,
    torrent: Arc<Torrent>,
    parts: Vec<Part>,
    episode: Option<Episode>,
    /// The folder its file or folder is in.
    folder: PathBuf,
    trackers: Vec<Vec<String>>,
    label: Option<String>,
    added_at: i64,
}

impl Member {
    fn name(&self) -> &str {
        &self.torrent.info.name
    }

    fn main(&self) -> impl Iterator<Item = &Part> {
        self.parts.iter().filter(|p| !p.extra)
    }

    fn complete(&self) -> bool {
        self.main().all(|p| p.present) && self.main().next().is_some()
    }

    /// Its files can go straight into the pack's folder.
    fn fits_flat(&self) -> bool {
        self.main().all(|p| p.path.len() == 1)
            || (self.main().all(|p| p.path.len() == 2)
                && self
                    .main()
                    .any(|p| VIDEO.contains(&ending(&p.path).as_str())))
    }
}

/// The files of a pack: where each is, and its path in the pack's folder.
type Files = Vec<(PathBuf, Vec<String>, u64)>;

/// Lay out the pack: its videos side by side when their names allow it, and otherwise each
/// torrent in a folder of its own, as it came.
fn lay_out(members: &[Member], extras: bool) -> Result<Files, CoreError> {
    let taken = |m: &Member, flat: bool| -> Files {
        m.parts
            .iter()
            .filter(|p| extras || !p.extra)
            .map(|p| {
                let path = if flat {
                    p.path[p.path.len() - 1..].to_vec()
                } else {
                    p.path.clone()
                };
                (p.from.clone(), path, p.length)
            })
            .collect()
    };
    // Two names that differ only in case are one file on Windows and macOS.
    let clash = |files: &Files| {
        let mut seen = HashSet::new();
        files
            .iter()
            .find(|(_, path, _)| !seen.insert(path.join("/").to_lowercase()))
            .map(|(_, path, _)| path.join("/"))
    };
    if !extras && members.iter().all(Member::fits_flat) {
        let files: Files = members.iter().flat_map(|m| taken(m, true)).collect();
        if clash(&files).is_none() {
            return Ok(files);
        }
    }
    let files: Files = members.iter().flat_map(|m| taken(m, false)).collect();
    match clash(&files) {
        None => Ok(files),
        Some(path) => Err(invalid(text!(
            "two of the torrents have a file named {path}: leave one of them out",
            path
        ))),
    }
}

/// Of several releases of the same episode, the one to use: the finished one, then the one
/// that was fixed most, then the newest. Everything else that is finished goes in.
fn pick(members: &[Member]) -> Vec<bool> {
    let rank = |m: &Member| {
        let revision = m.episode.as_ref().map_or(0, |e| e.revision);
        (m.complete(), revision, m.added_at)
    };
    let mut best: HashMap<(Option<u32>, &[u32]), usize> = HashMap::new();
    for (i, m) in members.iter().enumerate() {
        let Some(e) = &m.episode else { continue };
        let of = best.entry((e.season, &e.episodes)).or_insert(i);
        if rank(m) > rank(&members[*of]) {
            *of = i;
        }
    }
    let best: HashSet<usize> = best.into_values().collect();
    members
        .iter()
        .enumerate()
        .map(|(i, m)| m.complete() && (m.episode.is_none() || best.contains(&i)))
        .collect()
}

/// The most common of `all`, the first of several.
fn most_common<T: PartialEq>(all: impl Iterator<Item = T>) -> Vec<(T, u32)> {
    let mut counted: Vec<(T, u32)> = Vec::new();
    for x in all {
        match counted.iter_mut().find(|(y, _)| *y == x) {
            Some((_, n)) => *n += 1,
            None => counted.push((x, 1)),
        }
    }
    counted.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    counted
}

fn preview(members: &[Member], fallback: &Path, allowed: impl Fn(&Path) -> bool) -> PackPreview {
    let picks = pick(members);
    let mut chosen: Vec<&Member> = members
        .iter()
        .zip(&picks)
        .filter_map(|(m, p)| p.then_some(m))
        .collect();
    if chosen.is_empty() {
        chosen = members.iter().collect();
    }
    let episodes: Option<Vec<&Episode>> = chosen.iter().map(|m| m.episode.as_ref()).collect();
    let name = episodes
        .and_then(|e| episode::pack_name(&e))
        .unwrap_or_else(|| {
            let names: Vec<&str> = chosen
                .iter()
                .map(|m| episode::without_ending(m.name()))
                .collect();
            episode::common_start(&names)
        });
    let format = match most_common(chosen.iter().map(|m| m.torrent.info.version())).as_slice() {
        [(Version::V1, _)] => TorrentFormat::V1,
        [(Version::V2, _)] => TorrentFormat::V2,
        _ => TorrentFormat::Hybrid,
    };
    let folder = most_common(chosen.iter().map(|m| m.folder.as_path()))
        .into_iter()
        .map(|(f, _)| f)
        .find(|f| allowed(f))
        .unwrap_or(fallback);
    let origins = most_common(chosen.iter().map(|m| {
        (
            &m.trackers,
            m.torrent.info.private,
            m.torrent.info.source.as_ref(),
        )
    }))
    .into_iter()
    .map(|((trackers, private, source), torrents)| PackOrigin {
        trackers: trackers.clone(),
        private,
        source: source.cloned(),
        torrents,
    })
    .collect();
    PackPreview {
        name,
        save_path: folder.to_string_lossy().into_owned(),
        format,
        torrents: members
            .iter()
            .zip(picks)
            .map(|(m, picked)| PackTorrent {
                id: m.id.clone(),
                name: m.name().to_owned(),
                season: m.episode.as_ref().and_then(|e| e.season),
                episodes: m
                    .episode
                    .as_ref()
                    .map(|e| e.episodes.clone())
                    .unwrap_or_default(),
                size: m.main().map(|p| p.length).sum(),
                extras: u32::try_from(m.parts.len() - m.main().count()).unwrap_or(u32::MAX),
                complete: m.complete(),
                picked,
            })
            .collect(),
        origins,
    }
}

/// The folder of a pack that isn't finished. Dropped before [`PackFolder::keep`], it removes
/// what it made.
pub(crate) struct PackFolder {
    /// The files and folders made here, in the order they were.
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    /// The files other torrents have as well.
    linked: HashSet<PathBuf>,
    /// What can't be linked: from, to, and its size.
    to_copy: Vec<(PathBuf, PathBuf, u64)>,
    label: Option<String>,
    /// The torrents the pack has every file of.
    replaces: Vec<TorrentId>,
    kept: bool,
}

impl Drop for PackFolder {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        for f in &self.files {
            if let Err(e) = std::fs::remove_file(f) {
                tracing::warn!(file = %f.display(), error = %e, "could not remove a file of a pack that wasn't made");
            }
        }
        // Only empty ones go.
        for d in self.dirs.iter().rev() {
            let _ = std::fs::remove_dir(d);
        }
    }
}

fn cannot_read(path: &Path, e: &io::Error) -> CoreError {
    invalid(text!("can't read {path}", path = path.display(); e))
}

impl PackFolder {
    /// Make `dir`, and link every file that can be into it.
    fn link(dir: &Path, files: &Files) -> Result<Self, CoreError> {
        let mut folder = Self {
            files: Vec::new(),
            dirs: Vec::new(),
            linked: HashSet::new(),
            to_copy: Vec::new(),
            label: None,
            replaces: Vec::new(),
            kept: false,
        };
        let at = |path: &[String]| path.iter().fold(dir.to_path_buf(), |p, part| p.join(part));
        let planned: HashMap<PathBuf, &Path> = files
            .iter()
            .map(|(from, path, _)| (at(path), from.as_path()))
            .collect();
        folder.check_free(dir, &planned)?;
        for (from, path, length) in files {
            let to = at(path);
            // A link to the file, not to a symlink that leads to it.
            let from = std::fs::canonicalize(from).map_err(|e| cannot_read(from, &e))?;
            if folder.linked.contains(&to) {
                continue;
            }
            folder.make_dir(to.parent().expect("inside the pack's folder"))?;
            match library::materialize(&from, &to, true, false) {
                Some(how) => {
                    folder.files.push(to.clone());
                    if how.shared() {
                        folder.linked.insert(to);
                    }
                }
                None => folder.to_copy.push((from, to, *length)),
            }
        }
        Ok(folder)
    }

    /// Refuse a folder that is there already, unless everything in it is what would be linked
    /// there: a pack that was cut short by a crash.
    fn check_free(
        &mut self,
        dir: &Path,
        planned: &HashMap<PathBuf, &Path>,
    ) -> Result<(), CoreError> {
        let exists = || {
            invalid(text!(
                "{dir} already exists: choose another name or folder",
                dir = dir.display()
            ))
        };
        match std::fs::symlink_metadata(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(cannot_read(dir, &e)),
            Ok(m) if !m.is_dir() => return Err(exists()),
            Ok(_) => {}
        }
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).map_err(|e| cannot_read(&d, &e))? {
                let entry = entry.map_err(|e| cannot_read(&d, &e))?;
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    stack.push(path);
                    continue;
                }
                let same = planned.get(&path).is_some_and(|from| {
                    matches!((identity(from), identity(&path)), (Ok(a), Ok(b)) if a.same_file(&b))
                });
                if !same {
                    return Err(exists());
                }
                self.linked.insert(path);
            }
        }
        Ok(())
    }

    fn make_dir(&mut self, dir: &Path) -> Result<(), CoreError> {
        if dir.is_dir() {
            return Ok(());
        }
        if let Some(parent) = dir.parent() {
            self.make_dir(parent)?;
        }
        std::fs::create_dir(dir)
            .map_err(|e| invalid(text!("can't create {path}", path = dir.display(); e)))?;
        self.dirs.push(dir.to_path_buf());
        Ok(())
    }

    /// How much has to be copied, in bytes.
    fn unlinked(&self) -> u64 {
        self.to_copy.iter().map(|(_, _, length)| length).sum()
    }

    /// Copy what couldn't be linked.
    pub(crate) fn copy_rest(&mut self, progress: &Progress, until: &Until) -> Result<(), Stop> {
        if self.to_copy.is_empty() {
            return Ok(());
        }
        progress.bytes_phase(text!("Copying"), self.unlinked());
        for (from, to, _) in std::mem::take(&mut self.to_copy) {
            progress.working_on(&to.file_name().unwrap_or_default().to_string_lossy());
            // Listed first, so a copy that stops halfway goes too.
            self.files.push(to.clone());
            copy(&from, &to, progress, until)?;
        }
        Ok(())
    }

    pub(crate) fn is_linked(&self, path: &Path) -> bool {
        self.linked.contains(path)
    }

    /// The pack is made: its folder stays. The label it gets, and the torrents it has every
    /// file of.
    pub(crate) fn keep(mut self) -> (Option<String>, Vec<TorrentId>) {
        self.kept = true;
        (self.label.take(), std::mem::take(&mut self.replaces))
    }
}

fn copy(from: &Path, to: &Path, progress: &Progress, until: &Until) -> Result<(), Stop> {
    let failed = |e: io::Error| Stop::Failed(text!("can't copy {from}", from = from.display(); e));
    let mut source = File::open(from).map_err(failed)?;
    let mut target = File::create_new(to).map_err(failed)?;
    let mut buffer = vec![0; COPY_BUFFER];
    loop {
        if until.now() {
            return Err(Stop::Cancelled);
        }
        let n = match source.read(&mut buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n.map_err(failed)?,
        };
        if n == 0 {
            return Ok(());
        }
        target.write_all(&buffer[..n]).map_err(failed)?;
        progress.bytes(n as u64);
    }
}

/// In the units people know disks by.
fn shown_size(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss, reason = "rounded for reading")]
    let (mut n, mut unit) = (bytes as f64, "B");
    for next in ["kB", "MB", "GB", "TB"] {
        if n < 1000.0 {
            break;
        }
        (n, unit) = (n / 1000.0, next);
    }
    if unit == "B" {
        format!("{bytes} B")
    } else {
        format!("{n:.1} {unit}")
    }
}

/// What is read of a torrent while the torrents are locked.
struct Snapshot {
    member: Member,
    handle: apitorrent_engine::TorrentHandle,
    /// `None` for the entry whose files are the engine's own.
    placed: Option<Vec<bool>>,
    paths: Vec<PathBuf>,
}

impl Core {
    fn pack_snapshot(id: &str, e: &Entry, primary: bool) -> Snapshot {
        let episode = episode::parse(&e.torrent.info.name).or_else(|| episode::parse(e.name()));
        Snapshot {
            member: Member {
                id: id.to_owned(),
                torrent: Arc::clone(&e.torrent),
                parts: Vec::new(),
                episode,
                folder: e.save_path.clone(),
                trackers: e.trackers.clone(),
                label: e.label.clone(),
                added_at: e.added_at,
            },
            handle: e.handle.clone(),
            placed: (!primary).then(|| e.placed.clone()),
            paths: Self::entry_paths(e),
        }
    }

    /// The space's torrents a pack of `ids` is made of: these, or for a single episode, all of
    /// its season that belong with it.
    async fn pack_members(
        &self,
        space: SpaceId,
        ids: &[TorrentId],
        siblings: bool,
    ) -> Result<Vec<Member>, CoreError> {
        if ids.is_empty() {
            return Err(invalid(text!("no torrents given")));
        }
        if ids.len() > MAX_TORRENTS {
            return Err(invalid(text!(
                "a pack can have at most {most} torrents",
                most = MAX_TORRENTS
            )));
        }
        let mut wanted: Vec<TorrentId> = Vec::new();
        let mut seen = HashSet::new();
        wanted.extend(ids.iter().filter(|id| seen.insert(*id)).cloned());
        if siblings && let [one] = wanted.as_slice() {
            wanted = self.season_of(space, one)?;
        }
        let snapshots: Vec<Snapshot> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let swarms = self.inner.swarms.lock().expect("swarms lock poisoned");
            wanted
                .iter()
                .map(|id| {
                    let e = torrents
                        .get(&Key::new(space, id.clone()))
                        .ok_or(CoreError::NotFound)?;
                    let primary = swarms.get(id).is_some_and(|s| s.primary == space);
                    Ok(Self::pack_snapshot(id, e, primary))
                })
                .collect::<Result<_, CoreError>>()?
        };
        let mut members = Vec::with_capacity(snapshots.len());
        for s in snapshots {
            let have = s.handle.have().await;
            members.push(read_parts(s, have.as_ref()));
        }
        members.sort_by_cached_key(|m| {
            let episode = m.episode.as_ref().map(|e| (e.season, e.episodes.clone()));
            (episode.is_none(), episode, m.name().to_lowercase())
        });
        Ok(members)
    }

    /// The torrents that are episodes of the same release of the same season as `id`, itself
    /// included.
    fn season_of(&self, space: SpaceId, id: &TorrentId) -> Result<Vec<TorrentId>, CoreError> {
        let names: Vec<(TorrentId, Arc<Torrent>)> = self
            .inner
            .torrents
            .read()
            .expect("torrents lock poisoned")
            .iter()
            .filter(|(k, _)| k.space == space)
            .map(|(k, e)| (k.id.clone(), Arc::clone(&e.torrent)))
            .collect();
        let (_, torrent) = names
            .iter()
            .find(|(other, _)| other == id)
            .ok_or(CoreError::NotFound)?;
        let Some(of) = episode::parse(&torrent.info.name) else {
            return Ok(vec![id.clone()]);
        };
        Ok(names
            .iter()
            .filter(|(_, t)| episode::parse(&t.info.name).is_some_and(|e| e.key == of.key))
            .map(|(id, _)| id.clone())
            .collect())
    }

    /// What a pack of these torrents would be. A single episode stands for all of its season
    /// that the space has.
    pub async fn preview_pack(
        &self,
        space: SpaceId,
        ids: &[TorrentId],
    ) -> Result<PackPreview, CoreError> {
        let members = self.pack_members(space, ids, true).await?;
        let fallback = self.download_dir(space);
        Ok(preview(&members, &fallback, |f| {
            self.check_save_path(space, f).is_ok()
        }))
    }

    /// Link the torrents' files into a folder for the pack, and start making its torrent in
    /// the background. Returns the job. Refused while another pack is being made in the
    /// space, and with [`CoreError::NeedsCopy`] when files can't be linked and `req.copy`
    /// isn't set.
    pub async fn start_pack(
        &self,
        space: SpaceId,
        req: CreatePackRequest,
    ) -> Result<Job, CoreError> {
        let name = req.name.trim();
        if let Some(problem) = crate::rename::name_problem(name) {
            return Err(invalid(problem));
        }
        let save_path = self.resolve_save_path(space, Some(&req.save_path), None)?;
        let dir = save_path.join(name);
        let plan = Plan::new(&CreateTorrentRequest {
            path: dir.to_string_lossy().into_owned(),
            format: req.format,
            piece_length: req.piece_length,
            trackers: req.trackers,
            web_seeds: req.web_seeds,
            private: req.private,
            source: req.source,
            comment: req.comment,
            seed: req.seed,
        })?;
        let members = self.pack_members(space, &req.torrents, false).await?;
        if members.len() < 2 {
            return Err(invalid(text!("a pack needs at least two torrents")));
        }
        if let Some(m) = members.iter().find(|m| !m.complete()) {
            return Err(invalid(text!(
                "{name} isn't finished: wait for it, or leave it out",
                name = m.name()
            )));
        }
        if req.extras
            && let Some(m) = members.iter().find(|m| m.parts.iter().any(|p| !p.present))
        {
            return Err(invalid(text!(
                "{name} doesn't have all its files: leave it out, or leave out the extra files",
                name = m.name()
            )));
        }
        let files = lay_out(&members, req.extras)?;
        let labels = most_common(members.iter().map(|m| &m.label));
        let label = match labels.as_slice() {
            [(label, _)] => (*label).clone(),
            _ => None,
        };
        let replaces = members
            .iter()
            .filter(|m| req.extras || m.parts.iter().all(|p| !p.extra))
            .map(|m| m.id.clone())
            .collect();

        let _starting = self.inner.pack_starting.lock().await;
        if self.inner.jobs.runs(JobKind::Pack, space) {
            return Err(CoreError::Busy(text!(
                "another pack is being made in this space: try again when it is done"
            )));
        }
        let floor = self.settings().min_free_space;
        let copying = req.copy;
        let mut folder = tokio::task::spawn_blocking(move || {
            let folder = PackFolder::link(&dir, &files)?;
            let size = folder.unlinked();
            if size > 0 && !copying {
                return Err(CoreError::NeedsCopy(text!("{size} of these files can't be linked into {save_path}, which may be on another disk: \
                     choose a folder on the same disk, or copy the files instead", size = shown_size(size), save_path = save_path.display())));
            }
            if size > 0
                && storage::available(&dir).is_ok_and(|free| free < size.saturating_add(floor))
            {
                return Err(invalid(text!("there isn't enough free disk space to copy {size}: free some, or choose another folder", size = shown_size(size))));
            }
            Ok(folder)
        })
        .await
        .expect("linking the files panicked")?;
        folder.label = label;
        folder.replaces = replaces;
        let progress = self
            .inner
            .jobs
            .start(JobKind::Pack, None, space)
            .expect("none runs, and only this starts one");
        Ok(self.run_create(space, progress, plan, Some(folder), req.seed))
    }
}

/// Fill in a torrent's files, and which of them are there.
fn read_parts(s: Snapshot, have: Option<&apitorrent_engine::bitfield::Bitfield>) -> Member {
    let mut member = s.member;
    let info = &member.torrent.info;
    let layout = Layout::from_info(info);
    let placements = s.handle.placements();
    let own: Vec<usize> = (0..info.files.len())
        .filter(|&i| !info.files[i].is_pad())
        .collect();
    let paths: Vec<&[String]> = own.iter().map(|&i| info.files[i].path.as_slice()).collect();
    let extra = extras(&paths);
    // Files that were moved when they completed, or whose torrent is in another folder now.
    if let Some(&first) = own.first()
        && let Some(folder) = s
            .paths
            .get(first)
            .and_then(|p| p.ancestors().nth(info.files[first].path.len()))
    {
        member.folder = folder.to_path_buf();
    }
    member.parts = own
        .iter()
        .zip(extra)
        .map(|(&i, extra)| {
            let f = &info.files[i];
            let placed = s
                .placed
                .as_ref()
                .is_none_or(|p| p.get(i).copied().unwrap_or(false));
            let present = placed
                && placements.get(i) == Some(&Placement::Save)
                && have.is_some_and(|h| layout.file_pieces(i).all(|p| h.get(p)));
            Part {
                from: s.paths[i].clone(),
                path: f.path.clone(),
                length: f.length,
                extra,
                present,
            }
        })
        .collect();
    member
}

#[cfg(test)]
mod tests {
    use super::*;

    use apitorrent_metainfo::{FileSource, TorrentBuilder};

    fn member(name: &str, files: &[&str]) -> Member {
        let mut b = TorrentBuilder::new(name, Version::V1).piece_length(16 * 1024);
        let inside = |f: &&str| -> Vec<String> { f.split('/').map(str::to_owned).collect() };
        let sources: Vec<Vec<String>> = if files.is_empty() {
            vec![Vec::new()]
        } else {
            files.iter().map(inside).collect()
        };
        for path in sources {
            b = b.file(FileSource {
                path,
                length: 10,
                reader: Box::new(io::repeat(1).take(10)),
                executable: false,
            });
        }
        let torrent = Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap());
        let paths: Vec<Vec<String>> = torrent.info.files.iter().map(|f| f.path.clone()).collect();
        let extra = extras(&paths.iter().map(Vec::as_slice).collect::<Vec<_>>());
        Member {
            id: name.to_owned(),
            episode: episode::parse(name),
            parts: paths
                .into_iter()
                .zip(extra)
                .map(|(path, extra)| Part {
                    from: path.iter().collect(),
                    path,
                    length: 10,
                    extra,
                    present: true,
                })
                .collect(),
            torrent,
            folder: PathBuf::from("dl"),
            trackers: Vec::new(),
            label: None,
            added_at: 0,
        }
    }

    fn paths(members: &[Member], extras: bool) -> Vec<String> {
        let files = lay_out(members, extras).unwrap();
        files.iter().map(|(_, p, _)| p.join("/")).collect()
    }

    #[test]
    fn videos_lie_side_by_side() {
        let all = [
            member("Show.S01E01.mkv", &[]),
            member(
                "Show.S01E02",
                &[
                    "Show.S01E02.mkv",
                    "Show.S01E02.srt",
                    "x.nfo",
                    "Sample/s.mkv",
                ],
            ),
        ];
        assert_eq!(
            paths(&all, false),
            ["Show.S01E01.mkv", "Show.S01E02.mkv", "Show.S01E02.srt"]
        );
        let with_extras = paths(&all, true);
        assert_eq!(with_extras.len(), 5);
        assert!(with_extras.contains(&"Show.S01E02/Sample/s.mkv".to_owned()));
    }

    #[test]
    fn folders_stay_where_names_would_clash() {
        let all = [
            member("Show.S01E01", &["video.mkv"]),
            member("Show.S01E02", &["Video.mkv"]),
        ];
        assert_eq!(
            paths(&all, false),
            ["Show.S01E01/video.mkv", "Show.S01E02/Video.mkv"]
        );
        let subs = [
            member("Show.S01E01", &["a.mkv", "Subs/en.srt"]),
            member("Show.S01E02.mkv", &[]),
        ];
        assert_eq!(
            paths(&subs, false),
            [
                "Show.S01E01/a.mkv",
                "Show.S01E01/Subs/en.srt",
                "Show.S01E02.mkv"
            ]
        );
        let twice = [member("Same.mkv", &[]), member("same.mkv", &[])];
        assert!(lay_out(&twice, false).is_err());
    }

    #[test]
    fn what_isnt_a_video_goes_in_whole() {
        let album = member("Album", &["01.flac", "cover.jpg"]);
        assert!(album.parts.iter().all(|p| !p.extra));
        let disc = member("Film", &["VIDEO_TS/A.VOB", "VIDEO_TS/A.IFO"]);
        assert!(disc.parts.iter().all(|p| !p.extra));
        let all = [album, member("Other", &["01.flac"])];
        assert_eq!(
            paths(&all, false),
            ["Album/01.flac", "Album/cover.jpg", "Other/01.flac"]
        );
    }

    #[test]
    fn the_best_release_of_an_episode_is_picked() {
        let mut unfinished = member("Show.S01E02.REPACK.1080p.WEB-GRP", &["a.mkv"]);
        unfinished.parts[0].present = false;
        let all = [
            member("Show.S01E01.1080p.WEB-GRP.mkv", &[]),
            member("Show.S01E01.PROPER.1080p.WEB-GRP.mkv", &[]),
            unfinished,
            member("Show.S01E02.1080p.WEB-GRP.mkv", &[]),
        ];
        assert_eq!(pick(&all), [false, true, false, true]);
        let p = preview(&all, Path::new("else"), |_| true);
        assert_eq!(p.name, "Show.S01.1080p.WEB-GRP");
        assert_eq!((p.save_path.as_str(), p.format), ("dl", TorrentFormat::V1));
        assert_eq!(p.origins.len(), 1);
        assert_eq!(p.origins[0].torrents, 2);
        assert_eq!(
            preview(&all, Path::new("else"), |_| false).save_path,
            "else"
        );
    }

    #[test]
    fn a_folder_that_isnt_kept_goes_again() {
        let root = tempfile::tempdir().unwrap();
        let from = root.path().join("a.mkv");
        std::fs::write(&from, b"video").unwrap();
        let dir = root.path().join("new").join("Pack");
        let files: Files = vec![(from.clone(), vec!["E1".into(), "a.mkv".into()], 5)];

        drop(PackFolder::link(&dir, &files).unwrap());
        assert!(!root.path().join("new").exists());
        assert!(from.exists());

        let folder = PackFolder::link(&dir, &files).unwrap();
        let linked = dir.join("E1").join("a.mkv");
        assert!(folder.is_linked(&linked));
        folder.keep();
        assert!(linked.exists());

        // What a crash left is used; anything else there is somebody's.
        let again = PackFolder::link(&dir, &files).unwrap();
        assert!(again.is_linked(&linked));
        drop(again);
        assert!(linked.exists(), "it wasn't made by this one");
        std::fs::write(dir.join("other.txt"), b"mine").unwrap();
        assert!(PackFolder::link(&dir, &files).is_err());
        assert!(dir.join("other.txt").exists());
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(shown_size(999), "999 B");
        assert_eq!(shown_size(1500), "1.5 kB");
        assert_eq!(shown_size(23_400_000_000), "23.4 GB");
    }
}
