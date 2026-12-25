//! The files in a torrent's archives, read in place: listed, and opened like the torrent's own
//! files, without a copy on disk.
//!
//! What an archive holds is read in the background when someone looks (a [`Shelf`]). That takes
//! its headers, which are fetched first, and nothing else. It goes on as long as someone does
//! look, and is kept for a while.
//!
//! Everything is read through [`OpenFile`]s, so all that holds for a torrent's files holds here:
//! only verified pieces, fetched when they are missing, and only for a space that may have them.
//!
//! The formats' readers block, so they run on threads of their own. One that unpacks a file
//! hands it over piece by piece and waits when nobody takes them. It is kept for a moment after
//! its reader went: a player asks for a file in many parts, one after the other.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use apitorrent_engine::FileReader;
use apitorrent_types::unpack::{ArchiveContents, ArchiveFile, ContentsState};
use apitorrent_unpack::{
    Catalog, Direct, Error, Extent, Found, Inner, Kind, Limits, Opened, Part, Parts, Problem,
    read_catalog,
};
use bytes::Bytes;
use tokio::runtime::Handle;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

use crate::content::{CantRead, ContentError, Have, OpenFile};
use crate::files::Picks;
use crate::unpack::{archives_of, validate_passwords, wanted};
use crate::{Core, CoreError, Key};

/// How long the contents of an archive are read on after someone last looked.
const LOOKED: Duration = Duration::from_secs(30);
/// How long they are kept after that.
const KEPT: Duration = Duration::from_secs(600);
/// Of how many archives.
const MOST_KEPT: usize = 512;
/// When to try again after something couldn't be read, such as for want of a peer.
const AGAIN: Duration = Duration::from_secs(5);
/// How many archives' contents are read at once.
const READERS: usize = 4;
/// How long to wait for what is in an archive, when files of it are picked.
const FOUND_WAIT: Duration = Duration::from_secs(10);
/// What finding out whether a password fits may take of memory.
const TRIAL_MEMORY: u64 = 256 << 20;

/// What all files being unpacked may take of memory together, in MiB.
const MEMORY: u32 = 1024;
/// How long a file waits for its share of that.
const MEMORY_WAIT: Duration = Duration::from_secs(10);
/// How much of what was unpacked is kept. A player that starts over asks for what is still on
/// its way to it once more.
const PAST: usize = 8 << 20;
/// How long a file is kept open after its reader went.
const IDLE: Duration = Duration::from_secs(30);
/// How much is read of an archive at a time to unpack it.
const CHUNK: u64 = 256 * 1024;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the core keeps for all of this.
pub(crate) struct Insides {
    shelves: Mutex<HashMap<(Key, usize), Arc<Shelf>>>,
    readers: Arc<Semaphore>,
    memory: Arc<Semaphore>,
    idle: Mutex<Vec<(Instant, Decoder)>>,
    /// Turns true when the core stops.
    closed: watch::Sender<bool>,
}

impl Default for Insides {
    fn default() -> Self {
        Self {
            shelves: Mutex::default(),
            readers: Arc::new(Semaphore::new(READERS)),
            memory: Arc::new(Semaphore::new(MEMORY as usize)),
            idle: Mutex::default(),
            closed: watch::Sender::new(false),
        }
    }
}

/// One archive's contents, as far as they are read.
struct Shelf {
    kind: Kind,
    /// The torrent's files it consists of, as far as they are wanted.
    files: Vec<usize>,
    passwords: Vec<String>,
    looked: Mutex<Instant>,
    status: watch::Sender<Status>,
}

#[derive(Clone, Default)]
struct Status {
    catalog: Option<Arc<Catalog>>,
    /// How the reading ended, and when.
    end: Option<(Instant, Result<(), ContentError>)>,
}

impl Status {
    /// Nothing more comes of it for now.
    fn failed(&self) -> Option<&ContentError> {
        self.end.as_ref().and_then(|(_, r)| r.as_ref().err())
    }
}

impl Shelf {
    fn look(&self) {
        *lock(&self.looked) = Instant::now();
    }

    fn looked(&self) -> Instant {
        *lock(&self.looked)
    }

    /// Whether to read it again, for a set of files and passwords as they are now.
    fn stale(&self, files: &[usize], passwords: &[String]) -> bool {
        if self.files != files {
            return true;
        }
        let status = self.status.borrow();
        let Some((at, end)) = &status.end else {
            return false;
        };
        match end {
            Ok(()) => {
                let lacks = |c: &Arc<Catalog>| c.needs_password() || !still_opens(c, passwords);
                self.passwords != passwords && status.catalog.as_ref().is_some_and(lacks)
            }
            Err(ContentError::PasswordNeeded | ContentError::WrongPassword) => {
                self.passwords != passwords
            }
            Err(ContentError::Archive(_)) => false,
            Err(_) => at.elapsed() >= AGAIN,
        }
    }
}

