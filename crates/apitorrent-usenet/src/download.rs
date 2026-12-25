//! Getting the files of an NZB file: every article from the first server that has it, decoded,
//! checked, and written to its place.
//!
//! The unfinished download is a folder ([`Work::part`]) with a file for each of the post's,
//! named by its number, and [`RECORD`], which says which articles are in them.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apitorrent_fetch::{Backend, Ended, Pace, Progress, Stopped, Work};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::finish;
use crate::nntp::{Answer, NewsError};
use crate::nzb::{Nzb, safe_name};
use crate::pool::{Lease, Pool, Way};
use crate::yenc::{self, Piece};

/// The file that says how far a download is.
const RECORD: &str = "record.json";
/// Articles asked for on a connection before the first has come.
const AHEAD: usize = 3;
/// Articles for one download before another may have the connection.
const TURN: usize = 24;
/// How often an article may take a connection down with it before the server counts as not
/// having it.
const PATIENCE: u8 = 8;
/// How often to look again when there is nothing to do yet.
const LOOK: Duration = Duration::from_secs(1);
/// How often to write down how far it is.
const SAVE: Duration = Duration::from_secs(10);
/// The largest record: some 100 million articles.
const MAX_RECORD: u64 = 32 << 20;
/// The largest article, decoded.
pub(crate) const MAX_PIECE: u64 = 32 << 20;

/// Downloads what an NZB file lists.
#[derive(Debug)]
pub struct Fetch {
    pool: Arc<Pool>,
    way: Way,
    nzb: Arc<Nzb>,
    /// The numbers of the files to leave out.
    skip: HashSet<usize>,
}

/// A file that was downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub at: PathBuf,
    /// One safe path component. Two files never have the same.
    pub name: String,
}

impl Fetch {
    pub fn new(pool: Arc<Pool>, way: Way, nzb: Arc<Nzb>) -> Self {
        Self {
            pool,
            way,
            nzb,
            skip: HashSet::new(),
        }
    }

    /// Leave out these files, by their number in the NZB file.
    #[must_use]
    pub fn skipping(mut self, files: impl IntoIterator<Item = usize>) -> Self {
        self.skip.extend(files);
        self
    }

    async fn fetch(&self, work: &Work) -> Result<Ended, Stopped> {
        if self.pool.is_empty() {
            return Err(Stopped::NewsServer(text!("no Usenet server is set up")));
        }
        // Whoever starts a download wants to know whether it works now.
        self.pool.forgive();
        let (dir, nzb) = (work.part.clone(), self.nzb.clone());
        let record = blocking(move || {
            fs::create_dir_all(&dir)?;
            let planned = finish::is_planned(&dir);
            Ok((!planned).then_some(Record::load(&dir, &nzb)?))
        })
        .await?;
        // It was complete before, and some of its files may be gone from here already.
        let Some(record) = record else {
            return Ok(Ended::Complete);
        };
        let job = Arc::new(Job {
            board: Mutex::new(Board::new(&self.nzb, &self.skip, record, self.pool.len())),
            pool: self.pool.clone(),
            way: self.way.clone(),
            nzb: self.nzb.clone(),
            dir: work.part.clone(),
            pace: work.pace.clone(),
            progress: work.progress.clone(),
            here: AtomicU64::new(0),
            news: Notify::new(),
            // Ends the workers, whoever stopped it.
            stop: work.stop.child_token(),
        });
        let (here, total) = job.board().bytes(&self.nzb, &self.skip);
        job.here.store(here, Ordering::Relaxed);
        job.progress.set_here(here);
        job.progress.set_total(Some(total));

        // Dropped with this future, and the workers with it.
        let mut workers = JoinSet::new();
        for server in 0..self.pool.len() {
            for _ in 0..self.pool.account(server).connections {
                workers.spawn(job.clone().work(server));
            }
        }
        let ended = job.watch(&mut workers).await;
        job.stop.cancel();
        while workers.join_next().await.is_some() {}
        job.progress.set_waiting(None);
        let saved = job.save().await;
        let ended = ended?;
        saved?;
        Ok(ended)
    }
}

impl Backend for Fetch {
    fn run<'a>(
        &'a self,
        work: &'a Work,
    ) -> Pin<Box<dyn Future<Output = Result<Ended, Stopped>> + Send + 'a>> {
        Box::pin(self.fetch(work))
    }
}

