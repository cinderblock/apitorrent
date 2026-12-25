//! Watch folders: `.torrent`, `.magnet`, and `.nzb` files put in a folder on the server are
//! added, each folder with its own options (see [`apitorrent_types::watch`]).
//!
//! - **Polled.** Change notifications don't cross NFS or SMB, where such folders often are.
//! - **Files still being written.** A file is read once it has stayed the same between two
//!   looks. One that isn't a torrent then may still be arriving (a copy that stalled), so it
//!   counts as failed only after a minute without a change. Half a `.magnet` file can pass for
//!   a whole one, so those wait longer before they are read at all.
//! - **What happens to a file.** Once its torrent is here, it is renamed to end in `.added`,
//!   deleted, or left, as the folder says. One that isn't a torrent is renamed to end in
//!   `.failed`. Anything that may pass (a full disk, a save path that isn't allowed) leaves the
//!   file alone, and it is tried again.
//! - **Files that stay** (left on purpose, or in a folder that can't be written to) are
//!   remembered in the database by name, size and time, so they aren't added again. A drive
//!   that goes away and comes back changes nothing.
//! - **Network drives.** A call to one that is gone can hang for minutes. Each folder does its
//!   I/O on a thread of its own, never more than one call at a time, so it holds up neither the
//!   other folders nor a shutdown.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use apitorrent_metainfo::Magnet;
use apitorrent_types::AddSource;
use apitorrent_types::downloads::AddDownloadRequest;
use apitorrent_types::spaces::SpaceId;
use apitorrent_types::watch::{
    AfterAdding, WatchFolder, WatchFolderStatus, WatchedFile, WatchedState,
};
use base64::Engine as _;
use tokio::sync::{Notify, oneshot, watch};
use tokio::task::JoinHandle;

use crate::automation::MAX_METAINFO;
use crate::downloads::Post;
use crate::usenet::{MAX_NZB, read_nzb};
use crate::{Core, CoreError, now_ms};

/// Most watch folders the settings may have.
const MAX_FOLDERS: usize = 100;
/// Most files a folder's status lists.
const MAX_LISTED: usize = 20;
/// The longest a slow folder is left alone between looks.
const MAX_REST: Duration = Duration::from_secs(60);
/// The longest a file that couldn't be added waits for its next try.
const MAX_RETRY: Duration = Duration::from_mins(5);

/// How often, and how patiently, folders are looked through.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// Between looks.
    pub poll: Duration,
    /// How long a `.magnet` file must stay the same before it is read.
    pub magnet: Duration,
    /// How long a file that isn't a torrent must stay the same before it has failed.
    pub settle: Duration,
    /// Before the first retry of a file that couldn't be added.
    pub retry: Duration,
    /// How long a folder may take to answer before its status says that it doesn't.
    pub slow: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(5),
            magnet: Duration::from_secs(15),
            settle: Duration::from_secs(60),
            retry: Duration::from_secs(30),
            slow: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct WatchState {
    pace: Mutex<Pace>,
    /// The settings changed.
    wake: Notify,
    /// By the folder's path.
    status: Mutex<HashMap<String, WatchFolderStatus>>,
}

/// Tidy and check the folders' settings, as far as they can be without the disk: a drive that
/// isn't mounted now is no reason to refuse.
pub(crate) fn clean(folders: &mut [WatchFolder]) -> Result<(), Text> {
    if folders.len() > MAX_FOLDERS {
        return Err(text!("at most {most} watch folders", most = MAX_FOLDERS));
    }
    let mut seen = HashSet::new();
    for f in folders {
        f.path = f.path.trim().to_owned();
        let path = Path::new(&f.path);
        if !path.is_absolute() {
            return Err(text!(
                "a watch folder must be a full path on the server: \"{path}\"",
                path = f.path
            ));
        }
        // Comparing by components ignores a trailing slash.
        if !seen.insert(path.components().collect::<PathBuf>()) {
            return Err(text!("{path} is watched more than once", path = f.path));
        }
    }
    Ok(())
}

