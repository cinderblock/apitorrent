//! Covers of the shared films, shows, seasons, and episodes.
//!
//! Pictures next to the files are always shown. The rest come from The Movie Database (TMDB), once
//! someone turns that on with a token of their own: it is asked for the titles and years in the
//! names of the shared films, and nothing else is told to it.
//!
//! [`tmdb`] asks, and picks the title that is meant; [`titles`] has what is known, and says when
//! to ask again. The [`index`](super::index) knows what each folder and file is of. Titles are
//! looked up in the background, so a listing never waits; the pictures themselves are fetched when
//! a player first wants them, and kept ([`pictures`]).
//!
//! The server that has the files does this. One that shows them passes the pictures on.

mod pictures;
pub(super) mod titles;
mod tmdb;

use apitorrent_text::{Text, text};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime};

use apitorrent_tracker::{Http, Strict};
use apitorrent_types::media::{MediaCoverSettings, MediaCoverStatus};
use bytes::Bytes;
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore};

use super::servers::elsewhere;
use super::{MediaError, Place, View};
use crate::{Core, now_ms};
use titles::{Known, Titles, Wanted};
use tmdb::{Failed, Tmdb};

/// How often what is shared is looked through, also when nobody asks.
const EVERY: Duration = Duration::from_hours(1);
/// The same, after TMDB couldn't be asked.
const AGAIN: Duration = Duration::from_mins(10);
/// How many titles are looked up at once.
const AT_ONCE: usize = 4;
/// Players hear of new covers this often while many are found.
const TELL_EVERY: Duration = Duration::from_secs(30);
const TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How many pictures are fetched at once.
const FETCHES: usize = 8;
/// A larger picture next to a film is none for a list.
pub(super) const MAX_PICTURE: u64 = 5 << 20;
/// How long a picture next to a film may take: it may not be downloaded yet.
const READ_WITHIN: Duration = Duration::from_secs(10);
const MAX_TOKEN: usize = 2000;

/// A picture file next to what it is of.
#[derive(Debug)]
pub(super) struct Local {
    pub place: Place,
    /// As others know it. It says nothing about the file.
    pub name: String,
}

/// The picture of an entry.
#[derive(Debug, Clone)]
pub(super) enum Picture {
    Local(Arc<Local>),
    Tmdb(titles::Remote),
}

/// A cover, whole.
#[derive(Debug, Clone)]
pub struct Cover {
    /// Another picture has another one.
    pub name: String,
    pub mime: &'static str,
    pub bytes: Bytes,
}

impl Cover {
    fn new(name: String, bytes: Bytes) -> Result<Self, MediaError> {
        let mime = pictures::mime(&bytes).ok_or(MediaError::NotFound)?;
        Ok(Self { name, mime, bytes })
    }
}

#[derive(Debug)]
pub(super) struct CoverState {
    /// What the index reads.
    pub titles: Arc<RwLock<Titles>>,
    /// There may be something to look up.
    pub wake: Notify,
    status: Mutex<MediaCoverStatus>,
    /// The token that TMDB didn't accept.
    refused: Mutex<Option<String>>,
    at: Mutex<tmdb::At>,
    /// The client, and the proxy it goes through.
    http: Mutex<Option<(Option<apitorrent_engine::Proxy>, Http)>>,
    /// Held while a picture is fetched.
    going: Semaphore,
}

impl Default for CoverState {
    fn default() -> Self {
        Self {
            titles: Arc::default(),
            wake: Notify::new(),
            status: Mutex::default(),
            refused: Mutex::default(),
            at: Mutex::default(),
            http: Mutex::default(),
            going: Semaphore::new(FETCHES),
        }
    }
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is known of the titles, as it is stored.
#[derive(Default, Serialize, Deserialize)]
struct Stored {
    titles: std::collections::HashMap<String, Known>,
}

fn token(s: &MediaCoverSettings) -> Option<&str> {
    s.token.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

/// Whether these settings can be used.
pub(super) fn validate(s: &MediaCoverSettings) -> Result<(), Text> {
    let Some(token) = token(s) else {
        // Turned on without one, as after restoring a backup without secrets: the status says it.
        return Ok(());
    };
    if token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(text!(
            "that is TMDB's API key; use the longer \"API Read Access Token\" from the same page"
        ));
    }
    if token.len() > MAX_TOKEN || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(text!("that isn't a TMDB API Read Access Token"));
    }
    Ok(())
}