/// The files in the folder of a download, with the names they should get: those in the NZB
/// file, else what the articles say.
pub fn fetched(dir: &Path, nzb: &Nzb) -> io::Result<Vec<Fetched>> {
    let record = Record::load(dir, nzb)?;
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    for (n, (file, state)) in nzb.files.iter().zip(&record.files).enumerate() {
        if !state.done.any() {
            continue;
        }
        let name = file
            .name()
            .or_else(|| {
                let name = state.name.as_deref().filter(|n| !n.trim().is_empty());
                name.map(safe_name)
            })
            .unwrap_or_else(|| format!("file {}", n + 1));
        out.push(Fetched {
            at: dir.join(n.to_string()),
            name: unused(name, &mut taken),
        });
    }
    Ok(out)
}

/// The files, by their number, that some of is missing.
pub(crate) fn damaged(dir: &Path, nzb: &Nzb) -> io::Result<Vec<usize>> {
    let record = Record::load(dir, nzb)?;
    let files = nzb.files.iter().zip(&record.files).enumerate();
    let damaged = files.filter(|(_, (file, state))| {
        state.size != Some(state.written) || (0..file.segments.len()).any(|s| !state.done.get(s))
    });
    Ok(damaged.map(|(n, _)| n).collect())
}

/// `name`, or `name (2)` and so on when it is taken. Letters of either case are the same, as
/// they are to some file systems.
pub(crate) fn unused(name: String, taken: &mut HashSet<String>) -> String {
    if taken.insert(name.to_lowercase()) {
        return name;
    }
    let (stem, ending) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name.as_str(), ""),
    };
    (2..=u32::MAX)
        .map(|n| safe_name(&format!("{stem} ({n}){ending}")))
        .find(|n| taken.insert(n.to_lowercase()))
        .expect("there is always another number")
}

/// Which articles are written, by file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    files: Vec<FileRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct FileRecord {
    /// Its name and its length, from the first article that came.
    name: Option<String>,
    size: Option<u64>,
    /// Bytes written.
    written: u64,
    done: Bits,
}

/// A bit for each segment, kept as hex.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
struct Bits(Vec<u8>);

impl Bits {
    fn new(len: usize) -> Self {
        Self(vec![0; len.div_ceil(8)])
    }

    fn get(&self, n: usize) -> bool {
        self.0[n / 8] >> (n % 8) & 1 == 1
    }

    fn set(&mut self, n: usize) {
        self.0[n / 8] |= 1 << (n % 8);
    }

    fn any(&self) -> bool {
        self.0.iter().any(|b| *b != 0)
    }
}

impl From<Bits> for String {
    fn from(bits: Bits) -> Self {
        hex::encode(bits.0)
    }
}

impl TryFrom<String> for Bits {
    type Error = hex::FromHexError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        hex::decode(text).map(Self)
    }
}

impl Record {
    fn new(nzb: &Nzb) -> Self {
        let files = nzb.files.iter().map(|f| FileRecord {
            done: Bits::new(f.segments.len()),
            ..FileRecord::default()
        });
        Self {
            files: files.collect(),
        }
    }

    /// What is in `dir`. Whatever doesn't fit is downloaded again.
    fn load(dir: &Path, nzb: &Nzb) -> io::Result<Self> {
        let new = Self::new(nzb);
        let mut text = String::new();
        match File::open(dir.join(RECORD)) {
            Ok(file) => file.take(MAX_RECORD).read_to_string(&mut text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(new),
            Err(e) => return Err(e),
        };
        let mut record: Self = match serde_json::from_str(&text) {
            Ok(record) => record,
            Err(e) => {
                tracing::warn!(error = %e, "a Usenet download's record is damaged; starting over");
                return Ok(new);
            }
        };
        let fits = |(a, b): (&FileRecord, &FileRecord)| a.done.0.len() == b.done.0.len();
        if record.files.len() != new.files.len() || !record.files.iter().zip(&new.files).all(fits) {
            tracing::warn!("a Usenet download's record is for another post; starting over");
            return Ok(new);
        }
        for (n, (file, new)) in record.files.iter_mut().zip(new.files).enumerate() {
            if file.done.any() && !dir.join(n.to_string()).is_file() {
                *file = new;
            }
        }
        Ok(record)
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        let new = dir.join("record.new");
        let mut file = File::create(&new)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(new, dir.join(RECORD))
    }
}

/// An article: its file and its place among the file's segments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    file: usize,
    segment: usize,
}

/// What is still to be done.
#[derive(Debug)]
struct Board {
    /// The articles to get, by the servers that haven't got them: a bit for each server.
    /// There are only ever a few such sets, so finding the next article is quick.
    waiting: HashMap<u64, VecDeque<Key>>,
    /// Being asked for now, with the servers that haven't got them.
    asked: HashMap<Key, u64>,
    /// Not to be had anywhere.
    missing: usize,
    /// How often each one took a connection down with it.
    losses: HashMap<Key, u8>,
    record: Record,
    /// Files written to since the last [`Job::save`].
    unsynced: HashSet<usize>,
    /// Every server.
    all: u64,
}

