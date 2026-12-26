//! The files being saved from the server to this computer, in the order they were asked for.
//!
//! The app owns them, not a page: a page is loaded anew for every space, and what one waits for
//! is lost then. They wait their turn, go on where they were when the connection comes back, and
//! are kept in a file, so that they also go on after the app was restarted.

use apitorrent_text::{Text, text};
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncSeekExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

use crate::backend::Answer;
use crate::profiles::write_atomically;
use crate::saving::{Refusal, refusal};

/// How often the pages hear how far the saves are.
const TELL_EVERY: Duration = Duration::from_millis(500);

/// How often what was written is made safe from a crash. A save goes on from there after one.
const SYNC_EVERY: Duration = Duration::from_secs(10);

/// How long a server may take to start answering. It gives up on a file itself after 45 s.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

/// A longer silence is a connection that went away, as one does when the computer sleeps.
const SILENCE: Duration = Duration::from_secs(45);

/// How long to wait before trying again, at first and at most.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MOST: Duration = Duration::from_secs(30);

/// How many are saved at once unless the user says.
const AT_ONCE: u32 = 3;

/// Saved ones that stay in the list.
const KEEP_DONE: usize = 20;

/// What is wrong, with the server's code for it if it gave one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    status: u16,
    code: String,
    message: Text,
}

impl Problem {
    fn new(message: Text) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

impl From<Refusal> for Problem {
    fn from(r: Refusal) -> Self {
        Self {
            status: r.status,
            code: r.code,
            message: r.message,
        }
    }
}

/// A file to save, as it is kept in the app's file.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Save {
    /// The page's number for it.
    pub id: u32,
    /// The connection it comes from.
    pub profile: String,
    /// Its API path there.
    pub path: String,
    pub name: String,
    pub to: PathBuf,
    /// Where it is until it is whole.
    pub part: PathBuf,
    #[serde(default)]
    total: Option<u64>,
    /// The server's tag for it, once it is known that a part of it can be asked for.
    #[serde(default)]
    tag: Option<String>,
    /// How much of it is safely on the disk.
    #[serde(default)]
    safe: u64,
    /// Why it ended, if it did.
    #[serde(default)]
    failed: Option<Problem>,
    /// The user stopped it. What there is of it stays, and it goes on when they say so.
    #[serde(default)]
    stopped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Waits for its turn.
    Queued,
    /// Waits for the app to be connected to its server, which runs in the app itself.
    Away,
    Saving,
    /// Interrupted, and tried again in a moment.
    Retrying,
    /// By the user, until they go on with it.
    Stopped,
    Failed,
    Done,
}

/// What a page shows of a save.
#[derive(Debug, Clone, Serialize)]
pub struct SaveView {
    id: u32,
    name: String,
    state: Phase,
    done: u64,
    /// `None` when the server didn't say.
    total: Option<u64>,
    /// Bytes a second.
    rate: u64,
    problem: Option<Problem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavesView {
    /// Counts up: a page drops one older than it has.
    rev: u64,
    /// How many at once; `None` for all.
    at_once: Option<u32>,
    saves: Vec<SaveView>,
}

/// What a running save is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signal {
    Go,
    /// Back in the queue.
    Pause,
    /// The server in the app stops.
    Away,
    /// The user stopped it.
    Stop,
    /// The user doesn't want what there is of it any more.
    Drop,
}

struct Entry {
    save: Save,
    phase: Phase,
    done: u64,
    problem: Option<Problem>,
    rate: u64,
    /// When, and how far it was, as the rate was last measured.
    mark: (Instant, u64),
    /// Set while a task works on it.
    signal: Option<watch::Sender<Signal>>,
}

impl Entry {
    fn new(save: Save) -> Self {
        Self {
            phase: match save.failed {
                Some(_) => Phase::Failed,
                None if save.stopped => Phase::Stopped,
                None => Phase::Queued,
            },
            done: save.safe,
            problem: save.failed.clone(),
            rate: 0,
            mark: (Instant::now(), save.safe),
            signal: None,
            save,
        }
    }

    /// Whether a task works on it, and wasn't told to stop.
    fn goes(&self) -> bool {
        let signal = self.signal.as_ref();
        signal.is_some_and(|s| *s.borrow() == Signal::Go)
    }

    /// Whether it waits for the user.
    fn rests(&self) -> bool {
        matches!(self.phase, Phase::Stopped | Phase::Failed)
    }