/// The kinds of file that are added, by the end of the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Torrent,
    Magnet,
    Nzb,
}

impl Kind {
    /// The largest file of its kind.
    fn max(self) -> usize {
        match self {
            Self::Torrent | Self::Magnet => MAX_METAINFO,
            Self::Nzb => MAX_NZB,
        }
    }
}

fn kind(name: &str) -> Option<Kind> {
    // Hidden files are temporary ones, or macOS's `._name.torrent` companions.
    if name.starts_with('.') {
        return None;
    }
    let (_, ending) = name.rsplit_once('.')?;
    if ending.eq_ignore_ascii_case("torrent") {
        Some(Kind::Torrent)
    } else if ending.eq_ignore_ascii_case("magnet") {
        Some(Kind::Magnet)
    } else if ending.eq_ignore_ascii_case("nzb") {
        Some(Kind::Nzb)
    } else {
        None
    }
}

/// What tells one version of a file from the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    /// When it was last written to (Unix milliseconds).
    pub modified: i64,
}

impl Stamp {
    fn of(m: &std::fs::Metadata) -> Self {
        let modified = m.modified().map_or(0, |t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        });
        Self {
            size: m.len(),
            modified,
        }
    }
}

/// The files in `dir` that may be added.
fn look(dir: &Path) -> std::io::Result<Vec<(String, Stamp)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // A name that isn't Unicode can't be kept in the database, nor shown.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if kind(&name).is_none() {
            continue;
        }
        // Follows links. A file that went away meanwhile isn't an error.
        if let Ok(m) = std::fs::metadata(entry.path())
            && m.is_file()
        {
            found.push((name, Stamp::of(&m)));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// A file's bytes, if it is still the file that was seen; `None` if it has changed.
fn read(path: &Path, stamp: Stamp, max: usize) -> std::io::Result<Option<Vec<u8>>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    let max = max as u64;
    file.take(max + 1).read_to_end(&mut bytes)?;
    let same = Stamp::of(&std::fs::metadata(path)?) == stamp
        && (bytes.len() as u64 == stamp.size || stamp.size > max);
    Ok(same.then_some(bytes))
}

/// Rename a file to end in `ending` too, without replacing one that is there. Nothing is done
/// to a file that has changed since it was read, or is gone.
fn set_aside(path: &Path, stamp: Stamp, ending: &str) -> std::io::Result<()> {
    if !unchanged(path, stamp)? {
        return Ok(());
    }
    let mut to = path.as_os_str().to_owned();
    to.push(format!(".{ending}"));
    for n in 2.. {
        if !Path::new(&to).try_exists()? {
            break;
        }
        path.as_os_str().clone_into(&mut to);
        to.push(format!(".{n}.{ending}"));
    }
    std::fs::rename(path, to)
}

fn delete(path: &Path, stamp: Stamp) -> std::io::Result<()> {
    if unchanged(path, stamp)? {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn unchanged(path: &Path, stamp: Stamp) -> std::io::Result<bool> {
    match std::fs::metadata(path) {
        Ok(m) => Ok(Stamp::of(&m) == stamp),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// A thread for one folder's I/O. It ends once this is dropped and its last call returns. A
/// plain thread: the runtime would wait for one of its own at shutdown.
struct Disk(std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>);

impl Disk {
    fn start() -> std::io::Result<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::Builder::new()
            .name("watch-folder".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job();
                }
            })?;
        Ok(Self(tx))
    }

    fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> std::io::Result<T> + Send + 'static,
    ) -> oneshot::Receiver<std::io::Result<T>> {
        let (tx, rx) = oneshot::channel();
        let sent = self.0.send(Box::new(move || {
            let _ = tx.send(job());
        }));
        debug_assert!(sent.is_ok(), "the thread runs as long as this");
        rx
    }
}

/// How trying to add a file went.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Added,
    AlreadyHere,
    /// It isn't a torrent, as far as it has arrived.
    NotATorrent(Text),
    /// It couldn't be added now.
    Later(Text),
}

