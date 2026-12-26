//! The files being saved from the server to this computer, in the order they were asked for.
//!
//! The app owns them, not a page: a page is loaded anew for every space, and what one waits for
//! is lost then. They wait their turn, go on where they were when the connection comes back, and
//! are kept in a file, so that they also go on after the app was restarted.
//!
//! A file comes over as many connections as make it faster ([`parts`]), and is written where it
//! belongs from the start, so that it can be opened while it comes. A zip, which the server
//! makes on the way, comes over one.

mod parts;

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

use apitorrent_transfer::{Lanes, Ranges, Stopped};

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
    /// Where it is until it is whole: at `to`, or beside it under another name.
    pub part: PathBuf,
    #[serde(default)]
    total: Option<u64>,
    /// The server's tag for it, once it is known that a part of it can be asked for.
    #[serde(default)]
    tag: Option<String>,
    /// What of it is safely on the disk.
    #[serde(default, deserialize_with = "read_safe")]
    safe: Ranges,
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
    /// New ones have another name until they are whole.
    temporary_names: bool,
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
            done: save.safe.total(),
            problem: save.failed.clone(),
            rate: 0,
            mark: (Instant::now(), save.safe.total()),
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
    temporary_names: bool,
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
            temporary_names: self.temporary_names,
            saves: self.list.iter().map(Entry::view).collect(),
        }
    }
}