    fn tell(&self, signal: Signal) {
        if let Some(s) = &self.signal {
            s.send_replace(signal);
        }
    }

    fn view(&self) -> SaveView {
        SaveView {
            id: self.save.id,
            name: self.save.name.clone(),
            state: self.phase,
            done: self.done,
            total: self.save.total,
            rate: self.rate,
            problem: self.problem.clone(),
        }
    }
}

#[derive(Default)]
struct State {
    at_once: Option<u32>,
    list: Vec<Entry>,
    /// Every number a page has used: one that comes again was sent twice.
    seen: HashSet<u32>,
    rev: u64,
    told: Option<Instant>,
}

impl State {
    fn get(&mut self, id: u32) -> Option<&mut Entry> {
        self.list.iter_mut().find(|e| e.save.id == id)
    }

    fn view(&mut self) -> SavesView {
        self.rev += 1;
        self.told = Some(Instant::now());
        SavesView {
            rev: self.rev,
            at_once: self.at_once,
            saves: self.list.iter().map(Entry::view).collect(),
        }
    }
}

/// `saves.json`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    at_once: Option<u32>,
    saves: Vec<Save>,
}

/// What to ask a server for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub profile: String,
    pub path: String,
    pub range: Option<String>,
    /// Only that range of it if it still has this tag, else all of it.
    pub tag: Option<String>,
}

/// Why a server wasn't asked.
#[derive(Debug)]
pub enum NoAnswer {
    /// It runs in the app, and doesn't now.
    Away,
    /// The connection was removed.
    Removed,
    Failed(Text),
}

type Answering = Pin<Box<dyn Future<Output = Result<Answer, NoAnswer>> + Send>>;

/// How the saves reach the rest of the app.
pub struct Links {
    pub ask: Box<dyn Fn(Ask) -> Answering + Send + Sync>,
    pub tell: Box<dyn Fn(SavesView) + Send + Sync>,
}

/// How a save's task ended.
enum End {
    Saved,
    Told(Signal),
    Failed(Problem),
}

/// What stopped one try.
enum Trouble {
    End(End),
    Again(Problem),
}

struct Shared {
    state: Mutex<State>,
    file: PathBuf,
    links: OnceLock<Links>,
    retry_first: Duration,
}

#[derive(Clone)]
pub struct Saves(Arc<Shared>);

impl Saves {
    /// The saves kept in `file`. They start with [`Self::start`].
    pub fn open(file: PathBuf) -> Self {
        Self::with_retry(file, RETRY_FIRST)
    }

    fn with_retry(file: PathBuf, retry_first: Duration) -> Self {
        let kept = read_kept(&file).unwrap_or(Kept {
            at_once: Some(AT_ONCE),
            saves: Vec::new(),
        });
        let state = State {
            at_once: kept.at_once,
            seen: kept.saves.iter().map(|s| s.id).collect(),
            list: kept.saves.into_iter().map(Entry::new).collect(),
            ..State::default()
        };
        Self(Arc::new(Shared {
            state: Mutex::new(state),
            file,
            links: OnceLock::new(),
            retry_first,
        }))
    }