/// What is known about a file in the folder.
#[derive(Debug)]
struct Seen {
    stamp: Stamp,
    /// When it was first seen like this.
    since: Instant,
    /// Nothing more to do about it.
    done: bool,
    tries: u32,
    next_try: Instant,
}

/// One folder, while it is watched.
struct Watcher {
    core: Core,
    folder: WatchFolder,
    pace: Pace,
    disk: Disk,
    seen: HashMap<String, Seen>,
    /// Closed when this should end.
    stop: watch::Receiver<()>,
}

/// The watcher was told to end.
struct Stopped;

impl Watcher {
    async fn run(mut self, before: Option<JoinHandle<()>>) {
        // The one that watched this folder with other settings finishes its file first.
        if let Some(before) = before {
            let _ = before.await;
        }
        match self.remembered().await {
            Ok(files) => {
                let now = Instant::now();
                self.seen = files
                    .into_iter()
                    .map(|(name, stamp)| {
                        let seen = Seen {
                            stamp,
                            since: now,
                            done: true,
                            tries: 0,
                            next_try: now,
                        };
                        (name, seen)
                    })
                    .collect();
            }
            Err(e) => {
                // Going on would add them all again.
                tracing::error!(folder = %self.folder.path, error = %e, "watch folder off: can't tell which files were added");
                self.problem(Some(text!("the server's database can't be read")));
                return;
            }
        }
        loop {
            let Ok(took) = self.pass().await else {
                return;
            };
            // A slow drive gets more rest between looks.
            let rest = self.pace.poll.max((took * 4).min(MAX_REST));
            tokio::select! {
                () = tokio::time::sleep(rest) => {}
                _ = self.stop.changed() => return,
            }
        }
    }

    async fn remembered(&self) -> Result<Vec<(String, Stamp)>, CoreError> {
        let path = self.folder.path.clone();
        self.core.db(move |db| db.watched_files(&path)).await
    }

    /// Look through the folder once, and add what is ready. Returns how long looking took.
    async fn pass(&mut self) -> Result<Duration, Stopped> {
        let dir = PathBuf::from(&self.folder.path);
        let started = Instant::now();
        let found = self.disk(move || look(&dir)).await?;
        let took = started.elapsed();
        let found = match found {
            Ok(found) => found,
            Err(e) => {
                self.problem(Some(match e.kind() {
                    std::io::ErrorKind::NotFound => text!("there is no such folder"),
                    std::io::ErrorKind::PermissionDenied => {
                        text!("the server isn't allowed to read it")
                    }
                    _ => Text::from(e),
                }));
                return Ok(took);
            }
        };
        if self.core.space(self.folder.space).is_err() {
            self.problem(Some(text!(
                "the space its torrents go to is gone: choose another"
            )));
            return Ok(took);
        }
        self.problem(None);
        // Files that are gone are forgotten here, but not in the database: a drive that isn't
        // mounted leaves an empty folder.
        let names: HashSet<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        self.seen
            .retain(|name, s| s.done || names.contains(name.as_str()));
        self.retain_listed(&names);
        for (name, stamp) in found {
            if self.is_ready(&name, stamp) {
                self.take(&name, stamp).await?;
            }
        }
        Ok(took)
    }

    /// Note how a file looks now. Whether to try it: it looked the same last time.
    fn is_ready(&mut self, name: &str, stamp: Stamp) -> bool {
        let now = Instant::now();
        let Some(seen) = self.seen.get(name).filter(|s| s.stamp == stamp) else {
            self.seen.insert(
                name.to_owned(),
                Seen {
                    stamp,
                    since: now,
                    done: false,
                    tries: 0,
                    next_try: now,
                },
            );
            return false;
        };
        let patience = match kind(name) {
            Some(Kind::Magnet) => self.pace.magnet,
            _ => Duration::ZERO,
        };
        !seen.done && now >= seen.next_try && now - seen.since >= patience
    }

