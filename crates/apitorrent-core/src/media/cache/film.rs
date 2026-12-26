//! One kept file: what of it is here, who reads it, and which part is needed next.

use std::collections::{BTreeSet, HashMap};
use std::fs::{File, OpenOptions};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use apitorrent_transfer::Ranges;
use apitorrent_types::media::MediaEntry;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::media::servers::Server;
use crate::now_ms;

const MIB: u64 = 1024 * 1024;

/// A player has to take this much of a file, or a quarter of a small one, before it counts as
/// played: many read a bit of every file in a folder to show what is in it.
const PLAYED: u64 = 16 * MIB;
/// And it has to go on for this long.
const PLAYED_FOR: Duration = Duration::from_secs(5);
/// Looking at it again after this many milliseconds is a new look, not more of the last one.
const LOOK: i64 = 30_000;
/// Until then this much is fetched ahead of a player,
const AHEAD: u64 = 4 * MIB;
/// with requests for this much.
const STEP: u64 = 8 * MIB;

const VERSION: u32 = 1;
/// A film's data, whether or not all of it is here.
pub(super) const DATA: &str = "part";
/// What is known about it.
pub(super) const ABOUT: &str = "json";
/// The same, while it is written.
pub(super) const NEW: &str = "json.new";

/// What is written down about a kept file.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct About {
    version: u32,
    entry: MediaEntry,
    folders: Vec<MediaEntry>,
    of: BTreeSet<String>,
    dressed: bool,
    have: Ranges,
    used: i64,
}

pub(super) struct Film {
    /// Its id as TVs here know it, and on its server.
    pub id: String,
    pub there: String,
    pub server: Arc<Server>,
    pub size: u64,
    path: PathBuf,
    state: Mutex<State>,
    /// More of it is here, or none of it any more.
    pub changed: watch::Sender<()>,
    /// Someone began to wait for a part.
    pub wanted: Notify,
    /// Ends what is done for it.
    pub end: CancellationToken,
    /// Held while [`About`] is written, or the files are deleted.
    saving: Mutex<()>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each is true or false by itself"
)]
pub(super) struct State {
    pub entry: MediaEntry,
    /// The folders it is in on its server, the nearest first.
    pub folders: Vec<MediaEntry>,
    /// The films it is kept for: it is their subtitles or cover. Empty for what was played.
    pub of: BTreeSet<String>,
    /// Its folders are known, and its subtitles and cover are on their way.
    pub dressed: bool,
    pub have: Ranges,
    /// When it was last played.
    pub used: i64,
    /// All of it is wanted.
    pub whole: bool,
    pub readers: HashMap<u64, Reader>,
    last_reader: u64,
    /// What players took, since the first began.
    served: u64,
    began: Option<Instant>,
    /// A task fetches it.
    pub fetching: bool,
    /// Room for all of it is being made.
    pub promoting: bool,
    /// It isn't kept any longer.
    pub gone: bool,
    /// Something changed that isn't written down.
    pub unsaved: bool,
    /// When its server was last asked about it.
    pub checked: Option<Instant>,
    /// Since when its server says it has no such file.
    pub missing: Option<Instant>,
    file: Weak<File>,
}

/// Where a player is.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reader {
    pub at: u64,
    /// What it needs isn't here.
    pub waiting: Option<Instant>,
}

impl State {
    /// The part that is needed next and isn't `coming`: what a player waits for (the one that
    /// waits longest first), then what the player with the least ahead comes to, then the rest.
    pub fn goal(&self, size: u64, coming: &Ranges) -> Option<Range<u64>> {
        if self.gone {
            return None;
        }
        let mut have = self.have.clone();
        have.extend(coming);
        let ahead = |r: &&Reader| have.len_from(r.at);
        let waiting = self.waiting().filter(|r| ahead(r) == 0);
        let first = waiting.min_by_key(|r| r.waiting).or_else(|| {
            // One that has the rest needs nothing.
            let short = self.readers.values().filter(|r| r.at + ahead(r) < size);
            short.min_by_key(ahead)
        });
        let next = first.and_then(|r| {
            let gap = have.gap_from(r.at, size)?;
            if self.whole {
                return Some(gap);
            }
            (gap.start - r.at < AHEAD).then(|| gap.start..gap.end.min(gap.start + STEP))
        });
        next.or_else(|| self.whole.then(|| have.gap_from(0, size)).flatten())
    }