/// Whether what another server calls a picture can be part of an address here.
pub(super) fn is_name(name: &str) -> bool {
    let known = name
        .rsplit_once('.')
        .is_some_and(|(stem, ending)| !stem.is_empty() && matches!(ending, "jpg" | "png"));
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    known && name.len() <= 200 && name.bytes().all(plain)
}

impl Core {
    fn covers(&self) -> &CoverState {
        &self.inner.media.covers
    }

    fn covers_dir(&self) -> PathBuf {
        self.inner.config.data_dir.join("covers")
    }

    fn pictures_dir(&self) -> PathBuf {
        self.covers_dir().join("pictures")
    }

    fn titles_file(&self) -> PathBuf {
        self.covers_dir().join("titles.json")
    }

    /// Ask others than TMDB, for tests.
    #[doc(hidden)]
    pub fn look_for_covers_at(&self, api: &str, images: &str) {
        *locked(&self.covers().at) = tmdb::At {
            api: api.to_owned(),
            images: images.to_owned(),
        };
    }

    pub(super) fn covers_status(&self) -> MediaCoverStatus {
        let settings = self.settings().media.covers;
        if !settings.enabled {
            return MediaCoverStatus::default();
        }
        let mut status = locked(&self.covers().status).clone();
        if token(&settings).is_none() {
            status.problem = Some(text!("no TMDB token is set"));
        }
        status
    }

    /// Show covers from TMDB, or no longer.
    pub(super) fn covers_settings_changed(&self) {
        let settings = self.settings().media.covers;
        let on = settings.enabled && token(&settings).is_some();
        let state = self.covers();
        let mut titles = state.titles.write().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::replace(&mut titles.on, on);
        drop(titles);
        if before != on {
            self.media_looks_different();
        }
        state.wake.notify_one();
    }

    fn tmdb(&self, token: String) -> Result<Tmdb, Failed> {
        let proxy = self.tracker_proxy();
        let state = self.covers();
        let mut made = locked(&state.http);
        let http = match &*made {
            Some((through, http)) if *through == proxy => http.clone(),
            _ => {
                let strict = Strict {
                    user_agent: concat!("apitorrent/", env!("CARGO_PKG_VERSION")),
                    timeout: TIMEOUT,
                    connect_timeout: CONNECT_TIMEOUT,
                };
                let http = Http::new(self.net(), strict, proxy.clone())
                    .map_err(|e| Failed::Later(Text::from(e)))?;
                *made = Some((proxy, http.clone()));
                http
            }
        };
        Ok(Tmdb {
            http,
            at: locked(&state.at).clone(),
            token,
        })
    }