    /// Try to add a file, and deal with it.
    async fn take(&mut self, name: &str, stamp: Stamp) -> Result<(), Stopped> {
        let path = Path::new(&self.folder.path).join(name);
        let p = path.clone();
        let kind = kind(name).unwrap_or(Kind::Torrent);
        let max = kind.max();
        let outcome = match self.disk(move || read(&p, stamp, max)).await? {
            // Changed since the look: the next one sees it anew.
            Ok(None) => return Ok(()),
            Ok(Some(bytes)) if bytes.len() > max => Outcome::NotATorrent(text!(
                "it is larger than {size}",
                size = format!("{} MiB", max / (1024 * 1024))
            )),
            Ok(Some(bytes)) => match kind {
                Kind::Magnet => self.add_magnets(&bytes).await,
                Kind::Torrent => self.add_torrent(&bytes).await,
                Kind::Nzb => self.add_nzb(name, bytes).await,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => Outcome::Later(text!("it can't be read"; e)),
        };
        let settle = self.pace.settle;
        let retry = self.pace.retry;
        let seen = self.seen.get_mut(name).expect("noted by is_ready");
        match outcome {
            Outcome::Added | Outcome::AlreadyHere => {
                let added = outcome == Outcome::Added;
                tracing::info!(folder = %self.folder.path, file = name, added, "watch folder: torrent here");
                let state = if added {
                    WatchedState::Added
                } else {
                    WatchedState::AlreadyHere
                };
                self.finish(name, stamp, state, None, self.folder.after)
                    .await
            }
            Outcome::NotATorrent(_) if seen.since.elapsed() < settle => Ok(()),
            Outcome::NotATorrent(why) => {
                tracing::warn!(folder = %self.folder.path, file = name, %why, "watch folder: not a torrent");
                self.finish(
                    name,
                    stamp,
                    WatchedState::Failed,
                    Some(why),
                    AfterAdding::Rename,
                )
                .await
            }
            Outcome::Later(why) => {
                if seen.tries == 0 {
                    tracing::warn!(folder = %self.folder.path, file = name, %why, "watch folder: couldn't add a file; trying again");
                }
                let wait = retry.saturating_mul(1 << seen.tries.min(8)).min(MAX_RETRY);
                seen.tries += 1;
                seen.next_try = Instant::now() + wait;
                self.list(name, WatchedState::Retrying, Some(why));
                Ok(())
            }
        }
    }

    /// A file is dealt with: rename it, delete it, or remember it.
    async fn finish(
        &mut self,
        name: &str,
        stamp: Stamp,
        state: WatchedState,
        why: Option<Text>,
        after: AfterAdding,
    ) -> Result<(), Stopped> {
        let path = Path::new(&self.folder.path).join(name);
        let ending = if state == WatchedState::Failed {
            "failed"
        } else {
            "added"
        };
        // Remembered first, in every case: stopping here must not add it again.
        let (folder, file) = (self.folder.path.clone(), name.to_owned());
        let kept = self
            .core
            .db(move |db| db.remember_watched_file(&folder, &file, stamp))
            .await;
        if let Err(e) = kept {
            tracing::error!(folder = %self.folder.path, file = name, error = %e, "couldn't note that a watched file was handled");
        }
        self.seen.get_mut(name).expect("noted by is_ready").done = true;
        let moved = match after {
            AfterAdding::Leave => Ok(()),
            AfterAdding::Rename => self.disk(move || set_aside(&path, stamp, ending)).await?,
            AfterAdding::Delete => self.disk(move || delete(&path, stamp)).await?,
        };
        if moved.is_ok() && after != AfterAdding::Leave {
            // Put back, it is added again.
            self.seen.remove(name);
            let (folder, file) = (self.folder.path.clone(), name.to_owned());
            let forgotten = self
                .core
                .db(move |db| db.forget_watched_file(&folder, &file))
                .await;
            if let Err(e) = forgotten {
                tracing::warn!(folder = %self.folder.path, file = name, error = %e, "couldn't forget a watched file that is gone");
            }
        }
        let left = moved.err().map(|e| {
            if after == AfterAdding::Delete {
                text!("the file couldn't be deleted, so it stays"; e)
            } else {
                text!("the file couldn't be renamed, so it stays"; e)
            }
        });
        let message: Vec<Text> = why.into_iter().chain(left).collect();
        self.list(
            name,
            state,
            (!message.is_empty()).then(|| apitorrent_text::in_a_row(message)),
        );
        Ok(())
    }

    async fn add_torrent(&self, bytes: &[u8]) -> Outcome {
        self.add(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
        .await
    }

    /// Download what an NZB file lists.
    async fn add_nzb(&self, name: &str, bytes: Vec<u8>) -> Outcome {
        let (raw, nzb) = match read_nzb(bytes).await {
            Ok(read) => read,
            Err(CoreError::InvalidRequest(why)) => return Outcome::NotATorrent(why),
            Err(e) => return Outcome::Later(e.text()),
        };
        let post = Post {
            raw,
            nzb,
            file: Some(name.to_owned()),
        };
        let options = self.folder.options.clone();
        let request = AddDownloadRequest {
            save_path: options.save_path,
            label: options.label,
            tags: options.tags,
            paused: options.paused,
            ..AddDownloadRequest::default()
        };
        match self.core.add_post(self.folder.space, request, post).await {
            Ok(_) => Outcome::Added,
            Err(e) => Outcome::Later(e.text()),
        }
    }

    /// Add every link in a `.magnet` file, one per line.
    async fn add_magnets(&self, bytes: &[u8]) -> Outcome {
        let text = String::from_utf8_lossy(bytes);
        let lines: Vec<&str> = text
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            return Outcome::NotATorrent(text!("there is no magnet link in it"));
        }
        for (i, line) in lines.iter().enumerate() {
            if let Err(e) = Magnet::parse(line) {
                return Outcome::NotATorrent(text!(
                    "line {line}: {why}",
                    line = i + 1,
                    why = e.text()
                ));
            }
        }
        let mut outcome = Outcome::AlreadyHere;
        for line in lines {
            let uri = line.to_owned();
            match self.add(AddSource::Magnet { uri }).await {
                Outcome::AlreadyHere => {}
                Outcome::Added => outcome = Outcome::Added,
                // Those added so far are here already at the next try.
                other => return other,
            }
        }
        outcome
    }

    async fn add(&self, source: AddSource) -> Outcome {
        let request = self.folder.options.clone().request(source);
        match self.core.add(self.folder.space, request).await {
            Ok(_) => Outcome::Added,
            Err(CoreError::Duplicate) => Outcome::AlreadyHere,
            Err(CoreError::InvalidTorrent(why)) => Outcome::NotATorrent(why),
            Err(e) => Outcome::Later(e.text()),
        }
    }

    /// Do some I/O on the folder's thread. The status says so if it takes long; the thread is
    /// never given more to do meanwhile.
    async fn disk<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> std::io::Result<T> + Send + 'static,
    ) -> Result<std::io::Result<T>, Stopped> {
        let mut answer = self.disk.ask(job);
        let mut told = false;
        loop {
            tokio::select! {
                r = &mut answer => {
                    return Ok(r.unwrap_or_else(|_| Err(std::io::Error::other(text!("reading it failed")))));
                }
                () = tokio::time::sleep(self.pace.slow), if !told => {
                    told = true;
                    tracing::warn!(folder = %self.folder.path, "watch folder doesn't answer");
                    self.problem(Some(text!("it isn't answering; a network drive may be away")));
                }
                _ = self.stop.changed() => return Err(Stopped),
            }
        }
    }

