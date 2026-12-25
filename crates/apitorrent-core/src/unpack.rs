//! Unpacking the archives in finished torrents (see `apitorrent-unpack` for the archives
//! themselves).
//!
//! When a torrent finishes, or when someone asks, its archives join a queue in the database.
//! One torrent is unpacked at a time, as a job of its space. An archive is unpacked to a
//! temporary folder beside its place and gets its name in one step once it is whole, so
//! nobody ever sees half of one. What was unpacked is written down: those files go with the
//! torrent when it is removed with its files, and aren't leftovers while it is here.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use apitorrent_engine::moves;
use apitorrent_types::unpack::{
    ArchiveState, TorrentArchive, Unpack, UnpackProblem, UnpackReport, UnpackRequest,
};
use apitorrent_types::{JobKind, JobOutcome, Settings};
use apitorrent_unpack::{Archive, Contents, Error, Found, Limits, Listed, Problem, Watch, find};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};

use crate::jobs::Progress;
use crate::tree::listed_as;
use crate::{Core, CoreError, Entry, Key, now_ms, storage};

/// Passwords that can be stored, and how long one can be.
const MAX_PASSWORDS: usize = 100;
const MAX_PASSWORD: usize = 1024;

/// How often an archive is tried whose files moved away while it was read.
const TRIES: u32 = 3;

/// What is known about one of a torrent's archives. Stored as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    /// Its path in the torrent.
    pub archive: String,
    pub state: ArchiveState,
    /// Where its files are, or were to go.
    #[serde(default)]
    pub folder: String,
    /// The folder above it that was there without it: emptied folders go up to here.
    #[serde(default)]
    pub base: String,
    /// The files in `folder`, with `/`, and their sizes.
    #[serde(default)]
    pub files: Vec<(String, u64)>,
    /// The temporary folder, while it is being unpacked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Text>,
    #[serde(default)]
    pub needs_password: bool,
    /// When it got into this state, in Unix milliseconds.
    pub at: i64,
}

impl Record {
    fn waiting(archive: String, at: i64) -> Self {
        Self {
            archive,
            state: ArchiveState::Waiting,
            folder: String::new(),
            base: String::new(),
            files: Vec::new(),
            working: None,
            problem: None,
            needs_password: false,
            at,
        }
    }

    fn fail(&mut self, problem: &Error) {
        self.state = ArchiveState::Failed;
        self.needs_password = matches!(problem, Error::PasswordNeeded | Error::WrongPassword);
        self.problem = Some(problem.text());
        self.files.clear();
        self.working = None;
        self.at = now_ms();
    }

    fn bytes(&self) -> u64 {
        self.files.iter().map(|(_, size)| size).sum()
    }

    fn paths(&self) -> impl Iterator<Item = PathBuf> {
        self.files.iter().map(|(f, _)| below(&self.folder, f))
    }
}

/// The records of a backup, which may come from anywhere: those of archives that were
/// unpacked, where `place` allows their folders.
pub(crate) fn restored(
    rows: &[(String, String)],
    place: impl Fn(&str) -> Result<PathBuf, Text>,
) -> Vec<(String, String)> {
    let here = |(archive, json): &(String, String)| {
        let mut r: Record = serde_json::from_str(json).ok()?;
        let whole = matches!(r.state, ArchiveState::Unpacked | ArchiveState::AlreadyThere);
        let mut names = r.files.iter().flat_map(|(path, _)| path.split('/'));
        if !whole || !names.all(plain_name) || r.archive != *archive {
            return None;
        }
        let (folder, base) = (place(&r.folder).ok()?, place(&r.base).ok()?);
        if folder == base || !folder.starts_with(&base) {
            return None;
        }
        folder.to_str()?.clone_into(&mut r.folder);
        base.to_str()?.clone_into(&mut r.base);
        r.working = None;
        let json = to_json(&r);
        Some((archive.clone(), json))
    };
    rows.iter().filter_map(here).collect()
}

/// A record as the database keeps it.
fn to_json(record: &Record) -> String {
    apitorrent_text::storing(|| serde_json::to_string(record)).expect("a record serializes")
}

/// Whether `name` is one part of a path, and leads nowhere else.
fn plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(p)) if p == name)
        && parts.next().is_none()
        && !name.contains(char::from(0))
        && !(cfg!(windows) && name.contains(':'))
}

/// `path`, with `/`, in `folder`.
fn below(folder: impl AsRef<Path>, path: &str) -> PathBuf {
    path.split('/')
        .fold(folder.as_ref().to_path_buf(), |p, c| p.join(c))
}

/// The state of [`Core`]'s unpacking.
#[derive(Default)]
pub(crate) struct Unpacks {
    state: Mutex<State>,
    /// Something was queued.
    wake: Notify,
}

#[derive(Default)]
struct State {
    /// As in the database.
    records: HashMap<Key, Vec<Record>>,
    running: Option<Running>,
    /// Passwords given for a torrent's next turn.
    passwords: HashMap<Key, String>,
}

