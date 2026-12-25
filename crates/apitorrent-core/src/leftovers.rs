//! Files in the storage folders that no torrent uses: what a removed torrent left behind, say.
//!
//! - [`Core::find_leftovers`] only looks. What someone then picks goes to the trash
//!   ([`Core::trash_leftovers`]), never anywhere else, and only if it is on the list and a new
//!   look at it finds the same file, still unused.
//! - Whether a file is used is asked in every way there is ([`InUse`]): by its path, by its
//!   identity on disk (so a hard link of a torrent's file is used, by whatever name), and by
//!   name, size, and time together, for a drive that is reached two ways with other identities
//!   (a pool of drives, a network share). When in doubt, a file isn't listed.
//! - Links are never followed.

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use apitorrent_engine::fileid;
use apitorrent_types::ImportOrigin;
use apitorrent_types::leftovers::{LeftoverFile, Leftovers, LeftoversState};
use apitorrent_types::trash::{TrashReason, TrashReport};

use crate::trash::ToTrash;
use crate::{Core, CoreError, clients, now_ms, unfinished};

/// The most files listed: the biggest.
const MAX_LISTED: usize = 10_000;
/// A file that changed more recently isn't listed: something may still be writing it, or
/// about to add its torrent.
const SETTLED: Duration = Duration::from_hours(1);
/// The scan pauses this long after every batch of entries, as a library folder's walk does.
const PAUSE: Duration = Duration::from_millis(5);
const BATCH: u64 = 200;
/// The most problems a report lists.
const MAX_PROBLEMS: usize = 20;

/// Folders of the system and of other storage software. Nobody's download is in them.
const SYSTEM_FOLDERS: [&str; 14] = [
    "$recycle.bin",
    "system volume information",
    "lost+found",
    ".trash",
    ".trashes",
    "#recycle",
    "@recycle",
    "@recently-snapshot",
    "@eadir",
    ".snapshot",
    ".snapshots",
    ".zfs",
    ".spotlight-v100",
    ".fseventsd",
];
/// Small files that systems leave in every folder.
const SYSTEM_FILES: [&str; 4] = [".ds_store", "thumbs.db", "desktop.ini", ".directory"];

#[derive(Debug, Default)]
pub(crate) struct LeftoversSlot {
    last: Mutex<Leftovers>,
    /// What each listed file was, for telling whether it still is.
    listed: Mutex<BTreeMap<String, Seen>>,
    /// Held while files go to the trash.
    trashing: tokio::sync::Mutex<()>,
}

/// A file as it was when it was looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    path: PathBuf,
    /// The storage folder it is in.
    top: PathBuf,
    bytes: u64,
    /// When it changed, in nanoseconds since the Unix epoch.
    modified: u128,
    id: (u64, u128),
}

/// Everything that is used, by a torrent here or by another client.
#[derive(Debug, Default)]
struct InUse {
    paths: HashSet<PathBuf>,
    ids: HashSet<(u64, u128)>,
    /// Name in lower case, size, and time of files here.
    looks: HashSet<(String, u64, u128)>,
    /// Name in lower case and size of files of other clients. Any size for a file that may
    /// not be complete, or that isn't where the client says.
    theirs: HashSet<(String, Option<u64>)>,
    /// Folders that aren't looked in, by path and by identity.
    dirs: HashSet<PathBuf>,
    dir_ids: HashSet<(u64, u128)>,
    /// The library folders among them: a storage folder in one isn't looked in either.
    library: Vec<PathBuf>,
    notes: Vec<Text>,
}

impl InUse {
    fn add_file(&mut self, path: PathBuf) {
        if let Ok(id) = fileid::identity(&path) {
            self.ids.insert((id.volume, id.index));
            if let Ok(m) = std::fs::metadata(&path) {
                self.looks
                    .insert((lower_name(&path), m.len(), modified(&m)));
            }
        }
        self.paths.insert(path);
    }