    /// Start with what was left. Once, when the app is up.
    pub fn start(&self, links: Links) {
        if self.0.links.set(links).is_ok() {
            self.pump();
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().expect("not poisoned")
    }

    pub fn view(&self) -> SavesView {
        self.state().view()
    }

    /// Whether a page's number is new. One that isn't was sent twice, as Tauri does with a call
    /// that a page left behind.
    pub fn is_new(&self, id: u32) -> bool {
        self.state().seen.insert(id)
    }

    /// Add one to the end of the queue. `to` is where the user wants it. One of the same file to
    /// the same place that was stopped or failed goes on instead.
    pub fn add(
        &self,
        id: u32,
        (profile, path): (String, String),
        name: String,
        to: PathBuf,
    ) -> Result<(), Text> {
        if to.to_str().is_none() {
            return Err(text!(
                "{path} isn't a name that can be kept",
                path = to.display()
            ));
        }
        let there = {
            let state = self.state();
            let mut open = state.list.iter().filter(|e| e.phase != Phase::Done);
            open.find(|e| e.save.to == to).map(|e| {
                let same = e.save.profile == profile && e.save.path == path;
                (e.save.id, same && e.rests())
            })
        };
        match there {
            Some((there, true)) => {
                self.retry(there);
                return Ok(());
            }
            Some(_) => {
                return Err(text!(
                    "Already in your downloads: {path}",
                    path = to.display()
                ));
            }
            None => {}
        }
        let part =
            new_part(&to).map_err(|e| text!("can't write {path}", path = to.display(); e))?;
        self.state().list.push(Entry::new(Save {
            id,
            profile,
            path,
            name,
            to,
            part,
            total: None,
            tag: None,
            safe: 0,
            failed: None,
            stopped: false,
        }));
        self.changed();
        self.pump();
        Ok(())
    }

    /// Stop one until the user goes on with it. What there is of it stays.
    pub fn stop(&self, id: u32) {
        if let Some(e) = self.state().get(id)
            && !e.rests()
            && e.phase != Phase::Done
        {
            e.save.stopped = true;
            if e.signal.is_some() {
                // Its task makes safe what it has first.
                e.tell(Signal::Stop);
            } else {
                e.phase = Phase::Stopped;
            }
        }
        self.changed();
        self.pump();
    }

    /// Take one out of the list, and what is there of it unless it is whole.
    pub fn remove(&self, id: u32) {
        let entry = {
            let mut state = self.state();
            let at = state.list.iter().position(|e| e.save.id == id);
            at.map(|i| state.list.remove(i))
        };
        let Some(entry) = entry else { return };
        if entry.signal.is_some() {
            // Its task removes what is there, once it doesn't write any more.
            entry.tell(Signal::Drop);
        } else if entry.phase != Phase::Done {
            remove_part(&entry.save.part);
        }
        self.changed();
        self.pump();
    }

    /// Take the saved ones out of the list.
    pub fn clear(&self) {
        self.state().list.retain(|e| e.phase != Phase::Done);
        self.changed();
    }

    /// Go on with one that was stopped or failed.
    pub fn retry(&self, id: u32) {
        if let Some(e) = self.state().get(id)
            && e.rests()
        {
            e.phase = Phase::Queued;
            e.problem = None;
            e.save.failed = None;
            e.save.stopped = false;
        }
        self.changed();
        self.pump();
    }

    /// Save so many at once, or all. The latest ones over that wait again, unless they would
    /// have to start over.
    pub fn set_at_once(&self, at_once: Option<u32>) {
        {
            let mut state = self.state();
            state.at_once = at_once;
            if let Some(most) = at_once {
                let going = state.list.iter().filter(|e| e.goes()).count();
                let over = going.saturating_sub(most as usize);
                let latest = state.list.iter().rev();
                let latest = latest.filter(|e| e.goes() && (e.save.tag.is_some() || e.done == 0));
                for e in latest.take(over) {
                    e.tell(Signal::Pause);
                }
            }
        }
        self.changed();
        self.pump();
    }

    /// The app connected to a server: what waits for the one in the app may go on.
    pub fn connected(&self) {
        for e in &mut self.state().list {
            if e.phase == Phase::Away {
                e.phase = Phase::Queued;
            }
        }
        self.changed();
        self.pump();
    }

    /// The server in the app, of `profile`, stops.
    pub fn left(&self, profile: &str) {
        let state = self.state();
        for e in state.list.iter().filter(|e| e.save.profile == profile) {
            e.tell(Signal::Away);
        }
    }

    /// Tell the pages, and keep it.
    fn changed(&self) {
        let view = {
            let mut state = self.state();
            let kept = Kept {
                at_once: state.at_once,
                saves: state
                    .list
                    .iter()
                    .filter(|e| e.phase != Phase::Done)
                    .map(|e| e.save.clone())
                    .collect(),
            };
            let kept =
                apitorrent_text::storing(|| serde_json::to_vec_pretty(&kept)).expect("serialises");
            // Under the lock, so that an older list never replaces a newer one.
            if let Err(e) = write_atomically(&self.0.file, &kept) {
                tracing::error!(error = %e, "couldn't keep the list of downloads");
            }
            state.view()
        };
        self.tell(view);
    }

    fn tell(&self, view: SavesView) {
        if let Some(links) = self.0.links.get() {
            (links.tell)(view);
        }
    }

    /// Start the next ones, as many as there is room for.
    fn pump(&self) {
        if self.0.links.get().is_none() {
            return;
        }
        let mut started = Vec::new();
        {
            let mut state = self.state();
            let busy = state.list.iter().filter(|e| e.signal.is_some()).count();
            let most = state.at_once.map_or(usize::MAX, |n| n as usize);
            let next = state
                .list
                .iter_mut()
                .filter(|e| e.phase == Phase::Queued && e.signal.is_none());
            for e in next.take(most.saturating_sub(busy)) {
                let (signal, told) = watch::channel(Signal::Go);
                e.signal = Some(signal);
                e.phase = Phase::Saving;
                started.push((e.save.id, e.save.part.clone(), told));
            }
        }
        if started.is_empty() {
            return;
        }
        for (id, part, told) in started {
            tauri::async_runtime::spawn(self.clone().run(id, part, told));
        }
        let view = self.view();
        self.tell(view);
    }

    async fn run(self, id: u32, part: PathBuf, mut told: watch::Receiver<Signal>) {
        let end = self.save(id, &mut told).await;
        let known = {
            let mut state = self.state();
            let entry = state.get(id);
            let known = entry.is_some();
            if let Some(e) = entry {
                e.signal = None;
                e.rate = 0;
                e.problem = None;
                e.phase = match end {
                    End::Saved => Phase::Done,
                    // Whatever else it was told in the same moment.
                    End::Told(_) if e.save.stopped => Phase::Stopped,
                    End::Told(Signal::Away) => Phase::Away,
                    End::Told(_) => Phase::Queued,
                    End::Failed(why) => {
                        tracing::warn!(error = %why.message, "couldn't save a file");
                        e.problem = Some(why.clone());
                        e.save.failed = Some(why);
                        Phase::Failed
                    }
                };
            }
            let done = state.list.iter().filter(|e| e.phase == Phase::Done);
            let mut over = done.count().saturating_sub(KEEP_DONE);
            state.list.retain(|e| {
                let drop = over > 0 && e.phase == Phase::Done;
                over -= usize::from(drop);
                !drop
            });
            known
        };
        if !known {
            remove_part(&part);
        }
        self.changed();
        self.pump();
    }

    /// Save one, however often the connection breaks off.
    async fn save(&self, id: u32, told: &mut watch::Receiver<Signal>) -> End {
        let mut wait = self.0.retry_first;
        loop {
            let before = self.state().get(id).map_or(0, |e| e.done);
            let why = match self.attempt(id, told).await {
                Ok(()) => return End::Saved,
                Err(Trouble::End(end)) => return end,
                Err(Trouble::Again(why)) => why,
            };
            tracing::info!(error = %why.message, "saving a file was interrupted");
            let view = {
                let mut state = self.state();
                if let Some(e) = state.get(id) {
                    if e.done > before {
                        wait = self.0.retry_first;
                    }
                    e.phase = Phase::Retrying;
                    e.problem = Some(why);
                    e.rate = 0;
                }
                state.view()
            };
            self.tell(view);
            match unless_told(told, tokio::time::sleep(wait)).await {
                Ok(()) => wait = (wait * 2).min(RETRY_MOST),
                Err(signal) => return End::Told(signal),
            }
        }
    }

    /// Ask for what is missing of one, and write it.
    async fn attempt(&self, id: u32, told: &mut watch::Receiver<Signal>) -> Result<(), Trouble> {
        let known = self.state().get(id).map(|e| (e.save.clone(), e.done));
        let Some((save, done)) = known else {
            return Err(Trouble::End(End::Told(Signal::Drop)));
        };
        let failed = |e: io::Error| {
            let why = text!("can't write {path}", path = save.to.display(); e);
            Trouble::End(End::Failed(Problem::new(why)))
        };
        let mut out = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&save.part)
            .await
            .map_err(failed)?;
        let there = out.metadata().await.map_err(failed)?.len();
        let from = save.tag.as_ref().map_or(0, |_| done.min(there));
        if save.tag.is_none() || save.total != Some(from) {
            out.set_len(from).await.map_err(failed)?;
            out.seek(io::SeekFrom::Start(from)).await.map_err(failed)?;
            let result = self.fetch(&save, from, &mut out, told).await;
            // What came is kept, however it ended.
            if out.flush().await.is_ok()
                && let Ok(at) = out.stream_position().await
                && out.sync_data().await.is_ok()
            {
                self.is_safe(id, at);
            }
            result?;
        }
        out.sync_all().await.map_err(failed)?;
        drop(out.into_std().await);
        // The dialog has asked about replacing a file that was there.
        tokio::fs::rename(&save.part, &save.to)
            .await
            .map_err(failed)?;
        crate::saving::mark(&save.to);
        Ok(())
    }