    /// Where the players are, the one that waits longest first.
    pub fn reading(&self) -> Vec<apitorrent_transfer::Reader> {
        let mut all: Vec<_> = self.readers.values().collect();
        all.sort_unstable_by_key(|r| (r.waiting.is_none(), r.waiting));
        let place = |r: &Reader| apitorrent_transfer::Reader {
            at: r.at,
            waits: self.lacks(r),
        };
        all.into_iter().map(place).collect()
    }

    /// Whether it is really being played, so that all of it is wanted.
    pub fn played(&self, size: u64) -> bool {
        let began = self.began.is_some_and(|t| t.elapsed() >= PLAYED_FOR);
        !self.whole && !self.gone && began && self.served >= PLAYED.min(size / 4)
    }

    /// The players that wait for something.
    fn waiting(&self) -> impl Iterator<Item = &Reader> {
        self.readers.values().filter(|r| self.lacks(r))
    }

    /// Whether a player waits. One whose part just came hasn't noticed yet, but it waits no
    /// longer: making way for it would only break off what it needs next.
    fn lacks(&self, r: &Reader) -> bool {
        r.waiting.is_some() && self.have.len_from(r.at) == 0
    }

    /// A player reads at `at`: how much of the next `most` bytes is here.
    pub fn read(&mut self, reader: u64, at: u64, most: usize) -> usize {
        let here = self.have.len_from(at).min(most as u64);
        let now = Instant::now();
        if self.used < now_ms() - LOOK {
            (self.began, self.served) = (None, 0);
        }
        self.began.get_or_insert(now);
        self.served += here;
        self.used = now_ms();
        self.unsaved = true;
        if let Some(r) = self.readers.get_mut(&reader) {
            r.at = at;
            if here == 0 {
                r.waiting.get_or_insert(now);
            } else {
                r.waiting = None;
            }
        }
        usize::try_from(here).expect("at most what was asked for")
    }
}