/// `saves.json`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    at_once: Option<u32>,
    #[serde(default)]
    temporary_names: bool,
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
            temporary_names: false,
            saves: Vec::new(),
        });
        let state = State {
            at_once: kept.at_once,
            temporary_names: kept.temporary_names,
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
        let temporary = self.state().temporary_names;
        let part = begin(&to, temporary)
            .map_err(|e| text!("can't write {path}", path = to.display(); e))?;
        self.state().list.push(Entry::new(Save {
            id,
            profile,
            path,
            name,
            to,
            part,
            total: None,
            tag: None,
            safe: Ranges::default(),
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

    /// Whether new ones have another name until they are whole.
    pub fn set_temporary_names(&self, on: bool) {
        self.state().temporary_names = on;
        self.changed();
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
                temporary_names: state.temporary_names,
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
        let mut lanes = Lanes::default();
        loop {
            let before = self.state().get(id).map_or(0, |e| e.done);
            let why = match self.attempt(id, told, &mut lanes).await {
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
    async fn attempt(
        &self,
        id: u32,
        told: &mut watch::Receiver<Signal>,
        lanes: &mut Lanes,
    ) -> Result<(), Trouble> {
        let known = self.state().get(id).map(|e| e.save.clone());
        let Some(save) = known else {
            return Err(Trouble::End(End::Told(Signal::Drop)));
        };
        let failed = |e: io::Error| cant_write(&save, &e);
        let out = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&save.part)
            .await
            .map_err(failed)?;
        // Before there is anything in it to run.
        crate::saving::mark(&save.part);
        let there = out.metadata().await.map_err(failed)?.len();
        // Someone may have changed it, or put another in its place.
        let have = match &save.tag {
            Some(_) if save.safe.end() <= there => save.safe.clone(),
            _ => Ranges::default(),
        };
        let out = if crate::saving::is_archive(&save.path) {
            self.in_one(&save, &have, out, told).await?
        } else {
            match self.in_parts(&save, have, out, told, lanes).await? {
                parts::Asked::Saved(out) => out,
                // It can only send all of it.
                parts::Asked::NoParts(out) => {
                    self.in_one(&save, &Ranges::default(), out, told).await?
                }
            }
        };
        out.sync_all().await.map_err(failed)?;
        drop(out.into_std().await);
        if save.part != save.to {
            // The dialog has asked about replacing a file that was there.
            tokio::fs::rename(&save.part, &save.to)
                .await
                .map_err(failed)?;
        }
        Ok(())
    }

    /// Save it from where its start ends, over one connection.
    async fn in_one(
        &self,
        save: &Save,
        have: &Ranges,
        mut out: tokio::fs::File,
        told: &mut watch::Receiver<Signal>,
    ) -> Result<tokio::fs::File, Trouble> {
        let failed = |e: io::Error| cant_write(save, &e);
        let from = have.len_from(0);
        if save.tag.is_none() || save.total != Some(from) {
            out.set_len(from).await.map_err(failed)?;
            out.seek(io::SeekFrom::Start(from)).await.map_err(failed)?;
            let result = self.fetch(save, from, &mut out, told).await;
            // What came is kept, however it ended.
            if out.flush().await.is_ok()
                && let Ok(at) = out.stream_position().await
                && out.sync_data().await.is_ok()
            {
                self.is_safe(save.id, Ranges::from(0..at));
            }
            result?;
        }
        Ok(out)
    }

    /// Write what comes of `save` from byte `from` on to `out`, until it is whole.
    async fn fetch(
        &self,
        save: &Save,
        from: u64,
        out: &mut tokio::fs::File,
        told: &mut watch::Receiver<Signal>,
    ) -> Result<(), Trouble> {
        let failed = |e: io::Error| cant_write(save, &e);
        let again = |why: Text| Trouble::Again(Problem::new(why));
        let stopped = |signal| Trouble::End(End::Told(signal));

        let mut answer = self
            .ask(
                save,
                (from > 0).then(|| format!("bytes={from}-")),
                save.tag.clone().filter(|_| from > 0),
                told,
            )
            .await?;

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
            _ => return Err(refused(answer, told).await),
        };
        let resumes = answer.status() == 206 || answer.header("accept-ranges") == Some("bytes");
        let tag = strong_tag(&answer).filter(|_| resumes);
        self.begins(save.id, &Ranges::from(0..at), total, tag);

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
                self.is_safe(save.id, Ranges::from(0..at));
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

    /// Ask a save's server for it, or a part of it.
    async fn ask(
        &self,
        save: &Save,
        range: Option<String>,
        tag: Option<String>,
        told: &mut watch::Receiver<Signal>,
    ) -> Result<Answer, Trouble> {
        let links = self.0.links.get().expect("set before any starts");
        let ask = (links.ask)(Ask {
            profile: save.profile.clone(),
            path: save.path.clone(),
            range,
            tag,
        });
        let answer = unless_told(told, tokio::time::timeout(ANSWER_WITHIN, ask)).await;
        let answer = answer.map_err(|signal| Trouble::End(End::Told(signal)))?;
        match answer {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(NoAnswer::Away)) => Err(Trouble::End(End::Told(Signal::Away))),
            Ok(Err(NoAnswer::Removed)) => {
                let why = text!("the connection it came from was removed from the app");
                Err(Trouble::End(End::Failed(Problem::new(why))))
            }
            Ok(Err(NoAnswer::Failed(why))) => Err(Trouble::Again(Problem::new(why))),
            Err(_) => Err(Trouble::Again(Problem::new(text!(
                "the server didn't answer"
            )))),
        }
    }

    /// The server sends it, and `have` is here.
    fn begins(&self, id: u32, have: &Ranges, total: Option<u64>, tag: Option<String>) {
        if let Some(e) = self.state().get(id) {
            e.phase = Phase::Saving;
            e.problem = None;
            e.done = have.total();
            e.rate = 0;
            e.mark = (Instant::now(), e.done);
            e.save.safe = have.clone();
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

    fn is_safe(&self, id: u32, have: Ranges) {
        if let Some(e) = self.state().get(id) {
            e.done = e.done.max(have.total());
            e.save.safe = have;
        }
    }
}

fn cant_write(save: &Save, why: &io::Error) -> Trouble {
    let why = text!("can't write {path}", path = save.to.display(); why);
    Trouble::End(End::Failed(Problem::new(why)))
}

/// Whether to ask again after this answer: from a server that starts, is busy, or is behind a
/// proxy that can't reach it.
fn may_pass(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500..)
}

/// Why the server doesn't send it.
async fn refused(answer: Answer, told: &mut watch::Receiver<Signal>) -> Trouble {
    let again = may_pass(answer.status());
    match unless_told(told, refusal(answer)).await {
        Err(signal) => Trouble::End(End::Told(signal)),
        Ok(Err(why)) => Trouble::Again(Problem::new(why)),
        Ok(Ok(why)) if again => Trouble::Again(why.into()),
        Ok(Ok(why)) => Trouble::End(End::Failed(why.into())),
    }
}

/// The tag of an answer. A weak one, `W/"…"`, doesn't vouch for every byte.
fn strong_tag(answer: &Answer) -> Option<String> {
    let tag = answer.header("etag").filter(|t| t.starts_with('"'));
    tag.map(str::to_owned)
}

/// What is on the disk. Lists from before files came in parts have how much from the start.
fn read_safe<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Ranges, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Safe {
        Start(u64),
        Parts(Ranges),
    }
    Ok(match Safe::deserialize(from)? {
        Safe::Start(n) => Ranges::from(0..n),
        Safe::Parts(r) if r.sound() => r,
        Safe::Parts(_) => Ranges::default(),
    })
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

/// An empty file for what comes of `to`: there, unless that is to be `temporary`, or a file
/// is there that this one replaces. That one stays until the new one is whole.
fn begin(to: &Path, temporary: bool) -> io::Result<PathBuf> {
    if temporary {
        return new_part(to);
    }
    match std::fs::File::create_new(to) {
        Ok(_) => Ok(to.to_owned()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => new_part(to),
        Err(e) => Err(e),
    }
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
mod tests;