    /// Write what comes of `save` from byte `from` on to `out`, until it is whole.
    async fn fetch(
        &self,
        save: &Save,
        from: u64,
        out: &mut tokio::fs::File,
        told: &mut watch::Receiver<Signal>,
    ) -> Result<(), Trouble> {
        let failed = |e: io::Error| {
            let why = text!("can't write {path}", path = save.to.display(); e);
            Trouble::End(End::Failed(Problem::new(why)))
        };
        let again = |why: Text| Trouble::Again(Problem::new(why));
        let stopped = |signal| Trouble::End(End::Told(signal));

        let links = self.0.links.get().expect("set before any starts");
        let ask = (links.ask)(Ask {
            profile: save.profile.clone(),
            path: save.path.clone(),
            range: (from > 0).then(|| format!("bytes={from}-")),
            tag: save.tag.clone().filter(|_| from > 0),
        });
        let answer = unless_told(told, tokio::time::timeout(ANSWER_WITHIN, ask)).await;
        let mut answer = match answer.map_err(stopped)? {
            Ok(Ok(answer)) => answer,
            Ok(Err(NoAnswer::Away)) => return Err(stopped(Signal::Away)),
            Ok(Err(NoAnswer::Removed)) => {
                let why = text!("the connection it came from was removed from the app");
                return Err(Trouble::End(End::Failed(Problem::new(why))));
            }
            Ok(Err(NoAnswer::Failed(why))) => return Err(again(why)),
            Err(_) => return Err(again(text!("the server didn't answer"))),
        };

        let mut at = from;
        let total = match answer.status() {
            200 => {
                // All of it: it can't go on, or isn't the same any more.
                if from > 0 {
                    at = 0;
                    out.set_len(0).await.map_err(failed)?;
                    out.seek(io::SeekFrom::Start(0)).await.map_err(failed)?;
                }
                answer.header("content-length").and_then(|n| n.parse().ok())
            }
            206 if from > 0 => {
                let range = answer.header("content-range").unwrap_or_default();
                if !range.starts_with(&format!("bytes {from}-")) {
                    self.forget(save.id);
                    return Err(again(text!(
                        "the server sent another part than it was asked for"
                    )));
                }
                range.rsplit_once('/').and_then(|(_, n)| n.parse().ok())
            }
            416 => {
                self.forget(save.id);
                return Err(again(text!(
                    "the file on the server is shorter than it was"
                )));
            }
            status => {
                let why = unless_told(told, refusal(answer)).await.map_err(stopped)?;
                let why = why.map_err(again)?.into();
                // A server that starts, is busy, or is behind a proxy that can't reach it.
                return Err(if matches!(status, 408 | 425 | 429 | 500..) {
                    Trouble::Again(why)
                } else {
                    Trouble::End(End::Failed(why))
                });
            }
        };
        let resumes = answer.status() == 206 || answer.header("accept-ranges") == Some("bytes");
        // A weak tag, `W/"…"`, doesn't vouch for every byte.
        let tag = answer.header("etag").filter(|t| t.starts_with('"'));
        let tag = tag.filter(|_| resumes).map(str::to_owned);
        self.begins(save.id, at, total, tag);

        let mut synced = Instant::now();
        loop {
            let next = tokio::time::timeout(SILENCE, answer.chunk());
            let chunk = match unless_told(told, next).await.map_err(stopped)? {
                Ok(Ok(Some(chunk))) => chunk,
                Ok(Ok(None)) => break,
                Ok(Err(why)) => return Err(again(why)),
                Err(_) => return Err(again(text!("the server stopped answering"))),
            };
            // Never cut short: what is in the file is always the start of it.
            out.write_all(&chunk).await.map_err(failed)?;
            at += chunk.len() as u64;
            self.is_at(save.id, at);
            if synced.elapsed() >= SYNC_EVERY {
                out.flush().await.map_err(failed)?;
                out.sync_data().await.map_err(failed)?;
                self.is_safe(save.id, at);
                self.changed();
                synced = Instant::now();
            }
        }
        out.flush().await.map_err(failed)?;
        match total {
            Some(total) if at < total => {
                Err(again(text!("the connection to the server broke off")))
            }
            Some(total) if at > total => {
                self.forget(save.id);
                Err(again(text!("the server sent more than the file holds")))
            }
            _ => Ok(()),
        }
    }