    fn add_dir(&mut self, dir: PathBuf) {
        if let Ok(id) = fileid::identity(&dir) {
            self.dir_ids.insert((id.volume, id.index));
        }
        self.dirs.insert(dir);
    }

    fn skips(&self, dir: &Path) -> bool {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        crate::create::own_file(&name)
            || SYSTEM_FOLDERS.contains(&name.as_str())
            || name.starts_with(".trash-")
            || self.dirs.contains(dir)
            || !fileid::identity(dir).is_ok_and(|id| !self.dir_ids.contains(&(id.volume, id.index)))
    }

    fn uses(&self, f: &Seen) -> bool {
        let name = lower_name(&f.path);
        self.paths.contains(&f.path)
            || self.ids.contains(&f.id)
            || self.theirs.contains(&(name.clone(), None))
            || self.theirs.contains(&(name.clone(), Some(f.bytes)))
            || self.looks.contains(&(name, f.bytes, f.modified))
            || f.path
                .ancestors()
                .skip(1)
                .take_while(|d| *d != f.top)
                .any(|d| self.dirs.contains(d))
    }
}

/// A file another client keeps the bytes of skipped files in: libtorrent's, or µTorrent's.
/// Its torrent may still need it here (see [`apitorrent_engine::foreign_parts`]).
fn part_store(name: &str) -> bool {
    let hash = |h: &str| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit());
    name.strip_prefix('.')
        .and_then(|n| n.strip_suffix(".parts"))
        .is_some_and(hash)
        || (name.ends_with(".dat")
            && ["~utorrentpartfile_", "~bittorrentpartfile_"]
                .iter()
                .any(|p| name.starts_with(p)))
}

fn lower_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}

fn since_epoch(t: SystemTime) -> u128 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

fn modified(m: &std::fs::Metadata) -> u128 {
    m.modified().map_or(0, since_epoch)
}

/// A regular file as it is now; `None` for anything else.
fn look_at(path: &Path, top: &Path) -> Option<Seen> {
    let m = std::fs::symlink_metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    let id = fileid::identity(path).ok()?;
    Some(Seen {
        path: path.to_path_buf(),
        top: top.to_path_buf(),
        bytes: m.len(),
        modified: modified(&m),
        id: (id.volume, id.index),
    })
}

/// What a look at the disk found.
#[derive(Debug, Default)]
struct Walked {
    files: Vec<Seen>,
    /// Files left out: changed a moment ago, or with a name that isn't text.
    recent: u64,
    unnamed: u64,
    /// Folders that couldn't be read.
    unread: Vec<PathBuf>,
}

/// Look at every file below `tops`. `None` when `go_on`, which hears how many it has seen,
/// says stop.
fn walk(
    tops: &[PathBuf],
    used: &InUse,
    settled: Duration,
    go_on: &dyn Fn(u64) -> bool,
) -> Option<Walked> {
    let mut out = Walked::default();
    let newest = since_epoch(SystemTime::now()).saturating_sub(settled.as_nanos());
    let mut been = HashSet::new();
    let mut seen = 0u64;
    for top in tops {
        // A storage folder in one that is skipped is looked in: it was named itself.
        let mut stack = vec![top.clone()];
        while let Some(dir) = stack.pop() {
            // The same folder by another way: a storage folder in another one, a bind mount.
            let Ok(id) = fileid::identity(&dir) else {
                out.unread.push(dir);
                continue;
            };
            if !been.insert((id.volume, id.index)) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                out.unread.push(dir);
                continue;
            };
            for entry in entries.flatten() {
                seen += 1;
                if seen.is_multiple_of(BATCH) {
                    if !go_on(seen) {
                        return None;
                    }
                    std::thread::sleep(PAUSE);
                }
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    out.unread.push(path);
                    continue;
                };
                if kind.is_dir() {
                    if !used.skips(&path) {
                        stack.push(path);
                    }
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if !kind.is_file()
                    || crate::create::own_file(&name)
                    || part_store(&name)
                    || SYSTEM_FILES.contains(&name.as_str())
                {
                    continue;
                }
                let Some(file) = look_at(&path, top) else {
                    continue;
                };
                if used.uses(&file) {
                    continue;
                }
                if path.to_str().is_none() {
                    out.unnamed += 1;
                } else if file.modified > newest {
                    out.recent += 1;
                } else {
                    out.files.push(file);
                }
            }
        }
    }
    go_on(seen).then_some(out)
}