    fn with_status(&self, change: impl FnOnce(&mut WatchFolderStatus)) {
        // Told to end: the folder may be off the settings already.
        if self.stop.has_changed().is_err() {
            return;
        }
        let mut all = self.core.inner.watch.statuses();
        change(
            all.entry(self.folder.path.clone())
                .or_insert_with(|| WatchFolderStatus {
                    path: self.folder.path.clone(),
                    ..WatchFolderStatus::default()
                }),
        );
    }

    fn problem(&self, problem: Option<Text>) {
        self.with_status(|s| {
            if problem.is_none() {
                s.checked_at = Some(now_ms());
            }
            s.problem = problem;
        });
    }

    /// Stop listing files that were waiting for another try and are gone.
    fn retain_listed(&self, names: &HashSet<&str>) {
        self.with_status(|s| {
            s.files
                .retain(|f| f.state != WatchedState::Retrying || names.contains(f.name.as_str()));
        });
    }

    fn list(&self, name: &str, state: WatchedState, message: Option<Text>) {
        self.with_status(|s| {
            s.files.retain(|f| f.name != name);
            let file = WatchedFile {
                name: name.to_owned(),
                state,
                message,
                at: now_ms(),
            };
            s.files.insert(0, file);
            s.files.truncate(MAX_LISTED);
        });
    }
}