/// Whether the password a catalog was read with, if any, is still one to use.
fn still_opens(catalog: &Catalog, passwords: &[String]) -> bool {
    let password = catalog.password();
    password.is_none_or(|p| passwords.iter().any(|known| known == p))
}

/// A file in an archive.
pub(crate) struct Within {
    pub path: String,
    pub size: u64,
    pub modified: Option<i64>,
    /// All it takes to read it is here.
    pub finished: bool,
}

/// Which file of an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which<'a> {
    /// By its place in [`ArchiveContents::files`].
    Number(usize),
    Path(&'a str),
}

impl Which<'_> {
    fn find(self, catalog: &Catalog) -> Option<usize> {
        match self {
            Self::Number(n) => (n < catalog.files.len()).then_some(n),
            Self::Path(path) => catalog.files.iter().position(|f| f.path == path),
        }
    }
}

fn why(e: &Error) -> ContentError {
    match e {
        Error::PasswordNeeded => ContentError::PasswordNeeded,
        Error::WrongPassword => ContentError::WrongPassword,
        e => ContentError::Archive(Text::from(e)),
    }
}

impl Core {
    /// The contents of the archive whose first part is file `first` of a torrent, as far as
    /// they are known. Reads on in the background: ask again for the rest.
    ///
    /// Answers with the files from number `from` on, `most` at most.
    pub async fn archive_contents(
        &self,
        key: &Key,
        first: usize,
        from: usize,
        most: usize,
    ) -> Result<ArchiveContents, ContentError> {
        let shelf = self.shelf(key, first)?;
        // Most are read at once: spare the page a second request.
        let mut status = shelf.status.subscribe();
        let ended = status.wait_for(|s| s.end.is_some());
        let _ = tokio::time::timeout(Duration::from_millis(300), ended).await;
        let status = shelf.status.borrow().clone();
        let state = match &status.end {
            None => ContentsState::Reading,
            Some((_, Ok(()))) => ContentsState::Complete,
            Some((_, Err(_))) => ContentsState::Failed,
        };
        let mut out = ArchiveContents {
            state,
            problem: status.failed().map(super::content::ContentError::text),
            code: status.failed().map(|e| e.code().to_owned()),
            needs_password: matches!(
                status.failed(),
                Some(ContentError::PasswordNeeded | ContentError::WrongPassword)
            ),
            left_out: 0,
            total: 0,
            files: Vec::new(),
        };
        let Some(catalog) = status.catalog else {
            return Ok(out);
        };
        // It may still find one.
        out.needs_password |= status.end.is_some() && catalog.needs_password();
        out.left_out = u32::try_from(catalog.left_out).unwrap_or(u32::MAX);
        out.total = u32::try_from(catalog.files.len()).unwrap_or(u32::MAX);
        let have = self.have_of(key).await.ok();
        let picked = self.picked(key, first);
        let files = catalog.files.iter().enumerate().skip(from).take(most);
        out.files = files
            .map(|(number, f)| ArchiveFile {
                number: u32::try_from(number).unwrap_or(u32::MAX),
                path: f.path.clone(),
                size: f.size,
                modified: f.modified.and_then(unix_ms),
                encrypted: f.encrypted,
                pending: f.pending,
                seekable: f.seekable,
                wanted: picked.as_ref().is_none_or(|p| p.contains(&f.path)),
                progress: have.as_ref().map_or(0.0, |h| progress(h, &shelf.files, f)),
            })
            .collect();
        Ok(out)
    }

    /// The files in each of these archives, by their first parts, or `None` for one that can't
    /// be read, or not in time.
    pub(crate) async fn all_inside(
        &self,
        key: &Key,
        firsts: &[usize],
        wait: Duration,
    ) -> Vec<Option<Vec<Within>>> {
        let deadline = tokio::time::Instant::now() + wait;
        let shelves: Vec<_> = firsts.iter().map(|&f| self.shelf(key, f).ok()).collect();
        let have = self.have_of(key).await.ok();
        let mut out = Vec::with_capacity(shelves.len());
        for shelf in shelves {
            let Some(shelf) = shelf else {
                out.push(None);
                continue;
            };
            shelf.look();
            let mut status = shelf.status.subscribe();
            let ended = status.wait_for(|s| s.end.is_some());
            let _ = tokio::time::timeout_at(deadline, ended).await;
            let status = shelf.status.borrow().clone();
            let good = matches!(status.end, Some((_, Ok(()))));
            let catalog = status
                .catalog
                .filter(|c| good && !c.needs_password() && !c.files.is_empty());
            out.push(catalog.map(|c| {
                let of = |f: &Inner| Within {
                    path: f.path.clone(),
                    size: f.size,
                    modified: f.modified.and_then(unix_ms),
                    finished: have
                        .as_ref()
                        .is_some_and(|h| progress(h, &shelf.files, f) >= 1.0),
                };
                c.files.iter().map(of).collect()
            }));
        }
        out
    }