    /// The server sends it, from byte `at` on.
    fn begins(&self, id: u32, at: u64, total: Option<u64>, tag: Option<String>) {
        if let Some(e) = self.state().get(id) {
            e.phase = Phase::Saving;
            e.problem = None;
            e.done = at;
            e.rate = 0;
            e.mark = (Instant::now(), at);
            e.save.safe = e.save.safe.min(at);
            e.save.total = total;
            e.save.tag = tag;
        }
        self.changed();
    }

    /// Start over with it next time.
    fn forget(&self, id: u32) {
        if let Some(e) = self.state().get(id) {
            e.save.tag = None;
            e.save.total = None;
        }
    }

    fn is_at(&self, id: u32, at: u64) {
        let view = {
            let mut state = self.state();
            let Some(e) = state.get(id) else { return };
            e.done = at;
            let (since, before) = e.mark;
            let secs = since.elapsed().as_secs_f64();
            if secs >= 1.0 {
                let now = per_second(at.saturating_sub(before), secs);
                e.rate = if e.rate == 0 {
                    now
                } else {
                    (e.rate * 2 + now) / 3
                };
                e.mark = (Instant::now(), at);
            }
            let due = state.told.is_none_or(|t| t.elapsed() >= TELL_EVERY);
            due.then(|| state.view())
        };
        if let Some(view) = view {
            self.tell(view);
        }
    }