impl WatchState {
    fn statuses(&self) -> MutexGuard<'_, HashMap<String, WatchFolderStatus>> {
        self.status.lock().expect("watch status lock poisoned")
    }
}

impl Core {
    /// How the watch folders that are on are doing, in the settings' order.
    pub fn watch_folder_status(&self) -> Vec<WatchFolderStatus> {
        let folders = self.settings().watch_folders;
        let status = self.inner.watch.statuses();
        folders
            .into_iter()
            .filter(|f| f.enabled)
            .map(|f| {
                status
                    .get(&f.path)
                    .cloned()
                    .unwrap_or_else(|| WatchFolderStatus {
                        path: f.path,
                        ..WatchFolderStatus::default()
                    })
            })
            .collect()
    }

    /// Look through folders at another pace, from the next change of the settings on. For
    /// tests.
    #[doc(hidden)]
    pub fn set_watch_pace(&self, pace: Pace) {
        *self
            .inner
            .watch
            .pace
            .lock()
            .expect("watch pace lock poisoned") = pace;
    }

    /// Refuse folders whose torrents couldn't be added. Only those that changed: one whose
    /// space was deleted must not keep the other settings from being saved.
    pub(crate) fn check_watch_folders(&self, new: &mut [WatchFolder]) -> Result<(), CoreError> {
        clean(new).map_err(CoreError::InvalidRequest)?;
        let old = self.settings().watch_folders;
        for f in new {
            if old.contains(f) {
                continue;
            }
            self.check_watch_folder(f).map_err(|e| match e {
                CoreError::InvalidRequest(why) => CoreError::InvalidRequest(text!(
                    "watch folder {path}: {why}",
                    path = f.path,
                    why
                )),
                e => e,
            })?;
        }
        Ok(())
    }

    fn check_watch_folder(&self, f: &mut WatchFolder) -> Result<(), CoreError> {
        let space: SpaceId = f.space;
        if self.space(space).is_err() {
            return Err(CoreError::InvalidRequest(text!("there is no such space")));
        }
        let o = &mut f.options;
        o.tags = crate::tags::checked(&o.tags)?;
        let blank = |s: &String| s.trim().is_empty();
        o.save_path = o.save_path.take().filter(|s| !blank(s));
        o.label = o.label.take().filter(|s| !blank(s));
        let saves_to = self.resolve_save_path(space, o.save_path.as_deref(), o.label.as_deref())?;
        // Where downloads land, a torrent could bring others along and get them added.
        let path = Path::new(&f.path);
        if path == saves_to
            || self
                .spaces()
                .iter()
                .any(|s| path == self.download_dir(s.id))
        {
            return Err(CoreError::InvalidRequest(text!(
                "torrents download to it: use a folder of its own"
            )));
        }
        // The source doesn't matter for what is checked here.
        let source = AddSource::Magnet { uri: String::new() };
        self.validate_add_options(space, &o.clone().request(source), None)
    }

    pub(crate) fn watch_folders_changed(&self) {
        self.inner.watch.wake.notify_one();
    }