/// How a download stands.
#[derive(Debug, PartialEq, Eq)]
enum Standing {
    Going,
    Over,
    /// Only servers that don't work could have the rest: these.
    Stuck(u64),
}

impl Board {
    fn new(nzb: &Nzb, skip: &HashSet<usize>, record: Record, servers: usize) -> Self {
        let mut waiting = VecDeque::new();
        for (n, (file, state)) in nzb.files.iter().zip(&record.files).enumerate() {
            if skip.contains(&n) {
                continue;
            }
            let left = (0..file.segments.len()).filter(|s| !state.done.get(*s));
            waiting.extend(left.map(|segment| Key { file: n, segment }));
        }
        Self {
            waiting: HashMap::from([(0, waiting)]),
            asked: HashMap::new(),
            missing: 0,
            losses: HashMap::new(),
            record,
            unsynced: HashSet::new(),
            all: u64::MAX >> (64 - servers.clamp(1, 64)),
        }
    }

    /// About how much is here, and how much it will be.
    fn bytes(&self, nzb: &Nzb, skip: &HashSet<usize>) -> (u64, u64) {
        let (mut here, mut total) = (0u64, 0u64);
        for (n, (file, state)) in nzb.files.iter().zip(&self.record.files).enumerate() {
            if skip.contains(&n) {
                continue;
            }
            for (s, segment) in file.segments.iter().enumerate() {
                total = total.saturating_add(segment.bytes);
                if state.done.get(s) {
                    here = here.saturating_add(segment.bytes);
                }
            }
        }
        (here, total)
    }

    /// The next article for a server. One that another server which works should be asked
    /// for first is none of its business.
    fn next(&mut self, server: usize, up: u64, before: u64) -> Option<Key> {
        let not_had = self.for_server(server, up, before)?;
        let waiting = self.waiting.get_mut(&not_had)?;
        let key = waiting.pop_front()?;
        if waiting.is_empty() {
            self.waiting.remove(&not_had);
        }
        self.asked.insert(key, not_had);
        Some(key)
    }

    /// The set of articles the server's next is in. `before`: the servers to ask before it.
    fn for_server(&self, server: usize, up: u64, before: u64) -> Option<u64> {
        let sets = self.waiting.iter().filter(|(_, keys)| !keys.is_empty());
        sets.map(|(not_had, _)| *not_had)
            .filter(|not_had| not_had >> server & 1 == 0 && !not_had & before & up == 0)
            // Finish what was begun: those most servers haven't got.
            .max_by_key(|not_had| not_had.count_ones())
    }

    fn done(&mut self, key: Key) {
        self.asked.remove(&key);
        self.losses.remove(&key);
    }

    /// The server hasn't got it, or has a bad one.
    fn not_had(&mut self, key: Key, server: usize) {
        let not_had = self.asked.remove(&key).unwrap_or_default() | 1 << server;
        if not_had == self.all {
            self.missing += 1;
            self.losses.remove(&key);
        } else {
            self.waiting.entry(not_had).or_default().push_back(key);
        }
    }

    /// Nothing came of it. It goes back to the front.
    fn put_back(&mut self, key: Key) {
        if let Some(not_had) = self.asked.remove(&key) {
            self.waiting.entry(not_had).or_default().push_front(key);
        }
    }

    /// The connection was lost while it was being sent.
    fn lost(&mut self, key: Key, server: usize) {
        let losses = self.losses.entry(key).or_default();
        *losses += 1;
        if *losses >= PATIENCE {
            *losses = 0;
            self.not_had(key, server);
        } else {
            self.put_back(key);
        }
    }

    /// The servers that could still have something.
    fn wanted(&self) -> u64 {
        let sets = self.waiting.iter().filter(|(_, keys)| !keys.is_empty());
        sets.fold(0, |all, (not_had, _)| all | (!not_had & self.all))
    }

    fn standing(&self, off: u64) -> Standing {
        if !self.asked.is_empty() {
            return Standing::Going;
        }
        match self.wanted() {
            0 => Standing::Over,
            wanted if wanted & !off == 0 => Standing::Stuck(wanted),
            _ => Standing::Going,
        }
    }

    /// Note what is known of a file from one of its articles, or refuse the article. A lie
    /// about the length must not fill the disk.
    fn accept(&mut self, key: Key, piece: &Piece, nzb: &Nzb) -> bool {
        let file = &mut self.record.files[key.file];
        if file.size.is_some_and(|size| size != piece.size) {
            return false;
        }
        if file.size.is_none() {
            if piece.size > nzb.files[key.file].most_bytes() {
                return false;
            }
            file.size = Some(piece.size);
            file.name = Some(piece.name.clone());
        }
        true
    }