impl Film {
    /// Begin to keep a file. Nothing of it is here yet.
    pub fn create(
        root: &Path,
        entry: MediaEntry,
        there: &str,
        server: Arc<Server>,
        end: CancellationToken,
    ) -> io::Result<Self> {
        let size = entry.size.unwrap_or(0);
        let path = root.join(format!("{}.{DATA}", name(&entry.id)));
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)?;
        // Players read the end early, for a film's index.
        apitorrent_engine::storage::set_sparse(&file);
        let about = About {
            version: VERSION,
            entry,
            folders: Vec::new(),
            of: BTreeSet::new(),
            dressed: false,
            have: Ranges::default(),
            used: now_ms(),
        };
        Ok(Self::new(path, about, size, there, server, end))
    }

    fn new(
        path: PathBuf,
        about: About,
        size: u64,
        there: &str,
        server: Arc<Server>,
        end: CancellationToken,
    ) -> Self {
        Self {
            id: about.entry.id.clone(),
            there: there.to_owned(),
            server,
            size,
            path,
            state: Mutex::new(State {
                entry: about.entry,
                folders: about.folders,
                of: about.of,
                dressed: about.dressed,
                have: about.have,
                used: about.used,
                whole: false,
                readers: HashMap::new(),
                last_reader: 0,
                served: 0,
                began: None,
                fetching: false,
                promoting: false,
                gone: false,
                unsaved: false,
                checked: None,
                missing: None,
                file: Weak::new(),
            }),
            changed: watch::Sender::new(()),
            wanted: Notify::new(),
            end,
            saving: Mutex::new(()),
        }
    }

    /// A file kept earlier; `None` when what is written down about it can't be used. `find` gives
    /// the server of an id, and the id there.
    pub fn load(
        root: &Path,
        name_of: &str,
        find: impl FnOnce(&str) -> Option<(Arc<Server>, String)>,
        end: CancellationToken,
    ) -> io::Result<Option<Self>> {
        let about = std::fs::read(root.join(format!("{name_of}.{ABOUT}")))?;
        let Ok(about) = serde_json::from_slice::<About>(&about) else {
            return Ok(None);
        };
        let path = root.join(format!("{name_of}.{DATA}"));
        let length = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let size = about.entry.size.unwrap_or(0);
        let fits = about.version == VERSION
            && name(&about.entry.id) == name_of
            && about.have.sound()
            && about.have.end() <= length.min(size);
        let Some((server, there)) = fits.then(|| find(&about.entry.id)).flatten() else {
            return Ok(None);
        };
        let film = Self::new(path, about, size, &there, server, end);
        // Only those are written down.
        film.state().whole = true;
        Ok(Some(film))
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn complete(&self) -> bool {
        self.state().have.total() == self.size
    }

    /// Someone plays it, or waits for it as part of what they play.
    pub fn matters(&self) -> bool {
        let s = self.state();
        !s.gone && s.have.total() < self.size && (!s.readers.is_empty() || !s.of.is_empty())
    }

    pub fn open(&self) -> io::Result<Arc<File>> {
        let mut s = self.state();
        if let Some(f) = s.file.upgrade() {
            return Ok(f);
        }
        let file = OpenOptions::new().read(true).write(true).open(&self.path)?;
        let file = Arc::new(file);
        s.file = Arc::downgrade(&file);
        Ok(file)
    }

    pub fn add_reader(&self) -> u64 {
        let mut s = self.state();
        s.last_reader += 1;
        let n = s.last_reader;
        s.readers.insert(
            n,
            Reader {
                at: 0,
                waiting: None,
            },
        );
        n
    }

    pub fn remove_reader(&self, n: u64) {
        let mut s = self.state();
        s.readers.remove(&n);
        s.used = now_ms();
        s.unsaved = true;
    }

    /// A part of it was written to the file.
    pub fn add(&self, part: Range<u64>) {
        let mut s = self.state();
        s.have.add(part);
        s.unsaved = true;
        drop(s);
        self.changed.send_replace(());
    }

    /// Write down what is here, once that is safely on the disk.
    pub fn save(&self) -> io::Result<()> {
        let _one = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let about = {
            let mut s = self.state();
            if s.gone || !s.whole {
                return Ok(());
            }
            s.unsaved = false;
            About {
                version: VERSION,
                entry: s.entry.clone(),
                folders: s.folders.clone(),
                of: s.of.clone(),
                dressed: s.dressed,
                have: s.have.clone(),
                used: s.used,
            }
        };
        let write = || {
            self.open()?.sync_data()?;
            let new = self.path.with_extension(NEW);
            let mut file = File::create(&new)?;
            io::Write::write_all(
                &mut file,
                &serde_json::to_vec(&about).expect("an entry serializes"),
            )?;
            file.sync_all()?;
            std::fs::rename(&new, self.path.with_extension(ABOUT))
        };
        write().inspect_err(|_| self.state().unsaved = true)
    }

    /// Keep it no longer: end what is done for it, and delete its files.
    pub fn delete(&self) {
        self.state().gone = true;
        self.end.cancel();
        self.changed.send_replace(());
        let _one = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        // What it says is no longer true once the data goes.
        for ending in [ABOUT, NEW, DATA] {
            let path = self.path.with_extension(ending);
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    tracing::warn!(path = %path.display(), error = %e, "couldn't delete a kept film");
                }
                _ => {}
            }
        }
    }
}

/// What a kept file is called: only such files are ever deleted.
pub(super) fn name(id: &str) -> String {
    hex::encode(&Sha256::digest(id.as_bytes())[..NAME / 2])
}

const NAME: usize = 32;