/// Leave out folders that are in another one of them.
fn outermost(mut dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    dirs.sort_by_key(|d| d.components().count());
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if !out.iter().any(|o| d.starts_with(o)) {
            out.push(d);
        }
    }
    out
}

/// The files another client has, by where it says they are, and by name and size: it may
/// call its folders something else than this server does (a container's paths, say).
fn add_client(used: &mut InUse, origin: &ImportOrigin) -> Result<(), Text> {
    let state = clients::load(origin)?;
    for t in &state.torrents {
        let Ok(torrent) = apitorrent_metainfo::Torrent::from_bytes(&t.torrent) else {
            continue; // Still fetching its metadata: it has no files.
        };
        let dir = t.save_path.as_deref().map(PathBuf::from);
        let complete = t
            .pieces
            .as_ref()
            .is_some_and(|p| !p.is_empty() && p.iter().all(|&have| have != 0));
        let known = complete && dir.as_ref().is_some_and(|d| d.is_dir());
        for (i, f) in torrent.info.files.iter().enumerate() {
            if f.is_pad() {
                continue;
            }
            let name: Vec<String> = t.renamed.get(&i).map_or_else(
                || f.path.clone(),
                |n| n.split('/').map(str::to_owned).collect(),
            );
            for name in [&name, &f.path] {
                if let Some(last) = name.last() {
                    used.theirs
                        .insert((last.to_lowercase(), known.then_some(f.length)));
                }
                if let Some(dir) = &dir {
                    used.add_file(name.iter().fold(dir.clone(), |p, c| p.join(c)));
                }
            }
        }
    }
    Ok(())
}

impl Core {
    fn leftovers_slot(&self) -> &LeftoversSlot {
        &self.inner.leftovers
    }

    /// The last look for files no torrent uses, or the one under way.
    pub fn leftovers(&self) -> Leftovers {
        self.leftovers_slot()
            .last
            .lock()
            .expect("leftovers lock poisoned")
            .clone()
    }

    /// Start looking for files no torrent uses, in the background, unless it is under way.
    pub fn find_leftovers(&self) {
        let core = self.clone();
        if self.leftovers_begin() {
            tokio::spawn(async move { core.look_for_leftovers(SETTLED).await });
        }
    }

    /// The same, to its end, with files that changed as recently as `settled` ago.
    pub async fn find_leftovers_now(&self, settled: Duration) -> Leftovers {
        if self.leftovers_begin() {
            self.look_for_leftovers(settled).await;
        }
        self.leftovers()
    }

    fn leftovers_begin(&self) -> bool {
        let mut last = self
            .leftovers_slot()
            .last
            .lock()
            .expect("leftovers lock poisoned");
        if last.state == LeftoversState::Looking {
            return false;
        }
        *last = Leftovers {
            state: LeftoversState::Looking,
            ..Leftovers::default()
        };
        true
    }