    fn is_safe(&self, id: u32, at: u64) {
        if let Some(e) = self.state().get(id) {
            e.done = at;
            e.save.safe = at;
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
fn per_second(bytes: u64, secs: f64) -> u64 {
    (bytes as f64 / secs) as u64
}

/// What `work` gives, unless the save is told something first.
async fn unless_told<T>(
    told: &mut watch::Receiver<Signal>,
    work: impl Future<Output = T>,
) -> Result<T, Signal> {
    let signal = async {
        let told = told.wait_for(|s| *s != Signal::Go).await;
        told.map_or(Signal::Drop, |s| *s)
    };
    tokio::select! {
        biased;
        s = signal => Err(s),
        r = work => Ok(r),
    }
}

fn read_kept(file: &Path) -> Option<Kept> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::error!(error = %e, "couldn't read the list of downloads");
            return None;
        }
    };
    serde_json::from_slice(&bytes)
        .inspect_err(|e| {
            tracing::error!(error = %e, "the list of downloads is damaged; it is kept aside");
            let _ = std::fs::rename(file, file.with_extension("damaged.json"));
        })
        .ok()
}

/// An empty file beside `to`, for what comes of it until it is whole.
fn new_part(to: &Path) -> io::Result<PathBuf> {
    let folder = to.parent().ok_or(io::ErrorKind::NotFound)?;
    let mut part = tempfile::Builder::new();
    part.prefix(".apitorrent-").suffix(".part");
    // As any new file, not only for its owner as `tempfile` would have it.
    #[cfg(unix)]
    part.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let (_, path) = part.tempfile_in(folder)?.keep().map_err(|e| e.error)?;
    Ok(path)
}

