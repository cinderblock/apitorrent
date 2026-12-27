//! Copies of what TVs play from other servers, so that a film goes on when the connection
//! doesn't.
//!
//! A TV plays from the copy from the start, while it is made ([`Cached`]). As soon as it is
//! clear that someone really plays the film, and doesn't only look at it, all of it is fetched
//! ([`fetch`]), with its subtitles and its cover. While its server can't be reached, its folders
//! show what is here ([`listing`]).
//!
//! **Nothing here is needed to play.** A film that there is no room for, or whose copy is
//! deleted while it plays, is passed on from its server as if there were no copies.
//!
//! The copies are in a folder of their own, named after this server, and nothing but files with
//! this module's names is ever deleted there.

mod fetch;
mod film;
mod listing;

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_transfer::Ranges;
use apitorrent_types::media::{
    MediaCacheSettings, MediaCacheStatus, MediaEntry, MediaKind, MediaSettings,
};
use bytes::Bytes;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::servers::{Server, elsewhere};
use super::{MOST_ENTRIES, MediaError};
use crate::content::{CantRead, ContentError};
use crate::{Core, CoreError, now_ms};
use fetch::Direct;
use film::Film;
use listing::Kept;

const GIB: u64 = 1 << 30;
/// A film of an hour takes about this much.
const LEAST: u64 = GIB;
const MOST: u64 = 1 << 50;
/// What stays free on the disk at least when the copies have no limit.
const LEFT_FREE: u64 = 5 * GIB;
/// What stays free on the disk besides, when a film is begun.
const MARGIN: u64 = GIB / 2;
/// How often the copies are looked after.
const EVERY: Duration = Duration::from_mins(1);
/// Something that was only looked at is deleted after this long.
const LOOKED_AT_FOR: Duration = Duration::from_mins(10);
/// What there was no room for isn't tried again for this long.
const SKIP: Duration = Duration::from_mins(10);
/// How often a server is asked whether it still shares a film.
const CHECK_EVERY: Duration = Duration::from_hours(6);
/// A film is deleted when its server hasn't had it for this long. One that just started may not
/// know all of its films yet.
const MISSING_FOR: Duration = Duration::from_mins(10);
/// How long a player waits for a part: as long as when it is passed on.
const PLAYER_WAITS: Duration = Duration::from_secs(50);
/// Pictures in a film's folder that come with it: the smallest covers of these sizes.
const PICTURES: usize = 3;
const MAX_PICTURE: u64 = 10 << 20;
const MAX_SUBTITLES: u64 = 64 << 20;
/// How long tasks get to end.
const GRACE: Duration = Duration::from_secs(5);

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("work on a kept film panicked")
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether these settings can be used.
pub(super) fn validate(s: &MediaCacheSettings) -> Result<(), Text> {
    if s.enabled && s.max_size != 0 && !(LEAST..=MOST).contains(&s.max_size) {
        return Err(text!(
            "the size limit for copies from other servers must be at least 1 GiB, or 0 for no limit"
        ));
    }
    let folder = s.folder.trim();
    let path = Path::new(folder);
    let usable = path.is_absolute() && crate::spaces::plain(path) && !crate::trash::inside(path);
    if !folder.is_empty() && !usable {
        return Err(text!(
            "the folder for copies of films must be a full path without `..`, and not in the trash: \"{folder}\"",
            folder
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Limits {
    /// The most bytes all copies take.
    most: u64,
    /// What has to stay free on the disk.
    floor: u64,
}

impl Limits {
    /// `floor` is what the server keeps free on every disk.
    fn of(s: &MediaCacheSettings, floor: u64) -> Self {
        match s.max_size {
            0 => Self {
                most: u64::MAX,
                floor: floor.max(LEFT_FREE),
            },
            most => Self { most, floor },
        }
    }
}

pub(crate) struct Cache {
    root: PathBuf,
    limits: Mutex<Limits>,
    /// By the id TVs know them by. Whoever needs a film's state too locks this first.
    films: Mutex<HashMap<String, Arc<Film>>>,
    problem: Mutex<Option<Text>>,
    /// What there was no room for, and when.
    skipped: Mutex<HashMap<String, Instant>>,
    /// Held while a film is fetched that nobody plays.
    background: tokio::sync::Mutex<()>,
    /// Held while a film is added.
    adding: tokio::sync::Mutex<()>,
    /// Held while there is room made.
    making_room: tokio::sync::Mutex<()>,
    /// Held while servers are asked about the films.
    asking: tokio::sync::Mutex<()>,
    end: CancellationToken,
    tasks: TaskTracker,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// A copy, open for a player.
pub struct Cached {
    cache: Arc<Cache>,
    film: Arc<Film>,
    file: Arc<File>,
    reader: u64,
    /// The film as its server sends it, once there is no copy any more.
    direct: Option<Direct>,
}

impl std::fmt::Debug for Cached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cached")
            .field("film", &self.film.id)
            .finish_non_exhaustive()
    }
}

impl Drop for Cached {
    fn drop(&mut self) {
        self.film.remove_reader(self.reader);
    }
}

impl Cached {
    pub fn length(&self) -> u64 {
        self.film.size
    }

    /// Its `ETag`, the same as from its server.
    pub fn tag(&self) -> String {
        format!("\"{}\"", self.film.there)
    }

    /// Up to `len` bytes from `from` on, once they are here. It may be fewer, never none.
    pub async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        let mut changed = self.film.changed.subscribe();
        let deadline = tokio::time::Instant::now() + PLAYER_WAITS;
        loop {
            changed.borrow_and_update();
            if self.film.server.refuses() {
                return Err(ContentError::NotFound);
            }
            let here = {
                let mut s = self.film.state();
                (!s.gone).then(|| s.read(self.reader, from, len))
            };
            let Some(here) = here else {
                return self.pass(from, len).await;
            };
            self.cache.look_after(&self.film);
            if here > 0 {
                let file = self.file.clone();
                return blocking(move || {
                    let mut buffer = vec![0; here];
                    apitorrent_engine::storage::read_exact_at(&file, &mut buffer, from)?;
                    Ok::<_, std::io::Error>(buffer.into())
                })
                .await
                .map_err(|e| ContentError::Cant(CantRead::Failed(Text::from(e))));
            }
            self.film.wanted.notify_one();
            if tokio::time::timeout_at(deadline, changed.changed())
                .await
                .is_err()
            {
                return Err(ContentError::Cant(CantRead::Stalled));
            }
        }
    }

    async fn pass(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        match Direct::read(&mut self.direct, &self.film, from, len).await {
            Ok(Some(bytes)) => Ok(bytes),
            Err(MediaError::NotFound | MediaError::BadSearch) => Err(ContentError::NotFound),
            Ok(None) | Err(MediaError::Unreachable(_)) => {
                Err(ContentError::Cant(CantRead::Stalled))
            }
        }
    }
}

impl Cache {
    /// Go on with what is in the folder, and delete what can't be used.
    fn open(root: PathBuf, limits: Limits, servers: &[Arc<Server>]) -> std::io::Result<Arc<Self>> {
        // Only the last folder: when the disk it is to be on isn't there, it mustn't be made
        // on another.
        match std::fs::create_dir(&root) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let end = CancellationToken::new();
        let mut films = HashMap::new();
        for name in ours(&root)? {
            let find = |id: &str| {
                let (server, there) = elsewhere(id)?;
                let server = servers.iter().find(|s| s.id() == server)?;
                Some((server.clone(), there?.to_owned()))
            };
            match Film::load(&root, &name, find, end.child_token()) {
                Ok(Some(film)) => {
                    films.insert(film.id.clone(), Arc::new(film));
                }
                Ok(None) => remove(&root, Some(&name))?,
                // It was only looked at.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => remove(&root, Some(&name))?,
                Err(e) => return Err(e),
            }
        }
        // Subtitles and covers go with the last film they are for.
        let known: Vec<String> = films.keys().cloned().collect();
        films.retain(|_, film| {
            let mut s = film.state();
            let extra = !s.of.is_empty();
            s.of.retain(|id| known.contains(id));
            let lost = extra && s.of.is_empty();
            drop(s);
            if lost {
                film.delete();
            }
            !lost
        });
        Ok(Arc::new(Self {
            root,
            limits: Mutex::new(limits),
            films: Mutex::new(films),
            problem: Mutex::default(),
            skipped: Mutex::default(),
            background: tokio::sync::Mutex::default(),
            adding: tokio::sync::Mutex::default(),
            making_room: tokio::sync::Mutex::default(),
            asking: tokio::sync::Mutex::default(),
            end,
            tasks: TaskTracker::new(),
        }))
    }

    fn find(&self, id: &str) -> Option<Arc<Film>> {
        locked(&self.films).get(id).cloned()
    }

    fn all(&self) -> Vec<Arc<Film>> {
        locked(&self.films).values().cloned().collect()
    }

    /// What is kept of a file, or being fetched.
    pub(super) fn entry(&self, id: &str) -> Option<MediaEntry> {
        self.find(id).map(|f| f.state().entry.clone())
    }

    /// What is here whole of what a server has.
    fn kept(&self, server: &Server) -> Vec<Kept> {
        let of_it = |f: &&Arc<Film>| f.server.id() == server.id() && f.complete();
        let films = self.all();
        let kept = films.iter().filter(of_it).map(|f| {
            let s = f.state();
            Kept {
                entry: s.entry.clone(),
                folders: s.folders.clone(),
            }
        });
        kept.collect()
    }

    /// What is here of a folder on a server.
    pub(super) fn children(&self, server: &Server, folder: &str) -> Vec<MediaEntry> {
        listing::children(&self.kept(server), &server.top(), folder)
    }

    /// A folder on a server that something here is in.
    pub(super) fn folder(&self, server: &Server, id: &str) -> Option<MediaEntry> {
        listing::folder(&self.kept(server), &server.top(), id)
    }

    /// Open a copy for a player, and begin one when it is something to play.
    pub(super) async fn play(
        self: &Arc<Self>,
        entry: &MediaEntry,
        server: &Arc<Server>,
        there: &str,
    ) -> Option<Cached> {
        let playable = matches!(entry.kind, MediaKind::Video | MediaKind::Audio);
        let film = match self.find(&entry.id) {
            // A cover isn't worth waiting for.
            Some(f) => (playable || f.complete()).then_some(f)?,
            None if playable => self.begin(entry, server, there).await?,
            None => return None,
        };
        let opening = film.clone();
        match blocking(move || opening.open()).await {
            Ok(file) => Some(Cached {
                cache: self.clone(),
                reader: film.add_reader(),
                film,
                file,
                direct: None,
            }),
            Err(e) => {
                self.failed(&film, Text::from(e)).await;
                None
            }
        }
    }

    async fn begin(
        self: &Arc<Self>,
        entry: &MediaEntry,
        server: &Arc<Server>,
        there: &str,
    ) -> Option<Arc<Film>> {
        let size = entry.size.filter(|n| *n > 0)?;
        {
            let mut skipped = locked(&self.skipped);
            skipped.retain(|_, at| at.elapsed() < SKIP);
            if skipped.contains_key(&entry.id) {
                return None;
            }
        }
        if size > locked(&self.limits).most {
            self.skip(
                entry,
                &text!("it is larger than all copies may be together"),
            );
            return None;
        }
        let new = (entry.clone(), server.clone(), there.to_owned());
        match self.add(new, None).await {
            Ok(film) => Some(film),
            Err(why) => {
                self.skip(entry, &why);
                None
            }
        }
    }

    /// Add a film, or what comes along with the film `of`.
    async fn add(
        self: &Arc<Self>,
        (entry, server, there): (MediaEntry, Arc<Server>, String),
        of: Option<&str>,
    ) -> Result<Arc<Film>, Text> {
        let _one = self.adding.lock().await;
        if let Some(film) = self.find(&entry.id) {
            if let Some(of) = of {
                let mut s = film.state();
                // What someone plays stays for its own sake.
                if !s.of.is_empty() && s.of.insert(of.to_owned()) {
                    s.unsaved = true;
                }
            }
            return Ok(film);
        }
        let floor = locked(&self.limits).floor;
        let one = self.making_room.lock().await;
        let (cache, end) = (self.clone(), self.end.child_token());
        let film = blocking(move || {
            if crate::storage::available(&cache.root)? < floor.saturating_add(MARGIN) {
                cache.make_room(None, MARGIN)?;
            }
            Film::create(&cache.root, entry, &there, server, end).map_err(Text::from)
        })
        .await?;
        drop(one);
        if let Some(of) = of {
            let mut s = film.state();
            s.of.insert(of.to_owned());
            (s.whole, s.dressed, s.unsaved) = (true, true, true);
        }
        let film = Arc::new(film);
        locked(&self.films).insert(film.id.clone(), film.clone());
        // The folder may have been given up meanwhile.
        if self.end.is_cancelled() {
            film.state().gone = true;
        }
        Ok(film)
    }

    /// Don't keep this film for a while, and say why.
    fn skip(&self, entry: &MediaEntry, why: &Text) {
        locked(&self.skipped).insert(entry.id.clone(), Instant::now());
        self.complain(&entry.title, why);
    }

    fn complain(&self, title: &str, why: &Text) {
        let problem = text!("“{title}”: {why}", title, why);
        let mut now = locked(&self.problem);
        if now.as_ref() != Some(&problem) {
            tracing::warn!(%problem, "a film from another server is only passed on");
            *now = Some(problem);
        }
    }

    /// Do what a film needs: fetch it, or make room for all of it.
    fn look_after(self: &Arc<Self>, film: &Arc<Film>) {
        let (promote, fetch) = {
            let mut s = film.state();
            let promote = !s.promoting && s.played(film.size);
            s.promoting |= promote;
            let fetch = !s.fetching && s.goal(film.size, &Ranges::default()).is_some();
            s.fetching |= fetch;
            (promote, fetch)
        };
        if promote {
            self.run_for(film, self.clone().want_whole(film.clone()));
        }
        if fetch {
            self.run_for(film, fetch::run(self.clone(), film.clone()));
        }
    }

    /// Run something until the film is given up.
    fn run_for(&self, film: &Film, work: impl Future<Output = ()> + Send + 'static) {
        let end = film.end.clone();
        self.tasks.spawn(async move {
            end.run_until_cancelled(work).await;
        });
    }

    /// Someone plays it: make room for all of it, and fetch what belongs to it.
    async fn want_whole(self: Arc<Self>, film: Arc<Film>) {
        let one = self.making_room.lock().await;
        let (cache, for_it) = (self.clone(), film.clone());
        let made = blocking(move || {
            let made = cache.make_room(Some(&for_it), MARGIN);
            if let Err(why) = &made {
                let entry = for_it.state().entry.clone();
                cache.skip(&entry, why);
                cache.remove(&for_it);
            } else {
                for_it.state().whole = true;
                *locked(&cache.problem) = None;
            }
            made.is_ok()
        })
        .await;
        drop(one);
        if made {
            tracing::info!(film = %film.state().entry.title, size = film.size, "keeping a film while it plays");
            self.look_after(&film);
            self.save(&film).await;
            self.dress(&film).await;
        }
    }

    /// Delete what was played longest ago until all films fit, with all of `film` when one is
    /// given, and `margin` more is free on the disk. When something is to be added and that
    /// can't be, nothing is deleted.
    fn make_room(&self, film: Option<&Arc<Film>>, margin: u64) -> Result<(), Text> {
        let limits = *locked(&self.limits);
        let free = crate::storage::available(&self.root)?;
        // What it takes, and what of that isn't on the disk yet.
        let takes = |f: &Film| {
            let s = f.state();
            let have = s.have.total();
            if s.whole || film.is_some_and(|one| one.id == f.id) {
                (f.size, f.size - have)
            } else {
                (have, 0)
            }
        };
        let all = self.all();
        let (mut size, mut coming) = (0, 0);
        for f in &all {
            let (takes, missing) = takes(f);
            size += takes;
            coming += missing;
        }
        let mut over = size.saturating_sub(limits.most);
        let mut short = (coming + limits.floor + margin).saturating_sub(free);

        let mut idle: Vec<_> = all
            .iter()
            .filter(|f| film.is_none_or(|one| one.id != f.id))
            .filter_map(|f| {
                let s = f.state();
                (s.of.is_empty() && s.readers.is_empty()).then_some(((s.whole, s.used), f))
            })
            .collect();
        idle.sort_unstable_by_key(|(when, _)| *when);
        let mut going = Vec::new();
        for (_, f) in idle {
            if over == 0 && short == 0 {
                break;
            }
            let (takes, _) = takes(f);
            over = over.saturating_sub(takes);
            short = short.saturating_sub(takes);
            going.push(f);
        }
        if margin > 0 {
            if over > 0 {
                return Err(text!(
                    "the films being played take all of the space for copies"
                ));
            }
            if short > 0 {
                return Err(text!("the disk doesn't have enough free space"));
            }
        }
        for f in going {
            tracing::info!(film = %f.state().entry.title, "a kept film makes room");
            self.remove(f);
        }
        Ok(())
    }

    /// Give a film up, with what came along with it.
    fn remove(&self, film: &Film) {
        let mut going = Vec::new();
        {
            let mut films = locked(&self.films);
            going.extend(films.remove(&film.id));
            films.retain(|_, f| {
                let mut s = f.state();
                let last = s.of.remove(&film.id) && s.of.is_empty();
                if last {
                    going.push(f.clone());
                }
                !last
            });
        }
        film.delete();
        for f in going {
            f.delete();
        }
    }

    /// Its server has it no longer, or something else under its id.
    async fn forget(self: &Arc<Self>, film: &Arc<Film>) {
        tracing::info!(film = %film.state().entry.title, "its server doesn't share a kept film any more");
        let (cache, film) = (self.clone(), film.clone());
        blocking(move || cache.remove(&film)).await;
    }

    /// It can't be written.
    async fn failed(self: &Arc<Self>, film: &Arc<Film>, why: Text) {
        let (cache, film) = (self.clone(), film.clone());
        blocking(move || {
            let entry = film.state().entry.clone();
            cache.skip(&entry, &why);
            cache.remove(&film);
        })
        .await;
    }

    /// Its server was removed.
    pub(super) async fn forget_server(self: &Arc<Self>, server: &str) {
        let mut going = self.all();
        going.retain(|f| f.server.id() == server);
        let cache = self.clone();
        blocking(move || going.iter().for_each(|f| cache.remove(f))).await;
    }

    async fn save(&self, film: &Arc<Film>) {
        let film = film.clone();
        blocking(move || {
            if let Err(e) = film.save() {
                tracing::warn!(film = %film.id, error = %e, "couldn't write down what is kept of a film");
            }
        })
        .await;
    }

    /// All of it is here.
    async fn finished(self: &Arc<Self>, film: &Arc<Film>) {
        film.state().whole = true;
        self.save(film).await;
        tracing::info!(film = %film.state().entry.title, "all of a film is kept");
    }

    /// Whether someone waits for another film than this one.
    fn others_matter(&self, film: &Film) -> bool {
        let films = locked(&self.films);
        films.values().any(|f| f.id != film.id && f.matters())
    }

    /// Learn which folders a film is in, and fetch its subtitles and its cover.
    async fn dress(self: &Arc<Self>, film: &Arc<Film>) {
        let entry = film.state().entry.clone();
        let server = &film.server;
        let along = async {
            let folders = server.folders_above(&entry).await?;
            let mut along = Vec::new();
            for s in &entry.subtitles {
                let Some((_, Some(id))) = elsewhere(&s.id) else {
                    continue;
                };
                match server.entry(id).await {
                    Ok(e) if e.size.is_some_and(|n| n <= MAX_SUBTITLES) => along.push(e),
                    Ok(_) | Err(MediaError::NotFound) => {}
                    Err(e) => return Err(e),
                }
            }
            // The top folder has what isn't part of anything.
            if let Some(folder) = folders.first()
                && let Some((_, Some(id))) = elsewhere(&folder.id)
            {
                let page = server.page(Some(id), None, 0, MOST_ENTRIES).await?;
                along.extend(pictures(page.entries));
            }
            Ok::<_, MediaError>((folders, along))
        };
        let (folders, along) = match along.await {
            Ok(found) => found,
            Err(e) => {
                tracing::debug!(film = %film.id, error = %e, "what belongs to a film has to wait");
                return;
            }
        };
        for e in along {
            let Some((_, Some(there))) = elsewhere(&e.id) else {
                continue;
            };
            let new = (e.clone(), server.clone(), there.to_owned());
            match self.add(new, Some(&film.id)).await {
                Ok(f) => {
                    {
                        let mut s = f.state();
                        if s.folders.is_empty() {
                            s.folders.clone_from(&folders);
                        }
                    }
                    self.save(&f).await;
                    self.look_after(&f);
                }
                Err(why) => return self.complain(&e.title, &why),
            }
        }
        {
            let mut s = film.state();
            (s.folders, s.dressed) = (folders, true);
        }
        self.save(film).await;
    }

    fn limit(&self, limits: Limits) {
        *locked(&self.limits) = limits;
    }

    /// What has to be done now and then.
    async fn sweep(self: &Arc<Self>) {
        let one = self.making_room.lock().await;
        let cache = self.clone();
        blocking(move || {
            let long_ago = now_ms() - i64::try_from(LOOKED_AT_FOR.as_millis()).expect("minutes");
            for f in cache.all() {
                let (idle, unsaved) = {
                    let s = f.state();
                    let idle = !s.whole && s.readers.is_empty() && s.used < long_ago;
                    (idle, s.unsaved)
                };
                if idle {
                    cache.remove(&f);
                } else if unsaved && let Err(e) = f.save() {
                    cache.complain(&f.state().entry.title, &Text::from(e));
                }
            }
            if let Err(e) = cache.make_room(None, 0) {
                tracing::warn!(error = %e, "couldn't tell how much room there is for films");
            }
        })
        .await;
        drop(one);
        for f in self.all() {
            self.look_after(&f);
        }
        let (cache, end) = (self.clone(), self.end.clone());
        self.tasks.spawn(async move {
            end.run_until_cancelled(cache.ask()).await;
        });
    }

    /// Ask for what belongs to a film and wasn't there before, and whether the film that was
    /// asked about longest ago is still shared.
    async fn ask(self: Arc<Self>) {
        let Ok(_one) = self.asking.try_lock() else {
            return;
        };
        let played: Vec<_> = self
            .all()
            .into_iter()
            .filter(|f| f.state().whole && f.state().of.is_empty())
            .collect();
        for f in &played {
            if !f.state().dressed {
                self.dress(f).await;
            }
        }
        let due = |f: &&Arc<Film>| {
            let s = f.state();
            match s.missing {
                Some(since) => since.elapsed() >= MISSING_FOR,
                None => s.checked.is_none_or(|at| at.elapsed() >= CHECK_EVERY),
            }
        };
        let next = played.iter().filter(due).min_by_key(|f| f.state().checked);
        if let Some(film) = next {
            self.check(film).await;
        }
    }

    async fn check(self: &Arc<Self>, film: &Arc<Film>) {
        let gone = match film.server.entry(&film.there).await {
            Ok(e) if e.size == Some(film.size) => {
                let mut s = film.state();
                (s.checked, s.missing) = (Some(Instant::now()), None);
                if s.entry != e {
                    // It has another name, or subtitles it didn't have.
                    (s.entry, s.dressed, s.unsaved) = (e, false, true);
                }
                false
            }
            Ok(_) => true,
            Err(MediaError::NotFound) => film.missing(),
            Err(_) => false,
        };
        if gone {
            self.forget(film).await;
        }
    }

    fn status(&self) -> MediaCacheStatus {
        let mut status = MediaCacheStatus {
            folder: Some(self.root.display().to_string()),
            problem: locked(&self.problem).clone(),
            ..MediaCacheStatus::default()
        };
        for f in self.all() {
            let s = f.state();
            let have = s.have.total();
            status.size += have;
            if s.of.is_empty() && s.whole {
                if have == f.size {
                    status.files += 1;
                } else {
                    status.downloading += 1;
                }
            }
        }
        status
    }

    /// End all work. The copies stay for the next start, or are deleted.
    async fn close(self: Arc<Self>, delete: bool) {
        self.end.cancel();
        self.tasks.close();
        if tokio::time::timeout(GRACE, self.tasks.wait())
            .await
            .is_err()
        {
            tracing::warn!("a film is still being kept; the rest of it comes again next time");
        }
        blocking(move || {
            for f in self.all() {
                if delete {
                    self.remove(&f);
                } else if let Err(e) = f.save() {
                    tracing::warn!(film = %f.id, error = %e, "couldn't write down what is kept of a film");
                }
            }
            if delete {
                clear(&self.root);
            }
        })
        .await;
    }
}

impl Film {
    /// Its server says it has no such file. Whether it has said so for long enough.
    fn missing(&self) -> bool {
        let mut s = self.state();
        let now = Instant::now();
        s.checked = Some(now);
        s.missing.get_or_insert(now).elapsed() >= MISSING_FOR
    }
}

/// The pictures of a folder that a film is likely shown with.
fn pictures(mut all: Vec<MediaEntry>) -> Vec<MediaEntry> {
    const COVERS: [&str; 5] = ["cover", "folder", "poster", "front", "fanart"];
    all.retain(|e| e.kind == MediaKind::Image && e.size.is_some_and(|n| n <= MAX_PICTURE));
    all.sort_by_cached_key(|e| {
        let title = e.title.to_lowercase();
        (!COVERS.iter().any(|c| title.contains(c)), e.size)
    });
    all.truncate(PICTURES);
    all
}

/// The names of the films in a folder of copies.
fn ours(root: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for file in std::fs::read_dir(root)? {
        let file = file?.file_name();
        if let Some((name, _)) = file.to_str().and_then(film::named) {
            names.push(name.to_owned());
        }
    }
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

/// Delete one film's files, or every film's.
fn remove(root: &Path, only: Option<&str>) -> std::io::Result<()> {
    for file in std::fs::read_dir(root)? {
        let file = file?;
        let name = file.file_name();
        let of = name.to_str().and_then(film::named);
        if of.is_some_and(|(name, _)| only.is_none_or(|o| o == name)) {
            std::fs::remove_file(file.path())?;
        }
    }
    Ok(())
}

/// Delete all copies in a folder, and the folder unless something else is in it.
fn clear(root: &Path) {
    let done = remove(root, None).and_then(|()| std::fs::remove_dir(root));
    match done {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(folder = %root.display(), error = %e, "couldn't delete the folder for copies of films");
        }
        _ => {}
    }
}

impl Core {
    pub(super) fn media_cache(&self) -> Option<Arc<Cache>> {
        locked(&self.inner.media.cache.now).clone()
    }

    pub(super) fn media_cache_status(&self) -> MediaCacheStatus {
        let status = self.media_cache().map(|c| c.status());
        status.unwrap_or_else(|| MediaCacheStatus {
            problem: locked(&self.inner.media.cache.problem).clone(),
            ..MediaCacheStatus::default()
        })
    }

    /// Refuse a folder where something would take the copies for downloads.
    pub(crate) fn check_media_cache(&self, s: &mut MediaSettings) -> Result<(), CoreError> {
        let new = &mut s.cache;
        new.folder = new.folder.trim().to_owned();
        if !new.enabled || new.folder.is_empty() || *new == self.settings().media.cache {
            return Ok(());
        }
        let path = Path::new(&new.folder);
        let own = &self.inner.config.data_dir;
        let mut taken = self.folders_in_use();
        taken.retain(|t| t != own && path.starts_with(t));
        if let Some(t) = taken.first() {
            return Err(CoreError::InvalidRequest(text!(
                "the copies of films can't be in {folder}, where torrents download to",
                folder = t.display()
            )));
        }
        Ok(())
    }

    /// Keep films as the settings say, until the server stops.
    pub(crate) async fn media_cache_loop(self) {
        let mut tick = tokio::time::interval(EVERY);
        let mut before = None;
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = self.inner.media.cache.changed.notified() => {}
                () = self.inner.stop.notified() => return,
            }
            let settings = self.settings().media.cache;
            // Nothing to do, and not worth waking a disk for.
            if !settings.enabled && before.as_ref() == Some(&settings) {
                continue;
            }
            self.apply_media_cache(&settings).await;
            if let Some(cache) = self.media_cache() {
                cache.sweep().await;
            }
            before = Some(settings);
        }
    }

    async fn apply_media_cache(&self, s: &MediaCacheSettings) {
        let state = &self.inner.media.cache;
        let _one = state.applying.lock().await;
        if self.stopping() {
            return;
        }
        // One that never kept anything has nothing to clear, and needs no identity yet: a backup
        // may still bring its own.
        let own = if s.enabled {
            self.media_identity().await.map(Some)
        } else {
            self.stored_media_identity().await
        };
        let root = match own {
            Ok(None) => return,
            // Two servers may share a folder, and mustn't delete each other's copies.
            Ok(Some(own)) => {
                let folder = if s.folder.is_empty() {
                    self.inner.config.data_dir.clone()
                } else {
                    PathBuf::from(&s.folder)
                };
                folder.join(format!("media-cache-{}", &own.device[..8]))
            }
            Err(e) => {
                *locked(&state.problem) = Some(Text::of(&e));
                return;
            }
        };
        let limits = Limits::of(s, self.settings().min_free_space);
        let now = self.media_cache();
        if let Some(cache) = now {
            if s.enabled && cache.root == root {
                cache.limit(limits);
                return;
            }
            *locked(&state.now) = None;
            cache.close(true).await;
        }
        *locked(&state.problem) = None;
        if !s.enabled {
            // The server may have stopped before it had deleted them.
            return blocking(move || clear(&root)).await;
        }
        let opened = match self.media_server_list().await {
            Ok(servers) => {
                let shown = root.display().to_string();
                let opened = blocking(move || Cache::open(root, limits, &servers)).await;
                opened.map_err(|e| text!("{folder}: {why}", folder = shown, why = e))
            }
            Err(e) => Err(e.text()),
        };
        match opened {
            Ok(cache) => *locked(&state.now) = Some(cache),
            Err(problem) => {
                tracing::warn!(%problem, "films from other servers can't be kept");
                *locked(&state.problem) = Some(problem);
            }
        }
    }

    /// The server stops.
    pub(crate) async fn close_media_cache(&self) {
        let state = &self.inner.media.cache;
        let _one = state.applying.lock().await;
        let cache = locked(&state.now).take();
        if let Some(cache) = cache {
            cache.close(false).await;
        }
    }
}

/// The copies, as far as there are any.
#[derive(Debug, Default)]
pub(super) struct CacheState {
    now: Mutex<Option<Arc<Cache>>>,
    /// Why there are none though there should be.
    problem: Mutex<Option<Text>>,
    pub changed: tokio::sync::Notify,
    /// Held while the settings are applied.
    applying: tokio::sync::Mutex<()>,
}

#[cfg(test)]
mod tests;