    fn wrote(&mut self, key: Key, len: usize) {
        let file = &mut self.record.files[key.file];
        file.done.set(key.segment);
        file.written = file.written.saturating_add(len as u64);
        self.unsynced.insert(key.file);
        self.done(key);
    }

    /// The files that aren't whole, although every article that is listed came.
    fn short(&self, skip: impl Fn(usize) -> bool) -> usize {
        let files = self.record.files.iter().enumerate();
        files
            .filter(|(n, f)| !skip(*n) && f.size.is_some_and(|size| size != f.written))
            .count()
    }
}

struct Job {
    board: Mutex<Board>,
    pool: Arc<Pool>,
    way: Way,
    nzb: Arc<Nzb>,
    dir: PathBuf,
    pace: Pace,
    progress: Arc<Progress>,
    here: AtomicU64,
    /// Something changed on the board that idle workers may have been waiting for.
    news: Notify,
    stop: CancellationToken,
}

impl Job {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait until the workers are done, and write down how far they are.
    async fn watch(&self, workers: &mut JoinSet<Result<(), Stopped>>) -> Result<Ended, Stopped> {
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut saved = Instant::now();
        loop {
            tokio::select! {
                () = self.stop.cancelled() => return Ok(Ended::Paused),
                worker = workers.join_next() => match worker {
                    Some(Ok(done)) => done?,
                    Some(Err(e)) => return Err(Stopped::Disk(Text::raw(e))),
                    None => break,
                },
                _ = look.tick() => {
                    let wanted = {
                        let board = self.board();
                        board.asked.is_empty().then(|| board.wanted())
                    };
                    // While none that could have it works, say why.
                    let idle = wanted.filter(|w| w & self.pool.up() == 0);
                    self.progress.set_waiting(idle.and_then(|w| self.pool.why(w)));
                    if saved.elapsed() >= SAVE {
                        self.save().await?;
                        saved = Instant::now();
                    }
                }
            }
        }
        if self.stop.is_cancelled() {
            return Ok(Ended::Paused);
        }
        let board = self.board();
        let servers = match board.standing(self.pool.off()) {
            Standing::Over => 0,
            Standing::Stuck(servers) => servers,
            Standing::Going => u64::MAX,
        };
        if servers != 0 {
            let why = self.pool.why(servers);
            return Err(Stopped::NewsServer(
                why.unwrap_or_else(|| text!("no Usenet server works")),
            ));
        }
        match (
            board.missing,
            board.short(|n| !board.record.files[n].done.any()),
        ) {
            (0, 0) => Ok(Ended::Complete),
            (0, short) => Err(Stopped::Incomplete(text!(
                "{short} of its files aren't whole: the NZB file doesn't list all of their parts",
                short
            ))),
            (missing, _) => Err(Stopped::Incomplete(text!(
                "{count, plural, one {# part is} other {# parts are}} missing from all Usenet servers",
                count = missing
            ))),
        }
    }

    /// Use one connection to `server` until there is nothing more to ask it for.
    async fn work(self: Arc<Self>, server: usize) -> Result<(), Stopped> {
        let before = self.asked_before(server);
        loop {
            // Listen first, so that nothing is missed between looking and waiting.
            let news = self.news.notified();
            tokio::pin!(news);
            news.as_mut().enable();
            let (up, off) = (self.pool.up(), self.pool.off());
            let (standing, for_us) = {
                let board = self.board();
                let ours = board.for_server(server, up, before).is_some();
                (board.standing(off), ours && up >> server & 1 == 1)
            };
            if standing != Standing::Going || self.stop.is_cancelled() {
                self.news.notify_waiters();
                return Ok(());
            }
            if for_us {
                let lease = tokio::select! {
                    lease = self.pool.lease(server, &self.way) => lease,
                    () = self.stop.cancelled() => return Ok(()),
                };
                if let Some(lease) = lease {
                    self.take_a_turn(server, before, lease).await?;
                    self.news.notify_waiters();
                    continue;
                }
                // Then it may be a backup's turn.
                if self.pool.up() >> server & 1 == 0 {
                    self.news.notify_waiters();
                }
            }
            tokio::select! {
                () = news => {}
                () = tokio::time::sleep(LOOK) => {}
                () = self.stop.cancelled() => return Ok(()),
            }
        }
    }

    /// The servers whose turn is before this one's.
    fn asked_before(&self, server: usize) -> u64 {
        let level = self.pool.account(server).level;
        (0..self.pool.len())
            .filter(|n| self.pool.account(*n).level < level)
            .fold(0, |all, n| all | 1 << n)
    }