fn remove_part(part: &Path) {
    if let Err(e) = std::fs::remove_file(part)
        && e.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(error = %e, path = %part.display(), "couldn't remove an unfinished file");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::VecDeque;

    const FILE: &str = "/api/v1/torrents/0a9f/files/0/content";

    fn whole(chunks: &[&'static [u8]], total: &str) -> Answer {
        Answer::of(200, chunks)
            .with_header("content-length", total)
            .with_header("accept-ranges", "bytes")
            .with_header("etag", "\"a\"")
    }

    fn rest(chunk: &'static [u8], range: &str) -> Answer {
        Answer::of(206, &[chunk])
            .with_header("content-range", range)
            .with_header("etag", "\"a\"")
    }

    type Asks = Arc<Mutex<Vec<Ask>>>;

    /// A server that gives these answers in turn, and then none.
    fn answers(all: Vec<Result<Answer, NoAnswer>>) -> (Links, Asks) {
        let all = Arc::new(Mutex::new(VecDeque::from(all)));
        let asks = Asks::default();
        let heard = Arc::clone(&asks);
        let links = Links {
            ask: Box::new(move |ask| {
                heard.lock().unwrap().push(ask);
                let next = all.lock().unwrap().pop_front();
                Box::pin(async move {
                    match next {
                        Some(answer) => answer,
                        None => std::future::pending().await,
                    }
                })
            }),
            tell: Box::new(|_| ()),
        };
        (links, asks)
    }

    fn saves(dir: &Path) -> Saves {
        Saves::with_retry(dir.join("saves.json"), Duration::from_millis(1))
    }

    fn add(saves: &Saves, id: u32, to: PathBuf) {
        assert!(saves.is_new(id));
        let from = ("home".to_owned(), FILE.to_owned());
        saves.add(id, from, format!("file {id}"), to).unwrap();
    }

    fn states(saves: &Saves) -> Vec<(u32, Phase)> {
        let view = saves.view();
        view.saves.iter().map(|s| (s.id, s.state)).collect()
    }

    async fn until(saves: &Saves, expected: &[(u32, Phase)]) {
        for _ in 0..500 {
            if states(saves) == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(states(saves), expected);
    }

    fn parts(dir: &Path) -> usize {
        let names = std::fs::read_dir(dir).unwrap();
        names
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".part")
            })
            .count()
    }

    fn ranges(asks: &Asks) -> Vec<(Option<String>, Option<String>)> {
        let asks = asks.lock().unwrap();
        asks.iter()
            .map(|a| (a.range.clone(), a.tag.clone()))
            .collect()
    }

    fn some(range: &str) -> (Option<String>, Option<String>) {
        (Some(range.to_owned()), Some("\"a\"".to_owned()))
    }

    #[tokio::test]
    async fn one_goes_on_where_it_broke_off() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.bin");
        std::fs::write(&to, "old").unwrap();
        let (links, asks) = answers(vec![
            Ok(whole(&[b"abc"], "8")),
            Err(NoAnswer::Failed(Text::raw("no route"))),
            Ok(Answer::of(502, &[b"bad gateway"])),
            Ok(rest(b"de", "bytes 3-7/8")),
            Ok(rest(b"fgh", "bytes 5-7/8")),
        ]);
        let saves = saves(dir.path());
        saves.start(links);
        add(&saves, 1, to.clone());
        until(&saves, &[(1, Phase::Done)]).await;
        assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
        assert_eq!(parts(dir.path()), 0);
        let three = || some("bytes=3-");
        assert_eq!(
            ranges(&asks),
            [(None, None), three(), three(), three(), some("bytes=5-")]
        );
    }

    #[tokio::test]
    async fn one_that_changed_starts_over() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.zip");
        let (links, _) = answers(vec![Ok(whole(&[b"abcdef"], "8")), Ok(whole(&[b"xy"], "2"))]);
        let saves = saves(dir.path());
        saves.start(links);
        add(&saves, 1, to.clone());
        until(&saves, &[(1, Phase::Done)]).await;
        assert_eq!(std::fs::read(&to).unwrap(), b"xy");
    }

    #[tokio::test]
    async fn what_has_no_tag_is_never_put_together() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.zip");
        let old =
            |chunk: &'static [u8]| Answer::of(200, &[chunk]).with_header("content-length", "4");
        let (links, asks) = answers(vec![Ok(old(b"ab")), Ok(old(b"wxyz"))]);
        let saves = saves(dir.path());
        saves.start(links);
        add(&saves, 1, to.clone());
        until(&saves, &[(1, Phase::Done)]).await;
        assert_eq!(std::fs::read(&to).unwrap(), b"wxyz");
        assert_eq!(ranges(&asks), [(None, None), (None, None)]);
    }

    #[tokio::test]
    async fn they_keep_their_order_and_wait_their_turn() {
        use Phase::{Queued, Saving};
        let dir = tempfile::tempdir().unwrap();
        let (links, _) = answers(Vec::new());
        let saves = saves(dir.path());
        saves.set_at_once(Some(1));
        saves.start(links);
        for id in [7, 3, 5] {
            add(&saves, id, dir.path().join(id.to_string()));
        }
        assert!(!saves.is_new(3), "sent twice");
        let again = ("home".to_owned(), FILE.to_owned());
        assert!(
            saves
                .add(9, again, "3".to_owned(), dir.path().join("3"))
                .is_err()
        );
        until(&saves, &[(7, Saving), (3, Queued), (5, Queued)]).await;
        saves.set_at_once(None);
        until(&saves, &[(7, Saving), (3, Saving), (5, Saving)]).await;
        saves.set_at_once(Some(2));
        until(&saves, &[(7, Saving), (3, Saving), (5, Queued)]).await;
        saves.remove(7);
        until(&saves, &[(3, Saving), (5, Saving)]).await;
        saves.remove(3);
        saves.remove(5);
        for _ in 0..500 {
            if parts(dir.path()) == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("something is left behind");
    }

    #[tokio::test]
    async fn they_go_on_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.bin");
        let first = saves(dir.path());
        let (links, asks) = answers(vec![Ok(whole(&[b"abc"], "8"))]);
        first.start(links);
        add(&first, 1, to.clone());
        for _ in 0..500 {
            if asks.lock().unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        first.set_at_once(Some(5));

        // Its server isn't there at first.
        let second = saves(dir.path());
        assert_eq!(states(&second), [(1, Phase::Queued)]);
        assert_eq!(second.view().at_once, Some(5));
        let (links, asks) = answers(vec![Err(NoAnswer::Away), Ok(rest(b"defgh", "bytes 3-7/8"))]);
        second.start(links);
        until(&second, &[(1, Phase::Away)]).await;
        second.connected();
        until(&second, &[(1, Phase::Done)]).await;
        assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
        assert_eq!(ranges(&asks), [some("bytes=3-"), some("bytes=3-")]);
        assert!(saves(dir.path()).view().saves.is_empty());
    }

    #[tokio::test]
    async fn a_stopped_one_keeps_what_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.bin");
        let first = saves(dir.path());
        // It breaks off after three bytes, and then the server is silent.
        let (links, asks) = answers(vec![Ok(whole(&[b"abc"], "8"))]);
        first.start(links);
        add(&first, 1, to.clone());
        for _ in 0..500 {
            if asks.lock().unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        first.stop(1);
        until(&first, &[(1, Phase::Stopped)]).await;
        let part = first.state().list[0].save.part.clone();
        assert_eq!(std::fs::read(&part).unwrap(), b"abc");
        // None of these is the user going on with it, or giving it up.
        first.clear();
        first.connected();
        first.set_at_once(None);
        assert_eq!(states(&first), [(1, Phase::Stopped)]);

        // Nor is a restart.
        let second = saves(dir.path());
        let (links, asks) = answers(vec![Ok(rest(b"defgh", "bytes 3-7/8"))]);
        second.start(links);
        assert_eq!(states(&second), [(1, Phase::Stopped)]);
        assert_eq!(second.view().saves[0].done, 3);
        assert!(asks.lock().unwrap().is_empty());

        // Another file can't go there, and asking for the same one again goes on with it.
        let other = ("home".to_owned(), FILE.replace("/0/", "/1/"));
        assert!(second.add(2, other, "b".to_owned(), to.clone()).is_err());
        add(&second, 3, to.clone());
        until(&second, &[(1, Phase::Done)]).await;
        assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
        assert_eq!(ranges(&asks), [some("bytes=3-")]);
        assert_eq!(parts(dir.path()), 0);
    }

    #[tokio::test]
    async fn a_stopped_one_leaves_its_turn_to_the_next() {
        use Phase::{Queued, Saving, Stopped};
        let dir = tempfile::tempdir().unwrap();
        let (links, _) = answers(Vec::new());
        let saves = saves(dir.path());
        saves.set_at_once(Some(1));
        saves.start(links);
        for id in [1, 2, 3] {
            add(&saves, id, dir.path().join(id.to_string()));
        }
        saves.stop(3);
        until(&saves, &[(1, Saving), (2, Queued), (3, Stopped)]).await;
        saves.stop(1);
        // The server in the app stopping in the same moment doesn't undo it.
        saves.left("home");
        until(&saves, &[(1, Stopped), (2, Saving), (3, Stopped)]).await;
        saves.retry(1);
        until(&saves, &[(1, Queued), (2, Saving), (3, Stopped)]).await;
        // Only giving one up removes what there is of it.
        assert_eq!(parts(dir.path()), 3);
        saves.remove(3);
        assert_eq!(parts(dir.path()), 2);
    }

    #[tokio::test]
    async fn a_refusal_ends_it_until_the_user_tries_again() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.bin");
        let gone = br#"{"code":"not_found","message":"no such torrent"}"#;
        let (links, asks) = answers(vec![
            Ok(whole(&[b"abc"], "8")),
            Ok(Answer::of(404, &[gone])),
            Ok(rest(b"defgh", "bytes 3-7/8")),
        ]);
        let saves = saves(dir.path());
        saves.start(links);
        add(&saves, 1, to.clone());
        until(&saves, &[(1, Phase::Failed)]).await;
        let why = saves.view().saves[0].problem.clone().unwrap();
        assert_eq!((why.status, why.code.as_str()), (404, "not_found"));
        saves.retry(1);
        until(&saves, &[(1, Phase::Done)]).await;
        assert_eq!(std::fs::read(&to).unwrap(), b"abcdefgh");
        assert_eq!(asks.lock().unwrap().len(), 3);
        saves.clear();
        assert!(states(&saves).is_empty());
    }
}