    async fn look_for_leftovers(&self, settled: Duration) {
        let result = self.scan_leftovers(settled).await;
        let mut now = match result {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!(error = %e, "could not look for files no torrent uses");
                Leftovers {
                    state: LeftoversState::Failed,
                    error: Some(Text::of(&e)),
                    ..Leftovers::default()
                }
            }
        };
        now.finished_at = Some(now_ms());
        *self
            .leftovers_slot()
            .last
            .lock()
            .expect("leftovers lock poisoned") = now;
    }

    async fn scan_leftovers(&self, settled: Duration) -> Result<Leftovers, CoreError> {
        let used = self.in_use(true).await?;
        let tops = outermost(self.storage_folders());
        let core = self.clone();
        let (tops, library): (Vec<PathBuf>, Vec<PathBuf>) = tops
            .into_iter()
            .partition(|t| !used.library.iter().any(|l| t.starts_with(l)));
        let (walked, tops, mut used) = tokio::task::spawn_blocking(move || {
            let go_on = |seen| {
                core.leftovers_slot()
                    .last
                    .lock()
                    .expect("leftovers lock poisoned")
                    .seen = seen;
                !core.stopping()
            };
            (walk(&tops, &used, settled, &go_on), tops, used)
        })
        .await
        .expect("the scan panicked");
        let Some(mut walked) = walked else {
            return Err(CoreError::Busy(text!("the server is stopping")));
        };
        // Torrents that came while it looked.
        let now = self.in_use(false).await?;
        walked.files.retain(|f| !now.uses(f));

        let mut notes = std::mem::take(&mut used.notes);
        for l in library {
            notes.push(text!(
                "{folder} is left out, because it is in a library folder.",
                folder = l.display()
            ));
        }
        if walked.recent > 0 {
            notes.push(text!(
                "{count, plural, one {# file that changed in the last hour is} other {# files that changed in the last hour are}} left out.", count = walked.recent));
        }
        if walked.unnamed > 0 {
            notes.push(text!(
                "{count, plural, one {# file with a name that isn't valid text is} other {# files with a name that isn't valid text are}} left out.", count = walked.unnamed));
        }
        for d in walked.unread.iter().take(MAX_PROBLEMS) {
            notes.push(text!(
                "{folder} can't be read, so it was skipped.",
                folder = d.display()
            ));
        }
        let found = walked.files.len() as u64;
        let found_bytes = walked.files.iter().map(|f| f.bytes).sum();
        if walked.files.len() > MAX_LISTED {
            walked.files.sort_by_key(|f| std::cmp::Reverse(f.bytes));
            walked.files.truncate(MAX_LISTED);
        }
        let listed: BTreeMap<String, Seen> = walked
            .files
            .into_iter()
            .filter_map(|f| Some((f.path.to_str()?.to_owned(), f)))
            .collect();
        let out = Leftovers {
            state: LeftoversState::Done,
            finished_at: None,
            error: None,
            folders: tops.iter().map(|t| t.display().to_string()).collect(),
            seen: self.leftovers().seen,
            files: listed
                .iter()
                .map(|(path, f)| LeftoverFile {
                    path: path.clone(),
                    bytes: f.bytes,
                    modified_at: i64::try_from(f.modified / 1_000_000).unwrap_or(i64::MAX),
                })
                .collect(),
            found,
            found_bytes,
            notes,
        };
        *self
            .leftovers_slot()
            .listed
            .lock()
            .expect("leftovers lock poisoned") = listed;
        Ok(out)
    }

    /// Move some of the files last found to the trash. A file that isn't on that list, isn't
    /// the same any more, or is used by now stays, and the report says so. Files of one
    /// folder go together, so they can be put back together.
    pub async fn trash_leftovers(&self, paths: &[String]) -> Result<TrashReport, CoreError> {
        // On a task of its own: a client that hangs up mustn't stop it halfway.
        let (core, paths) = (self.clone(), paths.to_vec());
        tokio::spawn(async move { core.trash_leftovers_now(&paths).await })
            .await
            .expect("moving leftover files panicked")
    }

    async fn trash_leftovers_now(&self, paths: &[String]) -> Result<TrashReport, CoreError> {
        let slot = self.leftovers_slot();
        let _one = slot.trashing.lock().await;
        let mut report = TrashReport::default();
        let say = |report: &mut TrashReport, why: Text| {
            if report.problems.len() < MAX_PROBLEMS {
                report.problems.push(why);
            }
        };
        let picked: Vec<Seen> = {
            let listed = slot.listed.lock().expect("leftovers lock poisoned");
            let mut picked = Vec::new();
            for p in paths.iter().collect::<HashSet<_>>() {
                match listed.get(p) {
                    Some(f) => picked.push(f.clone()),
                    None => say(&mut report, text!("{path}: it isn't on the list", path = p)),
                }
            }
            picked
        };
        let used = self.in_use(true).await?;
        let (ready, changed) = tokio::task::spawn_blocking(move || {
            picked.into_iter().partition::<Vec<Seen>, _>(|f| {
                look_at(&f.path, &f.top).as_ref() == Some(f) && !used.uses(f)
            })
        })
        .await
        .expect("the check panicked");
        for f in changed {
            say(
                &mut report,
                text!(
                    "{path}: it changed, or it is used by now",
                    path = f.path.display()
                ),
            );
        }
        // What is directly in a storage folder goes by itself, the rest by the folder in it.
        let mut groups: BTreeMap<PathBuf, (PathBuf, Vec<Seen>)> = BTreeMap::new();
        for f in ready {
            let first = f
                .path
                .strip_prefix(&f.top)
                .ok()
                .and_then(|p| p.components().next())
                .map_or_else(|| f.path.clone(), |c| f.top.join(c));
            groups
                .entry(first)
                .or_insert_with(|| (f.top.clone(), Vec::new()))
                .1
                .push(f);
        }
        for (what, (top, group)) in groups {
            let done = self
                .move_to_trash(
                    ToTrash {
                        name: what.file_name().map_or_else(
                            || what.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        ),
                        reason: TrashReason::Leftover,
                        space: None,
                        source: top.clone(),
                        files: group.iter().map(|f| f.path.clone()).collect(),
                    },
                    None,
                )
                .await;
            if let Err(e) = done {
                say(&mut report, text!("{what}", what = what.display(); e));
                continue;
            }
            report.files += group.len() as u64;
            report.bytes += group.iter().map(|f| f.bytes).sum::<u64>();
            self.forget_leftovers(&group);
            let gone: Vec<PathBuf> = group.into_iter().map(|f| f.path).collect();
            tokio::task::spawn_blocking(move || crate::relocate::prune_empty_dirs(&gone, &top))
                .await
                .expect("removing empty folders panicked");
        }
        tracing::info!(
            files = report.files,
            bytes = report.bytes,
            "moved files that no torrent uses to the trash"
        );
        Ok(report)
    }

    /// Take files that went off the list.
    fn forget_leftovers(&self, gone: &[Seen]) {
        let slot = self.leftovers_slot();
        let mut listed = slot.listed.lock().expect("leftovers lock poisoned");
        let mut last = slot.last.lock().expect("leftovers lock poisoned");
        for f in gone {
            if f.path.to_str().and_then(|p| listed.remove(p)).is_some() {
                last.found = last.found.saturating_sub(1);
                last.found_bytes = last.found_bytes.saturating_sub(f.bytes);
            }
        }
        last.files.retain(|f| listed.contains_key(&f.path));
    }

    /// Everything that is used now; `others` with the files of other clients, which takes
    /// reading what they have.
    async fn in_use(&self, others: bool) -> Result<InUse, CoreError> {
        let settings = self.settings();
        let config = &self.inner.config;
        let mut dirs = vec![config.data_dir.clone(), self.backup_folder()];
        dirs.extend(unfinished::folder(&settings.unfinished));
        dirs.extend(
            settings
                .watch_folders
                .iter()
                .map(|w| PathBuf::from(w.path.trim())),
        );
        let (folders, moves, arriving, imported) = self
            .db(move |db| {
                Ok((
                    db.library_folders()?,
                    db.file_moves()?,
                    db.arriving()?,
                    if others { db.imported()? } else { Vec::new() },
                ))
            })
            .await?;
        if let Some(name) = arriving {
            return Err(CoreError::Busy(text!(
                "the files of {name} are arriving from another machine. Look again once it has \
                 moved",
                name
            )));
        }
        let library: Vec<PathBuf> = folders.into_iter().map(|f| f.path.into()).collect();
        dirs.extend(library.iter().cloned());
        dirs.extend(self.inner.unpacks.working());
        dirs.extend(self.unfinished_posts());
        let aliases = self.inner.automation.alias_paths()?;
        let files: Vec<PathBuf> = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            torrents
                .values()
                .flat_map(|e| {
                    let mut all = Self::entry_paths(e);
                    // Where they belong too: a move, or a copy to another space, is about to
                    // bring one there.
                    all.extend(Self::entry_places(e, &e.save_path));
                    all
                })
                .chain(aliases)
                .chain(self.inner.unpacks.files())
                .chain(self.download_files(None))
                .collect()
        };
        let mut origins: Vec<ImportOrigin> = Vec::new();
        let mut waiting: HashSet<ImportOrigin> = HashSet::new();
        for r in imported {
            if r.origin.machine.is_some() {
                continue; // Its files are over there.
            }
            if r.taken_over_at.is_none() {
                waiting.insert(r.origin.clone());
            }
            if !origins.contains(&r.origin) {
                origins.push(r.origin);
            }
        }
        let found = if others {
            clients::discover(&clients::Host::here())
                .await
                .map_err(CoreError::InvalidRequest)?
        } else {
            Vec::new()
        };
        tokio::task::spawn_blocking(move || {
            let mut used = InUse {
                library,
                ..InUse::default()
            };
            for d in dirs {
                used.add_dir(d);
            }
            for f in files {
                used.add_file(f);
            }
            for (_, record) in moves {
                // One that can't be read stops the scan: its files are anyone's guess.
                let record: crate::journal::Record =
                    serde_json::from_str(&record).map_err(|e| Text::of(&e))?;
                for m in record.files {
                    used.add_file(m.from);
                    used.add_file(m.to);
                }
            }
            if others {
                add_clients(&mut used, origins, &waiting, found)?;
            }
            Ok(used)
        })
        .await
        .expect("asking what is in use panicked")
        .map_err(CoreError::InvalidRequest)
    }
}