    /// Get some articles over one connection.
    async fn take_a_turn(
        &self,
        server: usize,
        before: u64,
        mut lease: Lease<'_>,
    ) -> Result<(), Stopped> {
        let mut out: VecDeque<Key> = VecDeque::new();
        let mut asked = 0;
        let lost = loop {
            while out.len() < AHEAD && asked < TURN && !self.stop.is_cancelled() {
                let Some(key) = self.board().next(server, self.pool.up(), before) else {
                    break;
                };
                out.push_back(key);
                asked += 1;
                let segment = &self.nzb.files[key.file].segments[key.segment];
                if lease.connection.ask(segment).await.is_err() {
                    // Reading says why better than writing does.
                    break;
                }
            }
            let Some(key) = out.front().copied() else {
                lease.give_back();
                return Ok(());
            };
            let pace = |n| {
                self.progress.count_received(n);
                (self.pace)(n)
            };
            let answer = tokio::select! {
                answer = lease.connection.answer(&pace) => answer,
                // What is underway is fetched again: it could take long.
                () = self.stop.cancelled() => break None,
            };
            match answer {
                Ok(Answer::Body(body)) => {
                    lease.worked();
                    out.pop_front();
                    if let Err(e) = self.store(server, key, body).await {
                        self.put_back(&out);
                        return Err(e);
                    }
                }
                Ok(Answer::Missing) => {
                    lease.worked();
                    out.pop_front();
                    self.board().not_had(key, server);
                    // Perhaps another server's turn.
                    self.news.notify_waiters();
                }
                Err(e) => break Some(e),
            }
        };
        if let Some(why) = lost {
            if let Some(key) = out.pop_front() {
                match why {
                    // Not this article's doing.
                    NewsError::Login(_) | NewsError::Busy(_) => self.board().put_back(key),
                    _ => self.board().lost(key, server),
                }
            }
            self.pool.lost(server, why);
        }
        self.put_back(&out);
        Ok(())
    }

    fn put_back(&self, keys: &VecDeque<Key>) {
        let mut board = self.board();
        for key in keys.iter().rev() {
            board.put_back(*key);
        }
    }

    /// Decode an article and write it to its place.
    async fn store(&self, server: usize, key: Key, body: Vec<u8>) -> Result<(), Stopped> {
        let decoded = tokio::task::spawn_blocking(move || yenc::decode(&body))
            .await
            .map_err(|e| Stopped::Disk(Text::raw(e)))?;
        let piece = match decoded {
            Ok(piece) if self.board().accept(key, &piece, &self.nzb) => piece,
            other => {
                // Another server may have a good one.
                if let Err(why) = other {
                    tracing::debug!(%why, "an article is damaged");
                }
                self.board().not_had(key, server);
                self.news.notify_waiters();
                return Ok(());
            }
        };
        let at = self.dir.join(key.file.to_string());
        let len = piece.data.len();
        let wrote = blocking(move || {
            let file = File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .open(at)?;
            write_at(&file, &piece.data, piece.offset)
        });
        if let Err(e) = wrote.await {
            self.board().put_back(key);
            return Err(e);
        }
        self.board().wrote(key, len);
        let bytes = self.nzb.files[key.file].segments[key.segment].bytes;
        let here = self.here.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.progress.set_here(here);
        Ok(())
    }

    /// Write down which articles are here, once they are on the disk.
    async fn save(&self) -> Result<(), Stopped> {
        let here = self.here.load(Ordering::Relaxed);
        let (record, unsynced) = {
            let mut board = self.board();
            if board.unsynced.is_empty() {
                return Ok(());
            }
            let unsynced = std::mem::take(&mut board.unsynced);
            (board.record.clone(), unsynced)
        };
        let dir = self.dir.clone();
        blocking(move || {
            for n in unsynced {
                let file = File::options().write(true).open(dir.join(n.to_string()))?;
                file.sync_data()?;
            }
            record.save(&dir)
        })
        .await?;
        self.progress.set_written(here);
        Ok(())
    }
}

/// Do something with the disk.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, Stopped> {
    tokio::task::spawn_blocking(f)
        .await
        .unwrap_or_else(|e| Err(io::Error::other(e)))
        .map_err(|e| Stopped::Disk(Text::from(e)))
}

#[cfg(unix)]
fn write_at(file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, data, offset)
}

#[cfg(windows)]
fn write_at(mut file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    use std::io::{Seek as _, SeekFrom};
    // The handle is ours alone.
    file.seek(SeekFrom::Start(offset))?;
    file.write_all(data)
}