struct Running {
    key: Key,
    stop: Arc<AtomicBool>,
    over: watch::Receiver<bool>,
}

impl Unpacks {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("unpacking lock poisoned")
    }

    /// Every file that came out of an archive, or was there already.
    pub fn files(&self) -> Vec<PathBuf> {
        let state = self.lock();
        let records = state.records.values().flatten();
        records.flat_map(Record::paths).collect()
    }

    /// The temporary folders.
    pub fn working(&self) -> Vec<PathBuf> {
        let state = self.lock();
        let records = state.records.values().flatten();
        let working = records.filter_map(|r| r.working.as_ref());
        working.map(PathBuf::from).collect()
    }
}

/// The unpack setting that applies to a torrent in `group`, given its own.
pub(crate) fn effective(settings: &Settings, group: Option<&str>, own: Option<&Unpack>) -> Unpack {
    let of_group = || {
        let group = settings
            .groups
            .iter()
            .find(|g| Some(g.name.as_str()) == group)?;
        group.unpack.as_ref()
    };
    own.or_else(of_group).unwrap_or(&settings.unpack).clone()
}

/// Check a setting before it is saved.
pub(crate) fn validate(u: &Unpack) -> Result<(), Text> {
    let to = u.to.trim();
    if to.is_empty() || Path::new(to).is_absolute() {
        Ok(())
    } else {
        Err(text!(
            "the folder to unpack to must be a full path: {to}",
            to
        ))
    }
}

pub(crate) fn validate_passwords(passwords: &[String]) -> Result<(), Text> {
    if passwords.len() > MAX_PASSWORDS {
        return Err(text!(
            "at most {most} passwords for archives can be stored",
            most = MAX_PASSWORDS
        ));
    }
    if passwords
        .iter()
        .any(|p| p.is_empty() || p.len() > MAX_PASSWORD)
    {
        return Err(text!(
            "a password for archives must have 1 to {most} characters",
            most = MAX_PASSWORD
        ));
    }
    Ok(())
}

/// Where an archive's files go.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    folder: PathBuf,
    base: PathBuf,
}

impl Place {
    /// `first` is where the archive's first part is on disk.
    fn new(found: &Found, first: &Path, setting: &Unpack) -> Self {
        let to = setting.to.trim();
        if to.is_empty() {
            let base = first.parent().unwrap_or(first).to_path_buf();
            let name = found.folder.rsplit('/').next().unwrap_or(&found.folder);
            Self {
                folder: base.join(name),
                base,
            }
        } else {
            Self {
                folder: below(to, &found.folder),
                base: PathBuf::from(to),
            }
        }
    }
}

/// An archive that is about to be unpacked.
struct Work {
    found: Found,
    parts: Vec<PathBuf>,
    place: Place,
}

/// Tells the job how far it is, and the archive when to stop.
struct Follow {
    progress: Arc<Progress>,
    stop: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    /// A folder on the disk that is written to.
    dir: PathBuf,
    floor: u64,
    shown: AtomicU64,
}

impl Follow {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.stopping.load(Ordering::Relaxed)
    }
}

impl Watch for Follow {
    fn stopped(&self) -> bool {
        Self::stopped(self)
    }

    fn progress(&self, done: u64, total: u64) {
        const STEP: u64 = 4 << 20;
        // It starts again from 0 with the next password.
        let shown = self.shown.load(Ordering::Relaxed);
        if done >= shown.saturating_add(STEP) || done < shown || done == total {
            self.shown.store(done, Ordering::Relaxed);
            self.progress.bytes_done(done);
        }
    }

    fn room(&self, more: u64) -> Result<(), Text> {
        room_for(&self.dir, more, self.floor)
    }
}

/// Whether the disk `dir` is on has room for `more` bytes, with `floor` left free.
pub(crate) fn room_for(dir: &Path, more: u64, floor: u64) -> Result<(), Text> {
    match storage::available(dir) {
        Ok(free) if free < more => Err(text!("there isn't enough free space on the disk")),
        Ok(free) if free - more < floor => Err(text!(
            "the disk it goes to would have too little free space left"
        )),
        // When it can't be told, writing will say what is wrong.
        _ => Ok(()),
    }
}

/// What came of one archive.
struct Came {
    state: ArchiveState,
    contents: Contents,
}