/// Files of the clients torrents were imported from, and of others on this machine. What an
/// import came from has to be readable; for the others it is said when they aren't.
fn add_clients(
    used: &mut InUse,
    origins: Vec<ImportOrigin>,
    waiting: &HashSet<ImportOrigin>,
    found: Vec<apitorrent_import::Found>,
) -> Result<(), Text> {
    let canonical = |o: &ImportOrigin| {
        (
            o.client,
            apitorrent_import::system::canonical(Path::new(&o.config_dir)),
        )
    };
    let mut done = HashSet::new();
    for o in origins {
        if !Path::new(&o.config_dir).is_dir() {
            if waiting.contains(&o) {
                used.notes.push(text!(
                    "{config_dir} isn't there, so files of {client} may be listed.",
                    config_dir = o.config_dir,
                    client = o.client
                ));
            }
            continue;
        }
        add_client(used, &o).map_err(|e| {
            text!("can't tell which files are {client}'s: {config_dir}", client = o.client, config_dir = o.config_dir; e)
        })?;
        used.add_dir(PathBuf::from(&o.config_dir));
        done.insert(canonical(&o));
    }
    for f in found {
        let o = ImportOrigin::here(f.client, f.config_dir.display().to_string());
        if done.insert(canonical(&o)) {
            if let Err(e) = add_client(used, &o) {
                tracing::debug!(error = %e, dir = o.config_dir, "could not read another client's torrents");
                used.notes.push(text!("The torrents of {client} in {config_dir} can't be read, so its files may be listed.", client = o.client, config_dir = o.config_dir));
            }
            used.add_dir(f.config_dir);
        }
    }
    Ok(())
}