#[cfg(test)]
pub(crate) mod tests {
    use apitorrent_netif::Net;

    use super::*;
    use crate::fake::{self, FakeServer, Options, Post};
    use crate::nntp::{Login, Route, Server};
    use crate::pool::Account;

    /// A folder for a download, which isn't there yet. Goes with the other when dropped.
    struct Folder(PathBuf, #[expect(dead_code)] tempfile::TempDir);

    impl Folder {
        fn new() -> Self {
            let around = tempfile::tempdir().unwrap();
            Self(around.path().join("a download"), around)
        }
    }

    pub(crate) fn way() -> Way {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        Way {
            tag: "test".into(),
            route: Route {
                net: Net::unbound(),
                proxy: None,
                tls: Arc::new(tls),
            },
        }
    }

    pub(crate) fn account(server: Server, connections: usize, level: u32) -> Account {
        Account {
            server,
            connections,
            level,
        }
    }

    fn work(dir: &Folder) -> Work {
        Work {
            part: dir.0.clone(),
            pace: Arc::new(|_| Duration::ZERO),
            progress: Arc::default(),
            stop: CancellationToken::new(),
        }
    }

    fn data(len: usize, seed: usize) -> Vec<u8> {
        (0..len)
            .map(|i| u8::try_from((i * 31 + i / 251 + seed) % 256).unwrap())
            .collect()
    }

    fn a_post() -> (Post, Vec<Vec<u8>>) {
        let files = vec![data(100_000, 1), data(5_001, 2), data(1, 3)];
        let named = [
            ("a.bin", &*files[0]),
            ("b.bin", &files[1]),
            ("c.bin", &files[2]),
        ];
        (fake::post(&named, 1000), files)
    }

    /// What a complete download leaves in `dir`: each of its three files has its number in it.
    pub(crate) fn a_download(dir: &Path) -> Nzb {
        fs::create_dir_all(dir).unwrap();
        let nzb = a_post().0.nzb();
        let mut record = Record::new(&nzb);
        for (n, file) in record.files.iter_mut().enumerate() {
            fs::write(dir.join(n.to_string()), n.to_string()).unwrap();
            file.done.set(0);
        }
        record.save(dir).unwrap();
        nzb
    }

    /// Fill `dir` with `files` as if they had been downloaded.
    pub(crate) fn a_folder(dir: &Path, files: &[(String, Vec<u8>)]) -> Nzb {
        fs::create_dir_all(dir).unwrap();
        let named: Vec<_> = files.iter().map(|(n, d)| (n.as_str(), &**d)).collect();
        let nzb = fake::post(&named, 100_000).nzb();
        let mut record = Record::new(&nzb);
        for (n, ((_, data), file)) in files.iter().zip(&mut record.files).enumerate() {
            fs::write(dir.join(n.to_string()), data).unwrap();
            file.done.set(0);
        }
        record.save(dir).unwrap();
        nzb
    }

    fn fetch(accounts: Vec<Account>, post: &Post) -> Fetch {
        Fetch::new(
            Arc::new(Pool::new(accounts).hasty()),
            way(),
            Arc::new(post.nzb()),
        )
    }

    fn check(dir: &Folder, post: &Post, files: &[Vec<u8>]) {
        let fetched = fetched(&dir.0, &post.nzb()).unwrap();
        let names: Vec<_> = fetched.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a.bin", "b.bin", "c.bin"]);
        for (f, data) in fetched.iter().zip(files) {
            assert!(fs::read(&f.at).unwrap() == *data, "{}", f.name);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn downloads_a_post() {
        let news = FakeServer::start(Options {
            connections: Some(4),
            ..Options::default()
        })
        .await;
        let (post, files) = a_post();
        news.add(&post);
        let (dir, fetch) = (
            Folder::new(),
            fetch(vec![account(news.server(), 4, 0)], &post),
        );
        let work = work(&dir);
        assert_eq!(fetch.run(&work).await, Ok(Ended::Complete));
        check(&dir, &post, &files);
        assert!(news.most_connections() <= 4);
        assert_eq!(news.asked().len(), post.articles.len(), "each once");
        let total = post.nzb().bytes();
        assert_eq!(work.progress.total(), Some(total));
        assert_eq!(work.progress.here(), total);
        assert!(work.progress.received() > total);

        // Nothing is left to do.
        assert_eq!(fetch.run(&work).await, Ok(Ended::Complete));
        assert_eq!(news.asked().len(), post.articles.len());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn survives_lost_connections() {
        let news = FakeServer::start(Options {
            hang_up_every: Some(5),
            ..Options::default()
        })
        .await;
        let (post, files) = a_post();
        news.add(&post);
        let (dir, fetch) = (
            Folder::new(),
            fetch(vec![account(news.server(), 3, 0)], &post),
        );
        assert_eq!(fetch.run(&work(&dir)).await, Ok(Ended::Complete));
        check(&dir, &post, &files);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn asks_the_backup_only_for_what_is_missing() {
        let (first, backup) = (
            FakeServer::start(Options::default()).await,
            FakeServer::start(Options::default()).await,
        );
        let (post, files) = a_post();
        first.add(&post);
        backup.add(&post);
        first.set("0.7@news.example.com", None);
        first.set("0.9@news.example.com", Some(b"Removed.\r\n".to_vec()));
        let mut bad = post.articles["1.2@news.example.com"].clone();
        let middle = bad.len() / 2;
        bad[middle] ^= 1;
        first.set("1.2@news.example.com", Some(bad));
        let accounts = vec![
            account(backup.server(), 2, 1),
            account(first.server(), 2, 0),
        ];
        let (dir, fetch) = (Folder::new(), fetch(accounts, &post));
        assert_eq!(fetch.run(&work(&dir)).await, Ok(Ended::Complete));
        check(&dir, &post, &files);
        let mut asked = backup.asked();
        asked.sort();
        assert_eq!(
            asked,
            [
                "0.7@news.example.com",
                "0.9@news.example.com",
                "1.2@news.example.com"
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn says_what_is_missing() {
        let news = FakeServer::start(Options::default()).await;
        let (post, files) = a_post();
        news.add(&post);
        news.set("0.7@news.example.com", None);
        news.set("0.8@news.example.com", None);
        let (dir, fetch) = (
            Folder::new(),
            fetch(vec![account(news.server(), 2, 0)], &post),
        );
        let ended = fetch.run(&work(&dir)).await;
        assert_eq!(
            ended,
            Err(Stopped::Incomplete(text!(
                "{count, plural, one {# part is} other {# parts are}} missing from all Usenet servers",
                count = 2
            )))
        );
        // They turn up, and only they are asked for.
        news.add(&post);
        let before = news.asked().len();
        assert_eq!(fetch.run(&work(&dir)).await, Ok(Ended::Complete));
        assert_eq!(news.asked().len(), before + 2);
        check(&dir, &post, &files);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pauses_and_goes_on() {
        let news = FakeServer::start(Options {
            delay: Duration::from_millis(5),
            ..Options::default()
        })
        .await;
        let (post, files) = a_post();
        news.add(&post);
        let accounts = || vec![account(news.server(), 2, 0)];
        let dir = Folder::new();
        let first = work(&dir);
        let stop = first.stop.clone();
        let progress = first.progress.clone();
        tokio::spawn(async move {
            while progress.here() < 20_000 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            stop.cancel();
        });
        let ended = fetch(accounts(), &post).run(&first).await;
        assert_eq!(ended, Ok(Ended::Paused));
        let before = news.asked().len();
        assert!(before < post.articles.len());
        // As after a restart.
        let ended = fetch(accounts(), &post).run(&work(&dir)).await;
        assert_eq!(ended, Ok(Ended::Complete));
        check(&dir, &post, &files);
        // Only what was underway came twice.
        let twice = news.asked().len() - post.articles.len();
        assert!(twice <= 2 * AHEAD, "{twice}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shares_the_connections() {
        let news = FakeServer::start(Options {
            connections: Some(2),
            delay: Duration::from_millis(1),
            ..Options::default()
        })
        .await;
        let (post, files) = a_post();
        news.add(&post);
        let pool = Arc::new(Pool::new(vec![account(news.server(), 2, 0)]).hasty());
        let nzb = Arc::new(post.nzb());
        let (one, two) = (Folder::new(), Folder::new());
        let mut other = way();
        other.tag = "another network".into();
        let (a, b) = (
            Fetch::new(pool.clone(), way(), nzb.clone()),
            Fetch::new(pool, other, nzb),
        );
        let (work_a, work_b) = (work(&one), work(&two));
        let ended = tokio::join!(a.run(&work_a), b.run(&work_b));
        assert_eq!(ended, (Ok(Ended::Complete), Ok(Ended::Complete)));
        check(&one, &post, &files);
        check(&two, &post, &files);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_login_ends_it() {
        let news = FakeServer::start(Options {
            login: Some(("joe".into(), "secret".into())),
            ..Options::default()
        })
        .await;
        let (post, files) = a_post();
        news.add(&post);
        let mut server = news.server();
        let mut login = Login {
            user: "joe".into(),
            password: "wrong".into(),
        };
        server.login = Some(login.clone());
        let dir = Folder::new();
        let ended = fetch(vec![account(server.clone(), 3, 0)], &post)
            .run(&work(&dir))
            .await;
        let Err(Stopped::NewsServer(why)) = ended else {
            panic!("{ended:?}")
        };
        assert!(
            why.to_string().contains("refused the login") && !why.to_string().contains("wrong"),
            "{why}"
        );

        // Another server makes up for it.
        let open = FakeServer::start(Options::default()).await;
        open.add(&post);
        let both = vec![account(server.clone(), 3, 0), account(open.server(), 3, 1)];
        assert_eq!(
            fetch(both, &post).run(&work(&dir)).await,
            Ok(Ended::Complete)
        );
        check(&dir, &post, &files);

        login.password = "secret".into();
        server.login = Some(login);
        let dir = Folder::new();
        let ended = fetch(vec![account(server, 3, 0)], &post)
            .run(&work(&dir))
            .await;
        assert_eq!(ended, Ok(Ended::Complete));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn waits_for_a_server_that_is_away() {
        // A port nobody listens on.
        let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = gone.local_addr().unwrap().port();
        drop(gone);
        let server = Server {
            host: "127.0.0.1".into(),
            port,
            tls: false,
            login: None,
        };
        let (post, _) = a_post();
        let dir = Folder::new();
        let work = work(&dir);
        let (stop, progress) = (work.stop.clone(), work.progress.clone());
        let watching = tokio::spawn(async move {
            let why = loop {
                if let Some(why) = progress.waiting() {
                    break why;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            };
            stop.cancel();
            why
        });
        let ended = fetch(vec![account(server, 2, 0)], &post).run(&work).await;
        assert_eq!(ended, Ok(Ended::Paused));
        let why = watching.await.unwrap();
        assert!(
            why.to_string()
                .starts_with("127.0.0.1: can't reach the server"),
            "{why}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn leaves_out_what_it_is_told_to() {
        let news = FakeServer::start(Options::default()).await;
        let (post, _) = a_post();
        news.add(&post);
        let dir = Folder::new();
        let fetch = fetch(vec![account(news.server(), 2, 0)], &post).skipping([0]);
        let work = work(&dir);
        assert_eq!(fetch.run(&work).await, Ok(Ended::Complete));
        assert_eq!(news.asked().len(), 7);
        assert_eq!(fetched(&dir.0, &post.nzb()).unwrap().len(), 2);
        assert_eq!(work.progress.total(), Some(work.progress.here()));
    }

    #[tokio::test]
    async fn no_servers() {
        let (post, _) = a_post();
        let ended = fetch(Vec::new(), &post).run(&work(&Folder::new())).await;
        assert!(matches!(ended, Err(Stopped::NewsServer(_))), "{ended:?}");
    }

    #[test]
    fn a_lie_about_the_size_is_refused() {
        let nzb = a_post().0.nzb();
        let mut board = Board::new(&nzb, &HashSet::new(), Record::new(&nzb), 1);
        let piece = |size| Piece {
            name: "x".into(),
            size,
            offset: size - 1,
            data: vec![0],
        };
        let key = Key {
            file: 0,
            segment: 0,
        };
        assert!(!board.accept(key, &piece(1 << 40), &nzb));
        assert!(board.accept(key, &piece(100_000), &nzb));
        assert!(!board.accept(key, &piece(100_001), &nzb), "they disagree");
    }

    #[test]
    fn names_are_never_the_same() {
        let mut taken = HashSet::new();
        let mut name = |n: &str| unused(n.into(), &mut taken);
        assert_eq!(name("a.bin"), "a.bin");
        assert_eq!(name("A.bin"), "A (2).bin");
        assert_eq!(name("a.bin"), "a (3).bin");
        assert_eq!(name(".x"), ".x");
        assert_eq!(name(".x"), ".x (2)");
    }

    #[test]
    fn a_strange_record_starts_over() {
        let dir = Folder::new();
        fs::create_dir_all(&dir.0).unwrap();
        let nzb = a_post().0.nzb();
        let new = Record::new(&nzb);
        for text in ["", "{}", r#"{"files":[]}"#, "\u{0}"] {
            fs::write(dir.0.join(RECORD), text).unwrap();
            assert_eq!(Record::load(&dir.0, &nzb).unwrap(), new, "{text}");
        }
        let mut some = new.clone();
        some.files[1].done.set(3);
        some.save(&dir.0).unwrap();
        assert_eq!(Record::load(&dir.0, &nzb).unwrap(), new, "its file is gone");
        fs::write(dir.0.join("1"), "x").unwrap();
        assert_eq!(Record::load(&dir.0, &nzb).unwrap(), some);
    }
}