/// The name and the ending of a file that is one of these.
pub(super) fn named(file: &str) -> Option<(&str, &str)> {
    let (name, ending) = file.split_once('.')?;
    let hash = name.len() == NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'));
    (hash && [DATA, ABOUT, NEW].contains(&ending)).then_some((name, ending))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::servers::tests::{film as entry, server};

    const SIZE: u64 = 1000 * MIB;

    fn none() -> Ranges {
        Ranges::default()
    }

    fn film(root: &Path) -> Film {
        let mut e = server().here(entry()).unwrap();
        e.size = Some(SIZE);
        let server = Arc::new(server());
        Film::create(root, e, "1.2.f0", server, CancellationToken::new()).unwrap()
    }

    #[test]
    fn a_player_that_only_looks_gets_a_little() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(dir.path());
        let mut s = film.state();
        assert_eq!(s.goal(SIZE, &none()), None);
        drop(s);
        let n = film.add_reader();
        s = film.state();
        assert_eq!(s.read(n, 0, 1000), 0);
        assert_eq!(s.goal(SIZE, &none()), Some(0..STEP));
        s.have.add(0..STEP);
        assert_eq!(s.read(n, 0, 1000), 1000);
        assert_eq!(s.goal(SIZE, &none()), None);
        assert_eq!(s.read(n, STEP - AHEAD + 1, 1000), 1000);
        assert_eq!(s.goal(SIZE, &none()), Some(STEP..2 * STEP));
        // The end, for its index.
        assert_eq!(s.read(n, SIZE - 10, 1000), 0);
        assert_eq!(s.goal(SIZE, &none()), Some(SIZE - 10..SIZE));
    }

    #[test]
    fn played_is_more_than_looked_at() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(dir.path());
        let n = film.add_reader();
        let mut s = film.state();
        s.have.add(0..SIZE);
        s.read(n, 0, usize::try_from(PLAYED).unwrap());
        assert!(!s.played(SIZE), "it only began");
        s.began = Instant::now().checked_sub(PLAYED_FOR);
        assert!(s.played(SIZE));
        s.served = PLAYED - 1;
        assert!(!s.played(SIZE), "it took little");
        assert!(s.played(PLAYED), "but of a small file that is much");
        s.whole = true;
        assert!(!s.played(PLAYED), "it is wanted already");

        // Looking at it now and then doesn't add up.
        s.whole = false;
        s.served = PLAYED;
        s.used = now_ms() - LOOK - 1000;
        s.read(n, 0, 1);
        assert!(!s.played(SIZE) && s.served == 1);
    }

    #[test]
    fn who_waits_comes_first_and_the_rest_after() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(dir.path());
        let (a, b) = (film.add_reader(), film.add_reader());
        let mut s = film.state();
        s.whole = true;
        s.have.add(0..100 * MIB);
        s.have.add(500 * MIB..510 * MIB);
        s.read(a, 0, 1);
        s.read(b, 500 * MIB, 1);
        // Nobody waits: the one with the least ahead.
        assert_eq!(s.goal(SIZE, &none()), Some(510 * MIB..SIZE));
        s.read(a, 300 * MIB, 1);
        assert_eq!(s.goal(SIZE, &none()), Some(300 * MIB..500 * MIB));
        // Once that is coming, the other's turn comes, though it doesn't wait.
        let coming = Ranges::from(300 * MIB..320 * MIB);
        assert_eq!(s.goal(SIZE, &coming), Some(510 * MIB..SIZE));
        s.readers.clear();
        assert_eq!(s.goal(SIZE, &none()), Some(100 * MIB..500 * MIB));
        let coming = Ranges::from(100 * MIB..500 * MIB);
        assert_eq!(s.goal(SIZE, &coming), Some(510 * MIB..SIZE));
        s.have.add(0..SIZE);
        assert_eq!(s.goal(SIZE, &none()), None);
    }

    #[test]
    fn who_waits_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(dir.path());
        let (a, b) = (film.add_reader(), film.add_reader());
        let mut s = film.state();
        s.have.add(0..MIB);
        s.read(a, 0, 1);
        s.read(b, 5 * MIB, 1);
        let there = |at, waits| apitorrent_transfer::Reader { at, waits };
        assert_eq!(s.reading(), [there(5 * MIB, true), there(0, false)]);
        // It came, and the player hasn't looked yet.
        s.have.add(5 * MIB..6 * MIB);
        assert!(s.reading().iter().all(|r| !r.waits));
    }

    #[test]
    fn it_is_there_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let film = film(dir.path());
        film.save().unwrap();
        let name_of = name(&film.id);
        let about = dir.path().join(format!("{name_of}.{ABOUT}"));
        assert!(!about.exists(), "nobody played it");

        film.state().whole = true;
        apitorrent_engine::storage::write_all_at(&film.open().unwrap(), b"abc", 0).unwrap();
        film.add(0..3);
        film.save().unwrap();
        let load = |known: bool| {
            let find = |id: &str| {
                assert_eq!(id, "~ab~1.2.f0");
                known.then(|| (Arc::new(server()), "1.2.f0".to_owned()))
            };
            Film::load(dir.path(), &name_of, find, CancellationToken::new()).unwrap()
        };
        let again = load(true).unwrap();
        assert_eq!((again.size, again.state().have.total()), (SIZE, 3));
        assert!(again.state().whole);
        assert!(load(false).is_none(), "its server was removed");
        // The data isn't what the notes say.
        film.open().unwrap().set_len(2).unwrap();
        assert!(load(true).is_none());

        film.delete();
        film.save().unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn names() {
        let n = name("~ab~1.2.f0");
        assert_eq!(named(&format!("{n}.part")), Some((&*n, "part")));
        assert_eq!(named(&format!("{n}.json.new")), Some((&*n, "json.new")));
        for other in [
            "film.part",
            &n,
            &format!("{n}.mkv"),
            &format!("{}.part", n.to_uppercase()),
        ] {
            assert_eq!(named(other), None, "{other}");
        }
    }
}