    /// Keep one watcher per folder that is on, following the settings.
    pub(crate) async fn watch_loop(self) {
        struct Running {
            folder: WatchFolder,
            /// Dropped to end it.
            _stop: watch::Sender<()>,
            task: JoinHandle<()>,
        }
        let mut running: HashMap<String, Running> = HashMap::new();
        loop {
            let all = self.settings().watch_folders;
            let on: Vec<WatchFolder> = all.iter().filter(|f| f.enabled).cloned().collect();
            running.retain(|path, _| on.iter().any(|f| f.path == *path));
            self.inner
                .watch
                .statuses()
                .retain(|path, _| on.iter().any(|f| f.path == *path));
            // A folder taken out of the settings and put back starts afresh; one that is only
            // off doesn't.
            let paths: Vec<String> = all.into_iter().map(|f| f.path).collect();
            if let Err(e) = self.db(move |db| db.keep_watch_folders(&paths)).await {
                tracing::warn!(error = %e, "couldn't forget the files of removed watch folders");
            }
            for folder in on {
                if running
                    .get(&folder.path)
                    .is_some_and(|r| r.folder == folder)
                {
                    continue;
                }
                let disk = match Disk::start() {
                    Ok(d) => d,
                    Err(e) => {
                        tracing::error!(folder = %folder.path, error = %e, "couldn't start a thread for a watch folder");
                        continue;
                    }
                };
                let (stop, stopped) = watch::channel(());
                // Ends the one that was there, by dropping its sender.
                let before = running.remove(&folder.path).map(|r| r.task);
                let pace = *self
                    .inner
                    .watch
                    .pace
                    .lock()
                    .expect("watch pace lock poisoned");
                let watcher = Watcher {
                    core: self.clone(),
                    folder: folder.clone(),
                    pace,
                    disk,
                    seen: HashMap::new(),
                    stop: stopped,
                };
                running.insert(
                    folder.path.clone(),
                    Running {
                        folder,
                        _stop: stop,
                        task: tokio::spawn(watcher.run(before)),
                    },
                );
            }
            tokio::select! {
                () = self.inner.watch.wake.notified() => {}
                () = self.inner.stop.notified() => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_that_can_be_added_are_looked_at() {
        assert_eq!(kind("a.torrent"), Some(Kind::Torrent));
        assert_eq!(kind("a.b.TORRENT"), Some(Kind::Torrent));
        assert_eq!(kind("a.magnet"), Some(Kind::Magnet));
        assert_eq!(kind("a.NZB"), Some(Kind::Nzb));
        for no in [
            "._a.torrent",
            ".torrent",
            "a.torrent.added",
            "a.torrent.part",
            "torrent",
            "a.txt",
        ] {
            assert_eq!(kind(no), None, "{no}");
        }
    }

    #[test]
    fn files_are_set_aside_without_replacing_others() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.torrent");
        for _ in 0..3 {
            std::fs::write(&file, "x").unwrap();
            let stamp = Stamp::of(&std::fs::metadata(&file).unwrap());
            set_aside(&file, stamp, "added").unwrap();
        }
        let mut names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["a.torrent.2.added", "a.torrent.3.added", "a.torrent.added"]
        );

        // Another file by that name since: it is left for the next look.
        std::fs::write(&file, "new").unwrap();
        let old = Stamp {
            size: 1,
            modified: 0,
        };
        set_aside(&file, old, "added").unwrap();
        delete(&file, old).unwrap();
        assert_eq!(read(&file, old, 100).unwrap(), None);
        assert!(file.exists());
        std::fs::remove_file(&file).unwrap();
        set_aside(&file, old, "added").unwrap();
    }

    #[test]
    fn folders_are_full_paths_listed_once() {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let folder = |path: &str| -> WatchFolder {
            serde_json::from_value(serde_json::json!({ "path": path })).unwrap()
        };
        let mut good = [
            folder(&format!(" {root}watch ")),
            folder(&format!("{root}b")),
        ];
        assert_eq!(clean(&mut good), Ok(()));
        assert_eq!(good[0].path, format!("{root}watch"));
        for bad in [
            vec![folder("watch")],
            vec![folder("")],
            vec![folder(&format!("{root}a")), folder(&format!("{root}a/"))],
        ] {
            assert!(clean(&mut bad.clone()).is_err(), "{bad:?}");
        }
    }
}