    /// The files that are wanted of an archive, by their paths, when that isn't all of them.
    fn picked(&self, key: &Key, first: usize) -> Option<HashSet<String>> {
        let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
        let picks = torrents.get(key)?.files.picks_of(first)?;
        Some(picks.files.iter().cloned().collect())
    }

    /// Download only some files of an archive, by their numbers, or all of it (`None`). What
    /// says which files are in it is downloaded either way.
    pub async fn pick_inside(
        &self,
        key: &Key,
        first: usize,
        numbers: Option<&[u32]>,
    ) -> Result<(), ContentError> {
        let picks = match numbers {
            None => None,
            Some(numbers) => Some(self.picks(key, first, numbers).await?),
        };
        // All of them is the archive as it is.
        let picks = picks.flatten();
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(ContentError::NotFound)?;
            let archive = u32::try_from(first).map_err(|_| ContentError::NotFound)?;
            e.files.picks.retain(|p| p.archive != archive);
            e.files.picks.extend(picks);
        }
        let saved = self.save_file_options(key).await;
        saved.map_err(|e| CantRead::Failed(Text::of(&e)))?;
        self.wanted_changed(&key.id).await;
        Ok(())
    }

    /// What to download for some files of an archive; `None` when they are all there are.
    async fn picks(
        &self,
        key: &Key,
        first: usize,
        numbers: &[u32],
    ) -> Result<Option<Picks>, ContentError> {
        let shelf = self.shelf(key, first)?;
        let mut status = shelf.status.subscribe();
        let ended = status.wait_for(|s| s.end.is_some());
        let _ = tokio::time::timeout(FOUND_WAIT, ended).await;
        let status = shelf.status.borrow().clone();
        let catalog = match (&status.end, status.catalog) {
            (Some((_, Ok(()))), Some(catalog)) => catalog,
            (Some((_, Err(e))), _) => return Err(e.clone()),
            _ => return Err(ContentError::Reading),
        };
        let chosen: HashSet<usize> = numbers.iter().map(|&n| n as usize).collect();
        if chosen.iter().any(|&n| n >= catalog.files.len()) {
            return Err(ContentError::NotFound);
        }
        if chosen.len() == catalog.files.len() {
            return Ok(None);
        }
        let have = self.have_of(key).await?;
        let mut parts = Vec::with_capacity(shelf.files.len());
        let mut theirs = vec![Vec::new(); shelf.files.len()];
        let mut all = theirs.clone();
        for (n, f) in catalog.files.iter().enumerate() {
            let needs = f.needs().into_iter();
            for e in needs.filter(|e| e.part < shelf.files.len()) {
                let range = e.start..e.start.saturating_add(e.length);
                if chosen.contains(&n) {
                    theirs[e.part].push(range.clone());
                }
                all[e.part].push(range);
            }
        }
        for ((&file, mut wanted), files) in shelf.files.iter().zip(theirs).zip(all) {
            // Whatever is no file's says which files there are.
            wanted.extend(gaps(files, have.length(file)));
            let pieces = wanted.into_iter().map(|r| {
                let r = have.pieces(file, r.start, r.end.saturating_sub(r.start));
                (r.start, r.end)
            });
            let file = u32::try_from(file).map_err(|_| ContentError::NotFound)?;
            parts.push((file, joined(pieces.collect())));
        }
        let files = catalog.files.iter().enumerate();
        Ok(Some(Picks {
            archive: u32::try_from(first).map_err(|_| ContentError::NotFound)?,
            files: files
                .filter(|(n, _)| chosen.contains(n))
                .map(|(_, f)| f.path.clone())
                .collect(),
            parts,
        }))
    }

    /// Store the password of a torrent's archives, or forget it.
    pub async fn set_archive_password(
        &self,
        key: &Key,
        password: Option<String>,
    ) -> Result<(), CoreError> {
        if let Some(p) = &password {
            validate_passwords(std::slice::from_ref(p)).map_err(CoreError::InvalidRequest)?;
        }
        {
            let mut torrents = self.inner.torrents.write().expect("torrents lock poisoned");
            let e = torrents.get_mut(key).ok_or(CoreError::NotFound)?;
            e.files.archive_password = password;
        }
        self.save_file_options(key).await
    }

    /// The archive of a torrent whose first part is file `first`, and the passwords to try.
    fn archive_at(&self, key: &Key, first: usize) -> Result<(Found, Vec<String>), ContentError> {
        let (found, own) = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(ContentError::NotFound)?;
            let found = archives_of(e, |i| wanted(e, i)).1;
            let found = found.into_iter().find(|f| f.parts[0] == first);
            (
                found.ok_or(ContentError::NotFound)?,
                e.files.archive_password.clone(),
            )
        };
        let mut passwords: Vec<String> = own.into_iter().collect();
        passwords.extend(self.settings().unpack_passwords.into_iter().flatten());
        Ok((found, passwords))
    }

    /// The contents of an archive, which are read from now on if they aren't yet.
    fn shelf(&self, key: &Key, first: usize) -> Result<Arc<Shelf>, ContentError> {
        let (found, passwords) = self.archive_at(key, first)?;
        match &found.problem {
            // A RAR tells what is in it volume by volume, any other only at its end.
            Some(Problem::Missing(part)) if found.kind != Kind::Rar => {
                return Err(ContentError::Archive(text!("{part} is missing", part)));
            }
            Some(Problem::SplitZip) => {
                return Err(ContentError::Archive(text!(
                    "a ZIP archive split into .z01, .z02, and so on can't be read"
                )));
            }
            _ => {}
        }
        let files = found.parts[..found.usable].to_vec();
        let mut shelves = lock(&self.inner.insides.shelves);
        shelves.retain(|_, s| s.looked().elapsed() < KEPT);
        let at = (key.clone(), first);
        let old = shelves.get(&at);
        if let Some(shelf) = old.filter(|s| !s.stale(&files, &passwords)) {
            shelf.look();
            return Ok(Arc::clone(shelf));
        }
        let catalog = old
            .and_then(|s| s.status.borrow().catalog.clone())
            .filter(|c| still_opens(c, &passwords));
        let shelf = Arc::new(Shelf {
            kind: found.kind,
            files,
            passwords,
            looked: Mutex::new(Instant::now()),
            // What was known is still good while it is read again.
            status: watch::Sender::new(Status { catalog, end: None }),
        });
        if shelves.len() >= MOST_KEPT
            && let Some(oldest) = shelves
                .iter()
                .min_by_key(|(_, s)| s.looked())
                .map(|(k, _)| k.clone())
        {
            shelves.remove(&oldest);
        }
        shelves.insert(at.clone(), Arc::clone(&shelf));
        drop(shelves);
        self.fill(&at.0, Arc::clone(&shelf));
        Ok(shelf)
    }

    /// Read an archive's contents, on a thread of its own once it is its turn.
    fn fill(&self, key: &Key, shelf: Arc<Shelf>) {
        let core = self.clone();
        let needed = While::Looked(Arc::clone(&shelf));
        let source = Source::new(self, key, &shelf.files, Vec::new(), needed);
        tokio::spawn(async move {
            let readers = Arc::clone(&core.inner.insides.readers);
            let turn = tokio::select! {
                turn = readers.acquire_owned() => turn.ok(),
                () = source.needed.over() => None,
            };
            match turn {
                Some(turn) => core.read_shelf(shelf, source, turn),
                None => core.forget_shelf(&shelf),
            }
        });
    }

    fn forget_shelf(&self, shelf: &Arc<Shelf>) {
        lock(&self.inner.insides.shelves).retain(|_, s| !Arc::ptr_eq(s, shelf));
    }

    fn read_shelf(&self, shelf: Arc<Shelf>, source: Source, turn: OwnedSemaphorePermit) {
        let core = self.clone();
        thread(move || {
            let _turn = turn;
            let source = Arc::new(source);
            let parts: Arc<dyn Parts> = Arc::clone(&source) as _;
            let limits = Limits {
                dictionary: TRIAL_MEMORY,
                ..Limits::default()
            };
            let show = &mut |c: &Catalog| {
                shelf.status.send_modify(|s| {
                    // One that was read before may know more.
                    let more = |old: &Arc<Catalog>| old.files.len() < c.files.len();
                    if s.catalog.as_ref().is_none_or(more) {
                        s.catalog = Some(Arc::new(c.clone()));
                    }
                });
            };
            let read = read_catalog(shelf.kind, &parts, &shelf.passwords, &limits, show);
            let end = match read {
                Ok(c) => {
                    shelf
                        .status
                        .send_modify(|s| s.catalog = Some(Arc::new(c.clone())));
                    Ok(())
                }
                // What kept it from reading says more than what it makes of that.
                Err(e) => Err(source.failed().unwrap_or_else(|| why(&e))),
            };
            if end == Err(CantRead::Gone.into()) {
                // Nobody looks any more.
                core.forget_shelf(&shelf);
            }
            shelf
                .status
                .send_modify(|s| s.end = Some((Instant::now(), end)));
        });
    }

    /// Open a file of the archive whose first part is file `first` of a torrent. Waits until
    /// the archive's contents are read that far.
    pub async fn open_inside(
        &self,
        key: &Key,
        first: usize,
        which: Which<'_>,
    ) -> Result<OpenInside, ContentError> {
        let shelf = self.shelf(key, first)?;
        let mut status = shelf.status.subscribe();
        let (catalog, number) = loop {
            {
                let now = status.borrow_and_update();
                let found = now.catalog.as_ref().and_then(|c| {
                    let i = which.find(c)?;
                    let f = &c.files[i];
                    // Its password may still be looked for.
                    let ready = !f.pending && (!f.encrypted || !c.needs_password());
                    (ready || now.end.is_some()).then(|| (Arc::clone(c), i))
                });
                if let Some((catalog, number)) = found {
                    if !catalog.files[number].pending {
                        break (catalog, number);
                    }
                    // Its last volume isn't wanted, or can't be had.
                    let why = now.failed().cloned();
                    return Err(why.unwrap_or(CantRead::Skipped.into()));
                }
                match &now.end {
                    Some((_, Ok(()))) => return Err(ContentError::NotFound),
                    Some((_, Err(e))) => return Err(e.clone()),
                    None => {}
                }
            }
            shelf.look();
            let _ = tokio::time::timeout(LOOKED / 3, status.changed()).await;
        };
        // This may read a header.
        let opened = {
            let (core, key) = (self.clone(), key.clone());
            let (shelf, catalog) = (Arc::clone(&shelf), Arc::clone(&catalog));
            let needed = While::Looked(Arc::clone(&shelf));
            let source = Arc::new(Source::new(&core, &key, &shelf.files, Vec::new(), needed));
            tokio::task::spawn_blocking(move || {
                let parts: Arc<dyn Parts> = Arc::clone(&source) as _;
                let opened = catalog.open(number, &parts);
                opened.map_err(|e| source.failed().unwrap_or_else(|| why(&e)))
            })
            .await
            .map_err(|e| ContentError::Archive(Text::raw(e)))??
        };
        let file = &catalog.files[number];
        let name = file.path.rsplit('/').next().unwrap_or_default().to_owned();
        let length = file.size;
        let how = match opened {
            Opened::Direct(direct) => {
                let needs = direct.extents(0, length);
                How::Direct(direct, Ahead::new(self, key, &shelf.files, needs))
            }
            Opened::Decoded => How::Decoded {
                shelf,
                catalog,
                decoder: None,
            },
        };
        Ok(OpenInside {
            core: self.clone(),
            key: key.clone(),
            first,
            number,
            name,
            length,
            how,
        })
    }

    /// The core stops: nothing is unpacked or waited for any more.
    pub(crate) fn close_insides(&self) {
        self.inner.insides.closed.send_replace(true);
        lock(&self.inner.insides.idle).clear();
        lock(&self.inner.insides.shelves).clear();
    }
}