    /// Look up what is shared, until the server stops.
    pub(crate) async fn covers_loop(self) {
        let file = self.titles_file();
        let read = tokio::task::spawn_blocking(move || match std::fs::read(file) {
            Ok(json) => serde_json::from_slice::<Stored>(&json).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "couldn't read what is known of the covers");
                Stored::default()
            }),
            Err(_) => Stored::default(),
        });
        let stored = read.await.expect("reading the covers' titles panicked");
        {
            let mut titles = self.covers().titles.write();
            let titles = titles.as_deref_mut().expect("titles lock poisoned");
            titles.known = stored.titles;
        }
        self.covers_settings_changed();
        let mut wait = Duration::ZERO;
        let mut tidied: Option<Instant> = None;
        loop {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.covers().wake.notified() => {}
                () = self.inner.stop.notified() => return,
            }
            if tidied.is_none_or(|at| at.elapsed() >= EVERY) {
                self.tidy_covers().await;
                tidied = Some(Instant::now());
            }
            let failed = tokio::select! {
                failed = self.look_for_covers() => failed,
                () = self.inner.stop.notified() => return,
            };
            wait = if failed { AGAIN } else { EVERY };
        }
    }

    async fn tidy_covers(&self) {
        let known = {
            let mut titles = self.covers().titles.write();
            let titles = titles.as_deref_mut().expect("titles lock poisoned");
            let before = titles.known.len();
            titles.forget_old(now_ms());
            before != titles.known.len()
        };
        if known {
            self.save_titles().await;
        }
        let dir = self.pictures_dir();
        let tidy = move || pictures::tidy(&dir, SystemTime::now());
        let tidied = tokio::task::spawn_blocking(tidy).await;
        if let Err(e) = tidied.expect("tidying the covers panicked") {
            tracing::warn!(error = %e, "couldn't delete old covers");
        }
    }

    async fn save_titles(&self) {
        let json = {
            let titles = self.covers().titles.read();
            let titles = titles.expect("titles lock poisoned");
            serde_json::to_vec(&Stored {
                titles: titles.known.clone(),
            })
            .expect("titles serialize")
        };
        let (dir, file) = (self.covers_dir(), self.titles_file());
        let write = move || {
            std::fs::create_dir_all(&dir)?;
            let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
            io::Write::write_all(&mut tmp, &json)?;
            tmp.persist(file).map_err(|e| e.error)?;
            Ok::<_, io::Error>(())
        };
        let written = tokio::task::spawn_blocking(write).await;
        if let Err(e) = written.expect("keeping the covers' titles panicked") {
            tracing::warn!(error = %e, "couldn't keep what is known of the covers");
        }
    }

    /// Look up what is due. Whether to try again soon.
    async fn look_for_covers(&self) -> bool {
        let settings = self.settings().media.covers;
        let Some(token) = token(&settings).filter(|_| settings.enabled) else {
            *locked(&self.covers().status) = MediaCoverStatus::default();
            return false;
        };
        let Ok(index) = self.shared_media().await else {
            return true;
        };
        let wanted = index.wanted();
        drop(index);
        let refused = locked(&self.covers().refused).as_deref() == Some(token);
        self.count_covers(&wanted, !refused);
        let result = if refused {
            Err(Failed::Refused)
        } else {
            self.look_up_covers(&wanted, token).await
        };
        self.count_covers(&wanted, false);
        let mut status = locked(&self.covers().status);
        status.problem = match result {
            Ok(()) => None,
            Err(Failed::Later(why)) => {
                if status.problem.as_ref() != Some(&why) {
                    tracing::warn!(problem = %why, "covers can't be looked for");
                }
                Some(why)
            }
            Err(Failed::Refused) => {
                *locked(&self.covers().refused) = Some(token.to_owned());
                Some(text!("TMDB rejected the token"))
            }
        };
        status.problem.is_some()
    }

    fn count_covers(&self, wanted: &[Wanted], looking: bool) {
        let found = {
            let titles = self.covers().titles.read();
            let titles = titles.expect("titles lock poisoned");
            let has = |w: &&Wanted| {
                let known = titles.known.get(&w.work.key);
                known.is_some_and(|k| k.poster.is_some())
            };
            wanted.iter().filter(has).count()
        };
        let mut status = locked(&self.covers().status);
        status.titles = u32::try_from(wanted.len()).unwrap_or(u32::MAX);
        status.found = u32::try_from(found).unwrap_or(u32::MAX);
        status.looking = looking;
    }

    async fn look_up_covers(&self, wanted: &[Wanted], token: &str) -> Result<(), Failed> {
        let tmdb = self.tmdb(token.to_owned())?;
        let titles = &self.covers().titles;
        let mut answers = futures_util::stream::iter(wanted.to_vec())
            .map(|w| {
                let tmdb = tmdb.clone();
                let known = {
                    let titles = titles.read().expect("titles lock poisoned");
                    titles.known.get(&w.work.key).cloned()
                };
                async move {
                    let answer = tmdb.look_up(&w, known, now_ms()).await;
                    (w, answer)
                }
            })
            .buffer_unordered(AT_ONCE);
        let (mut new, mut asked) = (false, false);
        let mut told = Instant::now();
        let mut result = Ok(());
        while let Some((w, answer)) = answers.next().await {
            match answer {
                Ok(None) => {}
                Ok(Some(k)) => {
                    let mut titles = titles.write().expect("titles lock poisoned");
                    asked = true;
                    let before = titles.known.insert(w.work.key.clone(), k);
                    new |= before.as_ref() != titles.known.get(&w.work.key);
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
            if new && told.elapsed() >= TELL_EVERY {
                self.count_covers(wanted, true);
                self.media_looks_different();
                self.save_titles().await;
                (new, told) = (false, Instant::now());
            }
        }
        if new {
            self.media_looks_different();
        }
        if asked {
            self.save_titles().await;
        }
        result
    }

    /// The cover of an entry here, in the small size if there is one and `small`.
    pub async fn media_cover(
        &self,
        view: View,
        id: &str,
        small: bool,
    ) -> Result<Cover, MediaError> {
        let picture = self.shared_media().await?.picture_of(view, id);
        match picture.ok_or(MediaError::NotFound)? {
            Picture::Local(p) => {
                let read = tokio::time::timeout(READ_WITHIN, self.read_picture(&p.place)).await;
                let bytes = read.map_err(|_| MediaError::Unreachable(slow()))?;
                Cover::new(p.name.clone(), bytes?)
            }
            Picture::Tmdb(p) => {
                let dir = self.pictures_dir();
                let key = format!("tmdb {} {small}", p.name);
                if let Some(bytes) = pictures::get(&dir, &key).await {
                    return Cover::new(p.name, bytes);
                }
                let _one = self.covers().going.acquire().await;
                // Someone else may have fetched it meanwhile.
                if let Some(bytes) = pictures::get(&dir, &key).await {
                    return Cover::new(p.name, bytes);
                }
                let failed = |e| match e {
                    Failed::Later(why) => MediaError::Unreachable(why),
                    Failed::Refused => MediaError::NotFound,
                };
                // A picture needs no token.
                let tmdb = self.tmdb(String::new()).map_err(failed)?;
                let bytes = tmdb.picture(&p, small).await.map_err(failed)?;
                let cover = Cover::new(p.name, bytes.ok_or(MediaError::NotFound)?)?;
                pictures::put(&dir, &key, cover.bytes.clone()).await;
                Ok(cover)
            }
        }
    }

    async fn read_picture(&self, place: &Place) -> Result<Bytes, MediaError> {
        let opened = self.open_media(place).await;
        let mut file = opened.map_err(|_| MediaError::NotFound)?;
        let length = file.length();
        if length > MAX_PICTURE {
            return Err(MediaError::NotFound);
        }
        let mut all = Vec::new();
        while (all.len() as u64) < length {
            let left = usize::try_from(length).unwrap_or(usize::MAX) - all.len();
            let next = file.read(all.len() as u64, left.min(1 << 20)).await;
            let next = next.map_err(|_| MediaError::NotFound)?;
            if next.is_empty() {
                return Err(MediaError::NotFound);
            }
            all.extend_from_slice(&next);
        }
        Ok(all.into())
    }

    /// The cover of an entry as TVs see it, here or on another server. `name` is what the entry
    /// calls it.
    pub async fn tv_cover(&self, id: &str, name: &str, small: bool) -> Result<Cover, MediaError> {
        let Some((server, there)) = elsewhere(id) else {
            return self.media_cover(View::All, id, small).await;
        };
        let there = there.ok_or(MediaError::NotFound)?;
        let server = self.media_server(server).await?;
        if server.refuses() {
            return Err(MediaError::NotFound);
        }
        let dir = self.pictures_dir();
        let key = format!("{} {name} {small}", server.id());
        if let Some(bytes) = pictures::get(&dir, &key).await {
            return Cover::new(name.to_owned(), bytes);
        }
        let _one = self.covers().going.acquire().await;
        if let Some(bytes) = pictures::get(&dir, &key).await {
            return Cover::new(name.to_owned(), bytes);
        }
        let (sent, bytes) = server.cover(there, small).await?;
        let cover = Cover::new(name.to_owned(), bytes)?;
        // Not another one that it has by now.
        if sent.as_deref() == Some(name) {
            pictures::put(&dir, &key, cover.bytes.clone()).await;
        }
        Ok(cover)
    }
}

fn slow() -> Text {
    text!("the cover isn't ready yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings() {
        let ok = |token: &str| {
            validate(&MediaCoverSettings {
                enabled: true,
                token: Some(token.into()),
                token_set: false,
            })
            .is_ok()
        };
        assert!(ok("") && ok("eyJhbGciOiJIUzI1NiJ9.eyJhdWQi.a-b_c"));
        assert!(!ok("two words") && !ok(&"x".repeat(MAX_TOKEN + 1)));
        // The other secret on the same page.
        assert!(!ok("0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn names() {
        assert!(is_name("a1B2.jpg") && is_name("a-b_c.png"));
        for bad in ["", ".jpg", "a.svg", "a", "../a.jpg", "a b.jpg", "a?x.jpg"] {
            assert!(!is_name(bad), "{bad}");
        }
    }
}