/// Unpack one archive to `working`, and give it its name.
fn unpack_one(
    work: &Work,
    passwords: &[String],
    working: &Path,
    follow: Follow,
) -> Result<Came, Error> {
    match &work.found.problem {
        Some(Problem::Missing(part)) => return Err(Error::MissingPart(part.clone())),
        Some(Problem::SplitZip) => {
            return Err(Error::Unsupported(text!(
                "a ZIP archive that is split into .z01, .z02, and so on can't be unpacked"
            )));
        }
        None => {}
    }
    let failed = |doing: Text| move |error| Error::Io { doing, error };
    let folder = &work.place.folder;
    let archive = Archive::open(
        work.found.kind,
        work.parts.clone(),
        passwords,
        Limits::default(),
    )?;
    let contents = archive.contents().clone();
    if moves::taken(folder) {
        // Never over what is there. But when the archive was unpacked before, all is well.
        return if holds(folder, &contents) {
            Ok(Came {
                state: ArchiveState::AlreadyThere,
                contents,
            })
        } else {
            Err(Error::Refused(text!(
                "{folder} is there already, with something else in it",
                folder = folder.display()
            )))
        };
    }
    follow
        .progress
        .bytes_phase(text!("Unpacking"), contents.bytes);
    follow.progress.working_on(&work.found.path);
    let made = moves::create_parents(folder).map_err(failed(text!(
        "couldn't make the folders above {folder}",
        folder = folder.display()
    )))?;
    let follow: Arc<dyn Watch> = Arc::new(follow);
    let result = archive.unpack(working, &follow).and_then(|()| {
        give_name(working, folder).map_err(failed(text!(
            "couldn't make {folder}",
            folder = folder.display()
        )))
    });
    if result.is_err() {
        clear(working);
        moves::remove_made(&made);
    }
    result.map(|()| Came {
        state: ArchiveState::Unpacked,
        contents,
    })
}

/// Whether every file of an archive is in `folder`, with the right size.
fn holds(folder: &Path, contents: &Contents) -> bool {
    contents.files.iter().all(|f| {
        std::fs::symlink_metadata(below(folder, &f.path))
            .is_ok_and(|m| m.is_file() && m.len() == f.size)
    })
}

/// Rename a finished folder. On Windows a virus scanner may still have one of its files open,
/// and then that has to wait a moment.
fn give_name(working: &Path, folder: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match moves::rename_new(working, folder) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && tries < 25 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(200));
            }
            result => {
                if let Some(above) = folder.parent().filter(|_| result.is_ok()) {
                    moves::sync_dir(above);
                }
                return result;
            }
        }
    }
}

/// The start of a temporary folder's name.
const WORKING: &str = ".apitorrent-unpack-";

/// Delete a temporary folder, with all that is in it.
fn clear(working: &Path) {
    let ours = working
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(WORKING));
    if !ours {
        tracing::error!(folder = %working.display(), "not a temporary folder: left alone");
        return;
    }
    match std::fs::remove_dir_all(working) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(folder = %working.display(), error = %e, "could not delete a temporary folder");
        }
        _ => {}
    }
}

/// Files that came out of one archive and go with their torrent.
#[derive(Debug, Clone)]
pub(crate) struct Unpacked {
    folder: PathBuf,
    base: PathBuf,
    pub files: Vec<PathBuf>,
}

/// Remove the folders that are empty now that their files are gone. Reads the disk.
pub(crate) fn prune(unpacked: &[Unpacked]) {
    fn empty(dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            // Never through a link.
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                empty(&e.path());
            }
        }
        let _ = std::fs::remove_dir(dir);
    }
    for u in unpacked {
        if u.files.is_empty() {
            continue;
        }
        empty(&u.folder);
        crate::relocate::prune_empty_dirs(std::slice::from_ref(&u.folder), &u.base);
    }
}

/// Delete files for good, and the folders that are empty then.
pub(crate) fn delete(unpacked: &[Unpacked]) {
    for p in unpacked.iter().flat_map(|u| &u.files) {
        if let Err(e) = std::fs::remove_file(p)
            && e.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(path = %p.display(), error = %e, "could not delete");
        }
    }
    prune(unpacked);
}

/// The archives of an entry: where every file is on disk, and what `find` makes of them.
pub(crate) fn archives_of(e: &Entry, here: impl Fn(usize) -> bool) -> (Vec<PathBuf>, Vec<Found>) {
    let files = &e.torrent.info.files;
    // An archive of a client that marks unfinished files is one before it is finished.
    let ending = e.files.unfinished_ending.as_deref().unwrap_or_default();
    let laid_out: Vec<String> = Core::laid_out_paths(e)
        .iter()
        .zip(files)
        .map(|(p, f)| {
            p.strip_prefix(&e.save_path)
                .ok()
                .filter(|_| !f.is_pad())
                .map(|p| {
                    let names = p.components().map(|c| c.as_os_str().to_string_lossy());
                    let path = names.collect::<Vec<_>>().join("/");
                    match crate::files::finished_name(&path, ending) {
                        Some(name) if !ending.is_empty() => name.to_owned(),
                        _ => path,
                    }
                })
                .unwrap_or_default()
        })
        .collect();
    let listed: Vec<Listed<'_>> = laid_out
        .iter()
        .enumerate()
        .map(|(i, path)| Listed {
            path,
            here: here(i),
        })
        .collect();
    (Core::entry_paths(e), find(&listed))
}

pub(crate) fn wanted(e: &Entry, i: usize) -> bool {
    e.file_priorities.get(i).is_none_or(|&p| p > 0)
}