fn unix_ms(at: SystemTime) -> Option<i64> {
    match at.duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_millis()).ok(),
        Err(before) => i64::try_from(before.duration().as_millis())
            .ok()
            .map(|ms| -ms),
    }
}

/// What of `length` bytes none of these ranges has.
fn gaps(mut ranges: Vec<Range<u64>>, length: u64) -> Vec<Range<u64>> {
    ranges.sort_unstable_by_key(|r| r.start);
    let mut out = Vec::new();
    let mut at = 0;
    for r in ranges {
        let end = r.start.min(length);
        if at < end {
            out.push(at..end);
        }
        at = at.max(r.end);
    }
    if at < length {
        out.push(at..length);
    }
    out
}

/// The same ranges in order, with those that touch as one, and no empty ones.
fn joined(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.retain(|(from, to)| from < to);
    ranges.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (from, to) in ranges {
        match out.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// How much of what a file in an archive takes is here, from 0 to 1.
fn progress(have: &Have, files: &[usize], f: &Inner) -> f64 {
    let (mut here, mut all) = (0, 0);
    for e in f.needs() {
        let Some(&file) = files.get(e.part) else {
            continue;
        };
        let (h, a) = have.count(file, e.start, e.length);
        here += h;
        all += a;
    }
    if all == 0 {
        return 1.0;
    }
    f64::from(here) / f64::from(all)
}

/// Run something that blocks. Not on one of the runtime's threads: the runtime would wait for
/// it when the server stops.
fn thread(run: impl FnOnce() + Send + 'static) {
    let started = std::thread::Builder::new()
        .name("archive".to_owned())
        .spawn(run);
    if let Err(e) = started {
        tracing::error!(error = %e, "couldn't start a thread to read an archive");
    }
}

/// How long something is worth reading for.
enum While {
    /// Someone looks at what is in the archive.
    Looked(Arc<Shelf>),
    /// Someone takes what is unpacked.
    Taken(mpsc::Sender<Result<Bytes, ContentError>>),
}

impl While {
    /// Returns once it isn't any more.
    async fn over(&self) {
        match self {
            Self::Looked(shelf) => loop {
                let left = LOOKED.saturating_sub(shelf.looked().elapsed());
                if left.is_zero() {
                    return;
                }
                tokio::time::sleep(left).await;
            },
            Self::Taken(to) => to.closed().await,
        }
    }
}

/// Reads an archive's parts through the torrent, and keeps what comes next on its way.
struct Ahead {
    core: Core,
    key: Key,
    /// Which file of the torrent each part is.
    files: Vec<usize>,
    /// What will be read, in order. Nothing else is fetched ahead.
    needs: Vec<Extent>,
    open: tokio::sync::Mutex<Vec<(usize, OpenFile)>>,
}

impl Ahead {
    fn new(core: &Core, key: &Key, files: &[usize], needs: Vec<Extent>) -> Self {
        Self {
            core: core.clone(),
            key: key.clone(),
            files: files.to_vec(),
            needs,
            open: tokio::sync::Mutex::default(),
        }
    }

    async fn take(
        &self,
        open: &mut Vec<(usize, OpenFile)>,
        part: usize,
    ) -> Result<OpenFile, ContentError> {
        if let Some(i) = open.iter().position(|(p, _)| *p == part) {
            return Ok(open.swap_remove(i).1);
        }
        let file = *self.files.get(part).ok_or(ContentError::NotFound)?;
        self.core.open_file(&self.key, file).await
    }

    /// Up to `len` bytes of a part from byte `at`, which must be in it.
    async fn read(&self, part: usize, at: u64, len: u64) -> Result<Bytes, ContentError> {
        let mut open = self.open.lock().await;
        let mut file = self.take(&mut open, part).await?;
        let len = len.min(file.length.saturating_sub(at));
        let end = |e: &Extent| e.start.saturating_add(e.length);
        let here = |e: &Extent| e.part == part && (e.start..end(e)).contains(&at);
        let mut next = Vec::new();
        let (len, until) = match self.needs.iter().position(here) {
            None => (len, at + len),
            Some(i) => {
                let until = end(&self.needs[i]).min(file.length);
                let mut left = FileReader::AHEAD.saturating_sub(until - at);
                for e in &self.needs[i + 1..] {
                    if left == 0 {
                        break;
                    }
                    let mut later = self.take(&mut open, e.part).await?;
                    let stop = e.start.saturating_add(e.length.min(left)).min(later.length);
                    later.prepare(e.start, stop).await;
                    left = left.saturating_sub(stop.saturating_sub(e.start).max(1));
                    next.push((e.part, later));
                }
                (len.min(until - at), until)
            }
        };
        // Any other one was read to its end.
        *open = next;
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        let bytes = file.read_until(at, len, until).await?;
        open.push((part, file));
        Ok(bytes)
    }
}

/// The parts of an archive for the readers of its format, which block.
struct Source {
    ahead: Arc<Ahead>,
    sizes: Vec<u64>,
    runtime: Handle,
    needed: Arc<While>,
    closed: watch::Receiver<bool>,
    failed: Arc<Mutex<Option<ContentError>>>,
}

impl Source {
    fn new(core: &Core, key: &Key, files: &[usize], needs: Vec<Extent>, needed: While) -> Self {
        let sizes = {
            let torrents = core.inner.torrents.read().expect("torrents lock poisoned");
            let of = |e: &crate::Entry| {
                let all = &e.torrent.info.files;
                files.iter().map(|&i| all[i].length).collect()
            };
            torrents.get(key).map(of).unwrap_or_default()
        };
        Self {
            ahead: Arc::new(Ahead::new(core, key, files, needs)),
            sizes,
            runtime: Handle::current(),
            needed: Arc::new(needed),
            closed: core.inner.insides.closed.subscribe(),
            failed: Arc::default(),
        }
    }

    /// What kept a part from being read, first.
    fn failed(&self) -> Option<ContentError> {
        lock(&self.failed).clone()
    }

    /// Wait for something, as long as it is worth it. An error is kept (see [`Self::failed`]).
    fn wait<T>(&self, what: impl Future<Output = Result<T, ContentError>>) -> io::Result<T> {
        let mut closed = self.closed.clone();
        let answer = self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = closed.wait_for(|c| *c) => Err(CantRead::Gone.into()),
                () = self.needed.over() => Err(CantRead::Gone.into()),
                answer = what => answer,
            }
        });
        answer.map_err(|e| {
            lock(&self.failed).get_or_insert_with(|| e.clone());
            io::Error::other(e)
        })
    }

    fn share(&self) -> Self {
        Self {
            ahead: Arc::clone(&self.ahead),
            sizes: Vec::new(),
            runtime: self.runtime.clone(),
            needed: Arc::clone(&self.needed),
            closed: self.closed.clone(),
            failed: Arc::clone(&self.failed),
        }
    }
}

impl Parts for Source {
    fn count(&self) -> usize {
        self.sizes.len()
    }

    fn size(&self, i: usize) -> io::Result<u64> {
        let size = self.sizes.get(i).copied();
        size.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn open(&self, i: usize) -> io::Result<Box<dyn Part>> {
        Ok(Box::new(OnePart {
            source: self.share(),
            part: i,
            size: self.size(i)?,
            at: 0,
            buf: Bytes::new(),
            buf_at: 0,
        }))
    }
}

struct OnePart {
    source: Source,
    part: usize,
    size: u64,
    at: u64,
    /// What was read last, and where that starts.
    buf: Bytes,
    buf_at: u64,
}

impl Read for OnePart {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let left = self.size.saturating_sub(self.at);
        if left == 0 || out.is_empty() {
            return Ok(0);
        }
        let within = |s: &Self| {
            let skip = usize::try_from(s.at.checked_sub(s.buf_at)?).ok()?;
            s.buf.get(skip..).filter(|b| !b.is_empty()).map(<[u8]>::len)
        };
        if within(self).is_none() {
            // Headers are read one by one, and what is behind one isn't here yet.
            let ahead = &self.source.ahead;
            let len = if ahead.needs.is_empty() {
                left.min(out.len() as u64)
            } else {
                left.min(CHUNK)
            };
            self.buf = self.source.wait(ahead.read(self.part, self.at, len))?;
            self.buf_at = self.at;
        }
        let Some(there) = within(self) else {
            return Err(io::ErrorKind::UnexpectedEof.into());
        };
        let n = there.min(out.len());
        let skip = self.buf.len() - there;
        out[..n].copy_from_slice(&self.buf[skip..skip + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for OnePart {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.size.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// A file being unpacked, from its start on.
struct Decoder {
    what: (Key, usize, usize),
    /// Two shelves of one archive can number its files differently.
    shelf: Arc<Shelf>,
    from: mpsc::Receiver<Result<Bytes, ContentError>>,
    /// Up to where it is unpacked, and the last of that.
    at: u64,
    past: VecDeque<Bytes>,
    kept: usize,
}

impl Decoder {
    /// Whether it can still get at byte `at` of the file.
    fn reaches(&self, at: u64) -> bool {
        at >= self.at - self.kept as u64
    }

    async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        let end = from + len as u64;
        while self.at < end {
            let Some(next) = self.from.recv().await else {
                return Err(ContentError::Archive(text!(
                    "the file in it is shorter than it says"
                )));
            };
            let next = next?;
            self.at += next.len() as u64;
            self.kept += next.len();
            self.past.push_back(next);
            while let Some(first) = self.past.front() {
                let without = self.kept - first.len();
                if without < PAST || self.at - without as u64 > from {
                    break;
                }
                self.kept = without;
                self.past.pop_front();
            }
        }
        let mut at = self.at - self.kept as u64;
        let mut out = Vec::with_capacity(len);
        for piece in &self.past {
            let stop = at + piece.len() as u64;
            let (a, b) = (from.max(at), end.min(stop));
            if a < b {
                let of = |x: u64| usize::try_from(x - at).expect("in a piece");
                out.extend_from_slice(&piece[of(a)..of(b)]);
            }
            at = stop;
        }
        Ok(out.into())
    }
}

/// A file in an archive, open for reading.
pub struct OpenInside {
    core: Core,
    key: Key,
    first: usize,
    number: usize,
    /// Its name, without the folder it is in.
    pub name: String,
    pub length: u64,
    how: How,
}

enum How {
    /// It is in the archive as it is, or only encrypted.
    Direct(Direct, Ahead),
    Decoded {
        shelf: Arc<Shelf>,
        catalog: Arc<Catalog>,
        decoder: Option<Decoder>,
    },
}

impl std::fmt::Debug for OpenInside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenInside")
            .field("key", &self.key)
            .field("first", &self.first)
            .field("number", &self.number)
            .finish_non_exhaustive()
    }
}

impl OpenInside {
    /// The file's number in the archive.
    pub fn number(&self) -> usize {
        self.number
    }