impl Core {
    /// Check a setting for a torrent in `space`. Like a save path, the folder must be inside
    /// the space's storage roots.
    pub(crate) fn check_unpack(
        &self,
        space: apitorrent_types::spaces::SpaceId,
        u: &Unpack,
    ) -> Result<(), CoreError> {
        validate(u).map_err(CoreError::InvalidRequest)?;
        match u.to.trim() {
            "" => Ok(()),
            to => self.check_save_path(space, Path::new(to)),
        }
    }

    /// Set whether a torrent's archives are unpacked when it finishes (`None` follows its
    /// group's or the instance's). For one that has finished, see [`Self::unpack_now`].
    pub async fn set_unpack(&self, key: &Key, setting: Option<Unpack>) -> Result<(), CoreError> {
        if let Some(u) = &setting {
            self.check_unpack(key.space, u)?;
        }
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            e.files.unpack = setting;
        }
        self.save_file_options(key).await
    }

    /// Unpack every archive of a torrent that is complete and isn't unpacked, whatever the
    /// settings say.
    pub async fn unpack_now(&self, key: &Key, req: UnpackRequest) -> Result<(), CoreError> {
        if let Some(p) = &req.password {
            validate_passwords(std::slice::from_ref(p)).map_err(CoreError::InvalidRequest)?;
        }
        let queued = self.queue_unpacks(key, req.password).await?;
        if queued == 0 {
            return Err(CoreError::InvalidRequest(text!(
                "there is no complete archive in it that isn't unpacked"
            )));
        }
        Ok(())
    }

    /// Queue the archives of torrents that just finished, for those with the setting on.
    pub(crate) async fn unpack_finished(&self, keys: Vec<Key>) {
        let settings = self.settings();
        for key in keys {
            let on = {
                let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
                torrents.get(&key).is_some_and(|e| {
                    // Until it is taken over, the other client does things with its files.
                    e.waiting_in.is_none()
                        && effective(&settings, e.group.as_deref(), e.files.unpack.as_ref()).enabled
                })
            };
            if on && let Err(e) = self.queue_unpacks(&key, None).await {
                tracing::warn!(torrent = %key, error = %e, "could not queue its archives");
            }
        }
    }

    /// Queue a torrent's complete archives that aren't unpacked, and say how many.
    async fn queue_unpacks(&self, key: &Key, password: Option<String>) -> Result<usize, CoreError> {
        let (handle, torrent, placed) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            (e.handle.clone(), Arc::clone(&e.torrent), e.placed.clone())
        };
        let complete = self.complete_files(key, &handle, &torrent, &placed).await;
        let found = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            archives_of(e, |i| complete.get(i).copied().unwrap_or(false)).1
        };
        // Someone may have deleted what was unpacked.
        let known = self.records_of(key);
        let done: Vec<String> = tokio::task::spawn_blocking(move || {
            let there = |r: &Record| match r.state {
                ArchiveState::Waiting | ArchiveState::Unpacking => true,
                ArchiveState::Unpacked | ArchiveState::AlreadyThere => {
                    r.paths().all(|p| moves::taken(&p))
                }
                ArchiveState::NotUnpacked | ArchiveState::Failed => false,
            };
            let done = known.into_iter().filter(there);
            done.map(|r| r.archive).collect()
        })
        .await
        .expect("looking at the files panicked");
        let now = now_ms();
        let new: Vec<Record> = found
            .into_iter()
            .filter(|f| f.kind.unpacks() && !done.contains(&f.path))
            .map(|f| Record::waiting(f.path, now))
            .collect();
        if new.is_empty() {
            return Ok(0);
        }
        let queued = new.len();
        self.save_records(key, &new).await?;
        {
            let mut state = self.inner.unpacks.lock();
            for r in new {
                state.put(key, r);
            }
            if let Some(p) = password {
                state.passwords.insert(key.clone(), p);
            }
        }
        self.inner.unpacks.wake.notify_one();
        Ok(queued)
    }

    fn records_of(&self, key: &Key) -> Vec<Record> {
        let state = self.inner.unpacks.lock();
        state.records.get(key).cloned().unwrap_or_default()
    }

    async fn save_records(&self, key: &Key, records: &[Record]) -> Result<(), CoreError> {
        let rows: Vec<(String, String)> = records
            .iter()
            .map(|r| (r.archive.clone(), to_json(r)))
            .collect();
        let key = key.clone();
        self.db(move |db| db.save_unpacks(&key, &rows)).await
    }

    /// Write down how an archive is doing. Its state here counts, whatever the disk says.
    async fn note_unpack(&self, key: &Key, record: &Record) {
        if !self.inner.unpacks.lock().update(key, record) {
            return; // The torrent was removed.
        }
        if let Err(e) = self.save_records(key, std::slice::from_ref(record)).await {
            tracing::warn!(torrent = %key, error = %e, "could not record an unpacked archive");
        }
    }

    /// Read the queue, and clean up after an archive that was being unpacked when the server
    /// stopped: it starts again.
    pub(crate) async fn restore_unpacks(&self) -> Result<(), CoreError> {
        let mut records: HashMap<Key, Vec<Record>> = HashMap::new();
        for (key, json) in self.db(|db| db.unpacks()).await? {
            match serde_json::from_str::<Record>(&json) {
                Ok(r) => records.entry(key).or_default().push(r),
                Err(e) => {
                    tracing::warn!(torrent = %key, error = %e, "an unpacked archive's record can't be read");
                }
            }
        }
        let mut left = Vec::new();
        let mut again = Vec::new();
        for (key, rows) in &mut records {
            for r in rows
                .iter_mut()
                .filter(|r| r.state == ArchiveState::Unpacking)
            {
                left.extend(r.working.take().map(PathBuf::from));
                r.state = ArchiveState::Waiting;
                again.push((key.clone(), r.clone()));
            }
        }
        tokio::task::spawn_blocking(move || left.iter().for_each(|w| clear(w)))
            .await
            .expect("cleaning up panicked");
        for (key, r) in again {
            self.save_records(&key, &[r]).await?;
        }
        self.inner.unpacks.lock().records = records;
        Ok(())
    }

    /// Take over the records of a torrent from a backup.
    pub(crate) fn know_unpacks(&self, key: &Key, rows: &[(String, String)]) {
        let mut state = self.inner.unpacks.lock();
        for (_, json) in rows {
            state.put(
                key,
                serde_json::from_str(json).expect("written by `restored`"),
            );
        }
    }

    /// Unpack what is queued, until shutdown.
    pub(crate) async fn unpack_loop(self) {
        loop {
            while !self.stopping() {
                let Some((key, stop, over)) = self.inner.unpacks.lock().next() else {
                    break;
                };
                self.unpack_torrent(&key, &stop).await;
                self.inner.unpacks.lock().running = None;
                let _ = over.send(true);
            }
            if self.stopping() {
                return;
            }
            tokio::select! {
                () = self.inner.unpacks.wake.notified() => {}
                () = self.inner.stop.notified() => return,
            }
        }
    }

    /// Unpack everything that is queued for a torrent, as one job.
    async fn unpack_torrent(&self, key: &Key, stop: &Arc<AtomicBool>) {
        let name = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            torrents.get(key).map(|e| e.name().to_owned())
        };
        let mut report = UnpackReport {
            torrent: key.id.clone(),
            name: name.unwrap_or_default(),
            ..UnpackReport::default()
        };
        // Nothing else starts one, and each ends before the next.
        let progress = self.inner.jobs.start(JobKind::Unpack, None, key.space);
        let progress = Arc::new(progress.unwrap_or_else(Progress::none));
        let cancelled = self.inner.jobs.cancellable(progress.id());
        let mut passwords: Vec<String> =
            Vec::from_iter(self.inner.unpacks.lock().passwords.remove(key));
        {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            passwords.extend(
                torrents
                    .get(key)
                    .and_then(|e| e.files.archive_password.clone()),
            );
        }
        passwords.extend(self.settings().unpack_passwords.unwrap_or_default());

        let is_stopped = || cancelled.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed);
        loop {
            let next = {
                let records = self.records_of(key);
                records
                    .into_iter()
                    .find(|r| r.state == ArchiveState::Waiting)
            };
            let Some(mut record) = next else { break };
            if self.stopping() {
                break; // It stays queued.
            }
            let result = if is_stopped() {
                Err(Error::Stopped)
            } else {
                // Removing the torrent and cancelling the job both end it.
                self.unpack_archive(key, &mut record, &passwords, &progress, &[&cancelled, stop])
                    .await
            };
            match result {
                Ok(came) => {
                    record.state = came.state;
                    record.files = came
                        .contents
                        .files
                        .into_iter()
                        .map(|f| (f.path, f.size))
                        .collect();
                    record.working = None;
                    record.at = now_ms();
                    // When another torrent's files are there, they are both torrents'.
                    if self.inner.unpacks.lock().unpacked_to(key, &record.folder) {
                        record.state = ArchiveState::Unpacked;
                    }
                    report.unpacked += 1;
                    report.files = report
                        .files
                        .saturating_add(u32::try_from(record.files.len()).unwrap_or(u32::MAX));
                    report.bytes = report.bytes.saturating_add(came.contents.bytes);
                    tracing::info!(torrent = %key, archive = record.archive, folder = record.folder, "unpacked an archive");
                }
                Err(Error::Stopped) if self.stopping() => {
                    record.state = ArchiveState::Waiting;
                    record.working = None;
                }
                Err(e) => {
                    tracing::warn!(torrent = %key, archive = record.archive, error = %e, "could not unpack an archive");
                    report.problems.push(UnpackProblem {
                        archive: record.archive.clone(),
                        why: e.text(),
                    });
                    record.fail(&e);
                }
            }
            self.note_unpack(key, &record).await;
        }
        if let Some(progress) = Arc::into_inner(progress) {
            progress.finish(if is_stopped() {
                JobOutcome::Cancelled
            } else {
                JobOutcome::Unpack { report }
            });
        }
    }

    /// Unpack one archive, and try again when its files moved away meanwhile.
    async fn unpack_archive(
        &self,
        key: &Key,
        record: &mut Record,
        passwords: &[String],
        progress: &Arc<Progress>,
        stops: &[&Arc<AtomicBool>; 2],
    ) -> Result<Came, Error> {
        let stopped = || stops.iter().any(|s| s.load(Ordering::Relaxed)) || self.stopping();
        // One flag for the archive's own thread, set here when any of them is.
        let stop = Arc::new(AtomicBool::new(false));
        for left in (0..TRIES).rev() {
            let work = self.when_still(key, &record.archive, &stopped).await?;
            let working = work
                .place
                .folder
                .with_file_name(format!("{WORKING}{:08x}", rand::random::<u32>()));
            let written = |p: &Path| {
                p.to_str().map(str::to_owned).ok_or_else(|| {
                    Error::Refused(text!("{path} can't be written down", path = p.display()))
                })
            };
            record.folder = written(&work.place.folder)?;
            record.base = written(&work.place.base)?;
            record.working = Some(written(&working)?);
            record.state = ArchiveState::Unpacking;
            record.problem = None;
            // First, so that it is found after a crash.
            self.note_unpack(key, record).await;

            let follow = Follow {
                progress: Arc::clone(progress),
                stop: Arc::clone(&stop),
                stopping: Arc::clone(&self.inner.stopping),
                dir: work.place.base.clone(),
                floor: self.settings().min_free_space,
                shown: AtomicU64::new(0),
            };
            let (passwords, parts) = (passwords.to_vec(), work.parts.clone());
            let mut task = tokio::task::spawn_blocking(move || {
                unpack_one(&work, &passwords, &working, follow)
            });
            let result = loop {
                tokio::select! {
                    done = &mut task => break done,
                    () = tokio::time::sleep(Duration::from_millis(200)) => {
                        if stopped() {
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
            };
            let result = result.unwrap_or_else(|e| {
                tracing::error!(error = %e, "unpacking an archive panicked");
                Err(Error::Damaged("it can't be read".into()))
            });
            let unreadable = matches!(result, Err(Error::MissingPart(_) | Error::Io { .. }));
            if left > 0 && unreadable && !stopped() {
                let now = self.when_still(key, &record.archive, &stopped).await?;
                if now.parts != parts {
                    continue;
                }
            }
            return result;
        }
        unreachable!("the last try returns")
    }

    /// Where a torrent's archive and its files are, once nothing moves them.
    async fn when_still(
        &self,
        key: &Key,
        archive: &str,
        stopped: &impl Fn() -> bool,
    ) -> Result<Work, Error> {
        let gone = || Error::MissingPart(archive.to_owned());
        loop {
            if stopped() {
                return Err(Error::Stopped);
            }
            let (handle, torrent, placed) = {
                let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
                let e = torrents.get(key).ok_or_else(gone)?;
                (e.handle.clone(), Arc::clone(&e.torrent), e.placed.clone())
            };
            let complete = self.complete_files(key, &handle, &torrent, &placed).await;
            let settings = self.settings();
            {
                let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
                let e = torrents.get(key).ok_or_else(gone)?;
                if !e.moving {
                    let here = |i| complete.get(i).copied().unwrap_or(false);
                    let (paths, found) = archives_of(e, here);
                    let found = found
                        .into_iter()
                        .find(|f| f.path == archive)
                        .ok_or_else(gone)?;
                    let parts: Vec<PathBuf> =
                        found.parts.iter().map(|&i| paths[i].clone()).collect();
                    let setting = effective(&settings, e.group.as_deref(), e.files.unpack.as_ref());
                    return Ok(Work {
                        place: Place::new(&found, &parts[0], &setting),
                        found,
                        parts,
                    });
                }
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// The archives of a torrent, for people.
    pub(crate) fn archives(&self, key: &Key) -> Vec<TorrentArchive> {
        let (found, some) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let Some(e) = torrents.get(key) else {
                return Vec::new();
            };
            let some: HashSet<usize> = e.files.picks.iter().map(|p| p.archive as usize).collect();
            (archives_of(e, |i| wanted(e, i)).1, some)
        };
        let records = self.records_of(key);
        found
            .into_iter()
            .map(|f| {
                let whole = !some.contains(&f.parts[0]);
                let r = records.iter().find(|r| r.archive == f.path);
                let unpacked = r.filter(|r| !r.files.is_empty());
                TorrentArchive {
                    parts: f
                        .parts
                        .iter()
                        .map(|&i| u32::try_from(i).unwrap_or(u32::MAX))
                        .collect(),
                    can_unpack: whole && f.kind.unpacks(),
                    listed_as: listed_as(&f.path, &f),
                    path: f.path,
                    state: r.map(|r| r.state).unwrap_or_default(),
                    folder: unpacked.map(|r| r.folder.clone()),
                    files: unpacked.map_or(0, |r| u32::try_from(r.files.len()).unwrap_or(u32::MAX)),
                    bytes: unpacked.map_or(0, Record::bytes),
                    problem: r.and_then(|r| r.problem.clone()),
                    needs_password: r.is_some_and(|r| r.needs_password),
                }
            })
            .collect()
    }

    /// Stop unpacking a torrent's archives, and don't begin: it is about to be removed.
    pub(crate) async fn stop_unpacking(&self, key: &Key) {
        let over = {
            let mut state = self.inner.unpacks.lock();
            for r in state.records.get_mut(key).into_iter().flatten() {
                if r.state == ArchiveState::Waiting {
                    r.fail(&Error::Stopped);
                }
            }
            state.running.as_ref().filter(|r| r.key == *key).map(|r| {
                r.stop.store(true, Ordering::Relaxed);
                r.over.clone()
            })
        };
        if let Some(mut over) = over {
            // Also over when the loop is gone.
            let _ = over.wait_for(|over| *over).await;
        }
    }

    /// Wait for what is being unpacked to end: the server is stopping.
    pub(crate) async fn unpacking_ended(&self) {
        let over = {
            let state = self.inner.unpacks.lock();
            state.running.as_ref().map(|r| r.over.clone())
        };
        if let Some(mut over) = over {
            let _ = over.wait_for(|over| *over).await;
        }
    }

    /// The files that were unpacked from a torrent and are nobody else's: not another
    /// torrent's, and as they came out of the archive.
    pub(crate) async fn unpacked_files(&self, key: &Key) -> Vec<Unpacked> {
        let mine: Vec<(Unpacked, Vec<u64>)> = {
            let state = self.inner.unpacks.lock();
            let records = state.records.get(key).into_iter().flatten();
            records
                .filter(|r| r.state == ArchiveState::Unpacked)
                .filter(|r| !state.unpacked_to(key, &r.folder))
                .map(|r| {
                    let unpacked = Unpacked {
                        folder: PathBuf::from(&r.folder),
                        base: PathBuf::from(&r.base),
                        files: r.paths().collect(),
                    };
                    (unpacked, r.files.iter().map(|(_, size)| *size).collect())
                })
                .collect()
        };
        let mut out = Vec::with_capacity(mine.len());
        for (mut u, sizes) in mine {
            let used = self.used_elsewhere(key, &u.files).await;
            u = tokio::task::spawn_blocking(move || {
                let mut i = 0;
                u.files.retain(|p| {
                    let ours = !used.contains(&i)
                        && std::fs::symlink_metadata(p)
                            .is_ok_and(|m| m.is_file() && m.len() == sizes[i]);
                    i += 1;
                    ours
                });
                u
            })
            .await
            .expect("looking at the files panicked");
            out.push(u);
        }
        out
    }

    /// Forget a torrent's archives; the database has.
    pub(crate) fn forget_unpacks(&self, key: &Key) {
        let mut state = self.inner.unpacks.lock();
        state.records.remove(key);
        state.passwords.remove(key);
    }
}

impl State {
    /// The next torrent with something in the queue, in the order they joined it. It counts as
    /// running from here on.
    fn next(&mut self) -> Option<(Key, Arc<AtomicBool>, watch::Sender<bool>)> {
        let key = self
            .records
            .iter()
            .filter_map(|(key, records)| {
                let waiting = records.iter().filter(|r| r.state == ArchiveState::Waiting);
                waiting.map(|r| r.at).min().map(|at| (at, key))
            })
            .min_by(|a, b| (a.0, a.1.space, &a.1.id).cmp(&(b.0, b.1.space, &b.1.id)))?
            .1
            .clone();
        let stop = Arc::new(AtomicBool::new(false));
        let (over, is_over) = watch::channel(false);
        self.running = Some(Running {
            key: key.clone(),
            stop: Arc::clone(&stop),
            over: is_over,
        });
        Some((key, stop, over))
    }

    fn put(&mut self, key: &Key, record: Record) {
        let records = self.records.entry(key.clone()).or_default();
        match records.iter_mut().find(|r| r.archive == record.archive) {
            Some(r) => *r = record,
            None => records.push(record),
        }
    }

    /// `false`: it isn't known any more.
    fn update(&mut self, key: &Key, record: &Record) -> bool {
        let mut records = self.records.get_mut(key).into_iter().flatten();
        let known = records.find(|r| r.archive == record.archive);
        known.map(|r| r.clone_from(record)).is_some()
    }

    /// Whether another torrent than `key` unpacked an archive to `folder`.
    fn unpacked_to(&self, key: &Key, folder: &str) -> bool {
        self.records.iter().any(|(k, records)| {
            k != key
                && records
                    .iter()
                    .any(|r| r.state == ArchiveState::Unpacked && r.folder == folder)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_apply_from_the_torrent_up() {
        let mut s = crate::settings::defaults(&apitorrent_engine::SessionConfig::default());
        let on = |to: &str| Unpack {
            enabled: true,
            to: to.to_owned(),
        };
        s.groups = vec![
            serde_json::from_value(serde_json::json!({
                "name": "tv", "labels": ["tv"], "downloadRate": 0, "uploadRate": 0,
                "maxConnections": 0, "unpack": { "enabled": true, "to": "" }
            }))
            .unwrap(),
        ];
        assert!(!effective(&s, None, None).enabled);
        assert!(!effective(&s, Some("other"), None).enabled);
        assert_eq!(effective(&s, Some("tv"), None), on(""));
        assert_eq!(effective(&s, Some("tv"), Some(&on("/x"))), on("/x"));
        assert!(!effective(&s, Some("tv"), Some(&Unpack::default())).enabled);
    }

    #[test]
    fn places() {
        let found = Found {
            kind: apitorrent_unpack::Kind::Rar,
            path: "Show/Subs/subs.rar".into(),
            folder: "Show/Subs/subs".into(),
            parts: vec![0],
            usable: 1,
            problem: None,
        };
        let root = std::env::temp_dir();
        let first = below(&root, "Show/Subs/subs.rar");
        let beside = Place::new(&found, &first, &Unpack::default());
        assert_eq!(beside.folder, below(&root, "Show/Subs/subs"));
        assert_eq!(beside.base, below(&root, "Show/Subs"));
        let to = Unpack {
            enabled: true,
            to: root.join("out").to_string_lossy().into_owned(),
        };
        let chosen = Place::new(&found, &first, &to);
        assert_eq!(chosen.folder, below(&root, "out/Show/Subs/subs"));
        assert_eq!(chosen.base, root.join("out"));
    }

    #[test]
    fn what_can_be_set() {
        let to = |to: &str| Unpack {
            enabled: true,
            to: to.to_owned(),
        };
        assert!(validate(&to("")).is_ok());
        assert!(validate(&to("unpacked")).is_err());
        assert!(validate_passwords(&["a".into()]).is_ok());
        assert!(validate_passwords(&[String::new()]).is_err());
        assert!(validate_passwords(&vec!["a".into(); 101]).is_err());
    }

    /// A backup can come from anywhere, and what a record names is deleted with its torrent.
    #[test]
    fn records_from_a_backup_stay_in_their_folder() {
        let root = std::env::temp_dir();
        let base = root.join("a");
        let row = |state, folder: &Path, file: &str| {
            let mut r = Record::waiting("a/b.zip".into(), 1);
            r.state = state;
            r.folder = folder.to_str().unwrap().into();
            r.base = base.to_str().unwrap().into();
            r.files = vec![(file.into(), 1)];
            (r.archive.clone(), serde_json::to_string(&r).unwrap())
        };
        let done = ArchiveState::Unpacked;
        let b = base.join("b");
        let left = |r: (String, String)| {
            let place = |p: &str| Ok(PathBuf::from(p.replace("from", "to")));
            restored(&[r], place).len()
        };
        assert_eq!(left(row(done, &b, "c/d")), 1);
        assert_eq!(left(row(ArchiveState::Waiting, &b, "c/d")), 0);
        for file in ["../d", "c/../../d", "/d", "", "c//d", "."] {
            assert_eq!(left(row(done, &b, file)), 0, "{file}");
        }
        assert_eq!(left(row(done, &base, "c")), 0);
        assert_eq!(left(row(done, &root.join("z"), "c")), 0);
        let outside = |_: &str| Err(Text::raw("outside"));
        assert_eq!(restored(&[row(done, &b, "c")], outside).len(), 0);
        assert_eq!(left(("other".into(), row(done, &b, "c").1)), 0);
        assert_eq!(left(("a/b.zip".into(), "{}".into())), 0);
    }

    #[test]
    fn only_temporary_folders_are_cleared() {
        let t = tempfile::tempdir().unwrap();
        let theirs = t.path().join("films");
        let ours = t.path().join(".apitorrent-unpack-0000abcd");
        for dir in [&theirs, &ours] {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(dir.join("x"), "x").unwrap();
            clear(dir);
        }
        assert!(theirs.join("x").exists());
        assert!(!ours.exists());
    }

    #[test]
    fn emptied_folders_go_and_others_stay() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("out");
        let folder = below(&base, "Show/disc");
        std::fs::create_dir_all(folder.join("empty/inside")).unwrap();
        std::fs::write(folder.join("a"), "x").unwrap();
        std::fs::write(folder.join("mine"), "x").unwrap();
        let unpacked = [Unpacked {
            folder: folder.clone(),
            base: base.clone(),
            files: vec![folder.join("a")],
        }];
        delete(&unpacked);
        assert!(folder.join("mine").exists() && !folder.join("empty").exists());
        std::fs::remove_file(folder.join("mine")).unwrap();
        delete(&unpacked);
        assert!(base.exists() && !base.join("Show").exists());
    }
}