    /// `len` bytes from byte `from`, once they are here and unpacked. They must be in the file.
    pub async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        match &mut self.how {
            How::Direct(direct, ahead) => {
                let mut read = Vec::with_capacity(len + 32);
                for e in direct.extents(from, len as u64) {
                    let (mut at, end) = (e.start, e.start + e.length);
                    while at < end {
                        let bytes = ahead.read(e.part, at, end - at).await?;
                        if bytes.is_empty() {
                            return Err(ContentError::Archive(text!("it ends in the middle")));
                        }
                        at += bytes.len() as u64;
                        read.extend_from_slice(&bytes);
                    }
                }
                let done = direct.finish(from, len, read);
                done.map(Bytes::from).map_err(|e| why(&e))
            }
            How::Decoded { .. } => {
                // What is unpacked already is still only for those who may have it.
                self.core.may_read(&self.key, self.first)?;
                let read = self.decoder(from).await?.read(from, len).await;
                if read.is_err()
                    && let How::Decoded { decoder, .. } = &mut self.how
                {
                    // Nothing more comes of it.
                    *decoder = None;
                }
                read
            }
        }
    }

    /// One that gets to byte `from`: the one at hand, one that was left behind, or a new one.
    async fn decoder(&mut self, from: u64) -> Result<&mut Decoder, ContentError> {
        let How::Decoded {
            shelf,
            catalog,
            decoder,
        } = &mut self.how
        else {
            unreachable!("only for files that are unpacked");
        };
        if decoder.as_ref().is_none_or(|d| !d.reaches(from)) {
            if let Some(old) = decoder.take() {
                self.core.put_by(old);
            }
            let what = (self.key.clone(), self.first, self.number);
            let left = {
                let mut idle = lock(&self.core.inner.insides.idle);
                let fits =
                    |d: &Decoder| d.what == what && Arc::ptr_eq(&d.shelf, shelf) && d.reaches(from);
                // The one that has the least to skip.
                let fitting = idle.iter().enumerate().filter(|(_, (_, d))| fits(d));
                let best = fitting.max_by_key(|(_, (_, d))| d.at).map(|(i, _)| i);
                best.map(|i| idle.swap_remove(i).1)
            };
            *decoder = Some(match left {
                Some(d) => d,
                None => self.core.decoder(what, shelf, catalog).await?,
            });
        }
        Ok(decoder.as_mut().expect("just set"))
    }
}

impl Drop for OpenInside {
    fn drop(&mut self) {
        if let How::Decoded { decoder, .. } = &mut self.how
            && let Some(d) = decoder.take()
        {
            self.core.put_by(d);
        }
    }
}

impl Core {
    /// Keep a file that is being unpacked for whoever reads on in it.
    fn put_by(&self, decoder: Decoder) {
        let Ok(runtime) = Handle::try_current() else {
            return;
        };
        if *self.inner.insides.closed.borrow() {
            return;
        }
        lock(&self.inner.insides.idle).push((Instant::now(), decoder));
        let core = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(IDLE).await;
            lock(&core.inner.insides.idle).retain(|(at, _)| at.elapsed() < IDLE);
        });
    }

    /// A share of the memory for unpacking.
    async fn memory_for(&self, bytes: u64) -> Result<OwnedSemaphorePermit, ContentError> {
        let mib = u32::try_from((bytes + PAST as u64) >> 20).unwrap_or(MEMORY);
        let mib = (mib + 2).min(MEMORY);
        let memory = &self.inner.insides.memory;
        if let Ok(share) = Arc::clone(memory).try_acquire_many_owned(mib) {
            return Ok(share);
        }
        // First those that nobody reads.
        lock(&self.inner.insides.idle).clear();
        let share = Arc::clone(memory).acquire_many_owned(mib);
        match tokio::time::timeout(MEMORY_WAIT, share).await {
            Ok(Ok(share)) => Ok(share),
            _ => Err(ContentError::Busy),
        }
    }

    /// Start unpacking a file.
    async fn decoder(
        &self,
        what: (Key, usize, usize),
        shelf: &Arc<Shelf>,
        catalog: &Arc<Catalog>,
    ) -> Result<Decoder, ContentError> {
        let file = &catalog.files[what.2];
        let share = self.memory_for(file.memory).await?;
        let (to, from) = mpsc::channel(4);
        let needed = While::Taken(to.clone());
        let source = Source::new(self, &what.0, &shelf.files, file.needs(), needed);
        let (catalog, number) = (Arc::clone(catalog), what.2);
        thread(move || {
            let _share = share;
            let source = Arc::new(source);
            let parts: Arc<dyn Parts> = Arc::clone(&source) as _;
            let take = {
                let to = to.clone();
                Box::new(move |bytes: &[u8]| {
                    to.blocking_send(Ok(Bytes::copy_from_slice(bytes))).is_ok()
                })
            };
            let done = catalog.decode(number, &parts, &Limits::default(), take);
            if let Err(e) = done {
                let why = source.failed().unwrap_or_else(|| why(&e));
                let _ = to.blocking_send(Err(why));
            }
        });
        Ok(Decoder {
            what,
            shelf: Arc::clone(shelf),
            from,
            at: 0,
            past: VecDeque::new(),
            kept: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::single_range_in_vec_init, reason = "lists of ranges")]
    fn what_is_no_files_is_what_lists_them() {
        assert_eq!(gaps(Vec::new(), 10), [0..10]);
        assert_eq!(gaps(vec![0..10], 10), []);
        // Files of a solid block overlap, and one can end behind its part.
        assert_eq!(
            gaps(vec![5..20, 2..4, 2..9, 30..u64::MAX], 50),
            [0..2, 20..30]
        );
        assert_eq!(gaps(vec![2..4, 60..70], 50), [0..2, 4..50]);
    }

    #[test]
    fn ranges_that_touch_are_one() {
        assert_eq!(
            joined(vec![(4, 6), (0, 0), (1, 2), (2, 3), (5, 9), (12, 13)]),
            [(1, 3), (4, 9), (12, 13)]
        );
    }
}
