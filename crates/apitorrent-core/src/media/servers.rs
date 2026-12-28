//! Other apitorrent servers whose shared media TVs see here, each as a folder of its own. A
//! single one takes the place of the top folder when this server has nothing of its own to show.
//!
//! They are asked with a token that reads their shared media and nothing else, and what they
//! send is passed on. What plays is kept too, if the settings say so (see [`super::cache`]).
//! It is one hop: a server is asked for what it shares itself, so two that show each other
//! can't go in circles.
//!
//! A server may have several addresses, such as its own and a relay near this one. Whatever is
//! asked goes the way that works, and large files the way that is fastest
//! ([`apitorrent_transfer::Ways`]). Only its own address speaks for the server: another one that
//! refuses something just doesn't work. Large files may come over UDP too, by each address, if the
//! server offers it ([`apitorrent_quic`]).
//!
//! **A server that is off holds up nothing but its own folder.** The top folder is made without
//! asking anyone but a single server that takes its place; an answer is waited for only a few
//! seconds, and after a failure the server isn't asked again for a while.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_client::{Answer, ClientError, Remote, SpkiHash, Token, Trust};
use apitorrent_dlna::{Criteria, Kind, media_type};
use apitorrent_quic::{Ask, Line};
use apitorrent_transfer::{No, Ways};
use apitorrent_types::backup::RestoreKind;
use apitorrent_types::media::{
    AddMediaServerRequest, ChangeMediaServerRequest, MediaEntry, MediaKind, MediaPage, MediaServer,
    MediaUdpOffer,
};
use bytes::Bytes;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use super::cache::Cached;
use super::{MOST_ENTRIES, MediaError, ROOT, View};
use crate::backup::Tally;
use crate::{Core, CoreError};

/// Where the servers are kept, tokens included, as other secrets of this database are.
pub(crate) const SERVERS_KEY: &str = "media_servers";
/// How long a server may take to list something.
const ANSWER_WITHIN: Duration = Duration::from_secs(6);
/// How long it may take to start sending a file: it may have to download that part first.
const SEND_WITHIN: Duration = Duration::from_secs(50);
/// How long it may take to send a cover: it may have to fetch it first.
const COVER_WITHIN: Duration = Duration::from_secs(30);
/// A file on its way goes on if its server is back within this time, as after an update.
const BACK_WITHIN: Duration = Duration::from_mins(1);
/// How long until the server is asked again meanwhile.
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// A server that failed isn't asked again for this long.
const REST: Duration = Duration::from_secs(30);
/// A server that sends nothing over UDP is asked again whether it does after this long.
const OFFER_AGAIN: Duration = Duration::from_mins(10);
/// How long a listing is good: a TV asks for the same several times in a row.
const LISTED_FOR: Duration = Duration::from_secs(20);
const MAX_LISTED: usize = 128;
/// A page of the longest listing is far smaller.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

const MAX_SERVERS: usize = 16;
/// Besides its own.
const MAX_OTHER_URLS: usize = 4;
const MAX_NAME: usize = 64;
const MAX_TITLE: usize = 500;
/// No torrent has folders this deep.
const MAX_DEPTH: usize = 32;

/// Starts the ids of other servers' things: `~<server>~<its id there>`.
const ELSEWHERE: char = '~';

#[derive(Clone, Serialize, Deserialize)]
struct Stored {
    id: String,
    name: String,
    url: String,
    token: String,
    /// The hash of the key it must have; `None`: the system's authorities vouch for it.
    #[serde(default)]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    other_urls: Vec<String>,
}

/// The addresses of a server: its own, and then the others.
pub(super) struct Addresses {
    urls: Vec<String>,
    remotes: Vec<Remote>,
    /// Which of them work.
    works: Ways,
    token: String,
    /// The same by UDP.
    lines: Vec<Line>,
    /// When the server last said that it sends nothing over UDP.
    no_udp: Mutex<Option<Instant>>,
    /// The ways for large files: each address over TCP, and then over UDP ([`way_of`]).
    pub ways: Arc<Ways>,
}

/// The address a way goes by, and whether it is over UDP.
fn way_of(way: usize) -> (usize, bool) {
    (way / 2, way % 2 == 1)
}

/// A file on its way from another server.
pub(super) enum Sent {
    Http(Answer),
    Udp(apitorrent_quic::Answer),
}

impl Sent {
    pub fn status(&self) -> u16 {
        match self {
            Self::Http(a) => a.status(),
            Self::Udp(a) => a.status(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        match self {
            Self::Http(a) => a.header(name),
            Self::Udp(a) => a.header(name),
        }
    }

    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Text> {
        match self {
            Self::Http(a) => a.chunk().await.map_err(Text::from),
            Self::Udp(a) => a.chunk().await,
        }
    }
}

impl Addresses {
    fn new(stored: &Stored) -> Result<Self, ClientError> {
        let trust = match &stored.key {
            Some(key) => Trust::Pinned {
                spki_sha256: SpkiHash::parse(key)?,
            },
            None => Trust::Os,
        };
        let urls: Vec<_> = std::iter::once(&stored.url)
            .chain(&stored.other_urls)
            .cloned()
            .collect();
        let remote = |url: &String| {
            let token = Token::new(stored.token.as_str());
            Remote::new(url, &trust, Some(token))
        };
        let remotes: Vec<_> = urls.iter().map(remote).collect::<Result<_, _>>()?;
        let line = |r: &Remote| Line::new(r.base_url().host_str().unwrap_or_default());
        Ok(Self {
            works: Ways::new(urls.len()),
            token: stored.token.clone(),
            lines: remotes.iter().map(line).collect(),
            no_udp: Mutex::default(),
            ways: Arc::new(Ways::new(urls.len() * 2)),
            remotes,
            urls,
        })
    }

    /// The address that large files come by, and whether over UDP, once that was measured.
    fn fastest(&self) -> Option<(&str, bool)> {
        let (address, udp) = way_of(self.ways.fastest()?);
        Some((&self.urls[address], udp))
    }

    /// Ask for a file's content one way, whatever the answer is.
    pub async fn ask_content(
        &self,
        way: usize,
        id: &str,
        range: Option<&str>,
    ) -> Result<Sent, MediaError> {
        let (address, udp) = way_of(way);
        if !udp {
            let path = content_path(id);
            let asked = self.remotes[address].open(&path, range, None);
            return within(SEND_WITHIN, asked).await.map(Sent::Http);
        }
        let ask = Ask {
            id: id.to_owned(),
            range: range.map(str::to_owned),
            token: self.token.clone(),
        };
        let asked = self.lines[address].ask(self.offer(address), &ask);
        tokio::time::timeout(SEND_WITHIN, asked)
            .await
            .map_err(|_| MediaError::Unreachable(text!("the server doesn't answer")))?
            .map(Sent::Udp)
            .map_err(MediaError::Unreachable)
    }

    /// Where the server sends over UDP. Its certificate was checked, so its word is good.
    async fn offer(&self, address: usize) -> Result<(u16, SpkiHash), Text> {
        let none = || text!("UDP isn't available on the server");
        let no_udp = || self.no_udp.lock().unwrap_or_else(PoisonError::into_inner);
        if no_udp().is_some_and(|t| t.elapsed() < OFFER_AGAIN) {
            return Err(none());
        }
        let path = format!("{SHARED}/udp");
        let asked = self.remotes[address].request("GET", &path, None, None);
        let answer = tokio::time::timeout(ANSWER_WITHIN, asked)
            .await
            .map_err(|_| text!("the server doesn't answer"))?
            .map_err(Text::from)?;
        if answer.status != 200 {
            // Only its own address speaks for the server. An older one knows no such thing.
            if address == 0 && answer.status == 404 {
                *no_udp() = Some(Instant::now());
            }
            return Err(none());
        }
        let offer: MediaUdpOffer = serde_json::from_slice(&answer.body).map_err(|_| none())?;
        let key = SpkiHash::parse(&offer.key).map_err(|_| none())?;
        Ok((offer.port, key))
    }

    /// Ask for something the usual way, and then the others.
    async fn open(
        &self,
        path: &str,
        range: Option<&str>,
        if_range: Option<&str>,
        time: Duration,
    ) -> Result<Answer, MediaError> {
        let ask = |way: usize| async move {
            let asked = self.remotes[way].open(path, range, if_range);
            let answer = within(time, asked).await.map_err(No::ThisWay)?;
            // Only the server's own address speaks for it.
            if way == 0 || matches!(answer.status(), 200 | 206 | 416) {
                Ok(answer)
            } else {
                Err(No::ThisWay(answered(answer.status())))
            }
        };
        let answer = self.works.ask(self.works.usual(), ask).await;
        answer.map(|(_, answer)| answer)
    }
}

async fn within(
    time: Duration,
    asked: impl Future<Output = Result<Answer, ClientError>>,
) -> Result<Answer, MediaError> {
    tokio::time::timeout(time, asked)
        .await
        .map_err(|_| MediaError::Unreachable(text!("the server doesn't answer")))?
        .map_err(|e| MediaError::Unreachable(Text::from(e)))
}

fn content_path(id: &str) -> String {
    format!("{SHARED}/{id}/content")
}

/// An answer that says nothing about whether the server has it.
fn answered(status: u16) -> MediaError {
    MediaError::Unreachable(text!("the server answered with status {status}", status))
}

pub(super) struct Server {
    /// Without its other addresses, which may change.
    stored: Stored,
    addresses: Mutex<Arc<Addresses>>,
    health: Mutex<Health>,
    listed: Mutex<HashMap<String, (Instant, Bytes)>>,
    /// Someone removed it.
    gone: AtomicBool,
}

#[derive(Debug, Default)]
struct Health {
    problem: Option<Text>,
    rests_until: Option<Instant>,
    /// It didn't accept the token, and nothing it said since tells otherwise.
    refuses: bool,
}

#[derive(Default)]
pub(super) struct Servers {
    all: OnceCell<Mutex<Vec<Arc<Server>>>>,
}

impl std::fmt::Debug for Servers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Servers").finish_non_exhaustive()
    }
}

/// A file on its way from another server. When that is gone for a moment, whoever takes the file
/// only waits: the rest is asked for once it is back.
pub struct Passing {
    answer: Answer,
    from: Arc<Server>,
    /// The file's id there.
    id: String,
    /// `None` if the answer doesn't say which part it is.
    rest: Option<Rest>,
    /// Since when nothing comes.
    lost: Option<Instant>,
}

/// What of a file is still to come.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rest {
    next: u64,
    /// The first byte that isn't asked for.
    end: u64,
    size: u64,
    /// It says whether the file is still the same.
    tag: Option<String>,
}

impl Rest {
    fn of(answer: &Answer) -> Option<Self> {
        let tag = answer.header("etag").filter(|t| !t.starts_with("W/"));
        Self::new(
            answer.status(),
            answer.header("content-length"),
            answer.header("content-range"),
            tag,
        )
    }

    fn new(
        status: u16,
        length: Option<&str>,
        range: Option<&str>,
        tag: Option<&str>,
    ) -> Option<Self> {
        let (next, end, size) = match status {
            200 => {
                let size = length?.parse().ok()?;
                (0, size, size)
            }
            206 => {
                let (part, size) = range?.strip_prefix("bytes ")?.split_once('/')?;
                let (first, last) = part.split_once('-')?;
                let last: u64 = last.parse().ok()?;
                (
                    first.parse().ok()?,
                    last.checked_add(1)?,
                    size.parse().ok()?,
                )
            }
            _ => return None,
        };
        Some(Self {
            next,
            end,
            size,
            tag: tag.map(str::to_owned),
        })
    }
}

impl std::fmt::Debug for Passing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Passing")
            .field("from", &self.from.stored.name)
            .finish_non_exhaustive()
    }
}

impl Passing {
    pub fn status(&self) -> u16 {
        self.answer.status()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.answer.header(name)
    }

    /// The next piece; `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, MediaError> {
        if self.from.gone.load(Ordering::Relaxed) {
            return Err(MediaError::NotFound);
        }
        loop {
            match self.answer.chunk().await {
                Ok(next) => {
                    self.lost = None;
                    if let (Some(rest), Some(bytes)) = (&mut self.rest, &next) {
                        rest.next += bytes.len() as u64;
                    }
                    return Ok(next);
                }
                Err(e) => self.go_on(MediaError::Unreachable(Text::from(e))).await?,
            }
        }
    }

    /// Ask for the rest until the server sends it. `why` is what happened, if that fails.
    async fn go_on(&mut self, why: MediaError) -> Result<(), MediaError> {
        let Some(rest) = self.rest.clone().filter(|r| r.next < r.end) else {
            return Err(why);
        };
        let first = self.lost.is_none();
        let until = *self.lost.get_or_insert_with(Instant::now) + BACK_WITHIN;
        if first {
            tracing::info!(server = %self.from.stored.name, problem = ?why, "a film was cut off; asking for the rest");
        } else {
            // It answered, and then sent nothing.
            if Instant::now() >= until {
                return Err(why);
            }
            tokio::time::sleep(ASK_AGAIN).await;
        }
        let range = format!("bytes={}-{}", rest.next, rest.end - 1);
        loop {
            let asked = self
                .from
                .content(&self.id, Some(&range), rest.tag.as_deref());
            match asked.await {
                Ok(answer) => {
                    // Anything else is of another file.
                    let same =
                        |r: &Rest| (r.next, r.end, r.size) == (rest.next, rest.end, rest.size);
                    if answer.status() != 206 || !Rest::of(&answer).is_some_and(|r| same(&r)) {
                        return Err(why);
                    }
                    self.answer = answer;
                    return Ok(());
                }
                Err(MediaError::Unreachable(_))
                    if !self.from.refuses() && Instant::now() < until =>
                {
                    tokio::time::sleep(ASK_AGAIN).await;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// Whether an id another server gave can be passed on. It never has a [`ELSEWHERE`], so nothing
/// a server says leads to a third one.
fn is_id(id: &str) -> bool {
    (1..=200).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `~<server>` or `~<server>~<id>`, taken apart.
pub(super) fn elsewhere(id: &str) -> Option<(&str, Option<&str>)> {
    let id = id.strip_prefix(ELSEWHERE)?;
    match id.split_once(ELSEWHERE) {
        Some((server, id)) => is_id(id).then_some((server, Some(id))),
        None => Some((id, None)),
    }
}

impl Server {
    fn new(stored: Stored) -> Result<Self, ClientError> {
        Ok(Self {
            addresses: Mutex::new(Arc::new(Addresses::new(&stored)?)),
            stored,
            health: Mutex::default(),
            listed: Mutex::default(),
            gone: AtomicBool::new(false),
        })
    }

    pub fn id(&self) -> &str {
        &self.stored.id
    }

    pub fn addresses(&self) -> Arc<Addresses> {
        let addresses = self.addresses.lock();
        addresses.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn to_store(&self) -> Stored {
        Stored {
            other_urls: self.addresses().urls[1..].to_vec(),
            ..self.stored.clone()
        }
    }

    /// The id of its own folder.
    pub fn top(&self) -> String {
        format!("{ELSEWHERE}{}", self.stored.id)
    }

    /// Whether an answer means that it can't be reached, so that what is kept of it counts.
    fn is_away<T>(&self, answer: &Result<T, MediaError>) -> bool {
        matches!(answer, Err(MediaError::Unreachable(_))) && !self.refuses()
    }

    /// Whether what it sent before can't be played either: it takes the token no longer.
    pub fn refuses(&self) -> bool {
        self.gone.load(Ordering::Relaxed) || self.health().refuses
    }

    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn shown(&self) -> MediaServer {
        let key = self.stored.key.as_deref();
        let addresses = self.addresses();
        let fastest = addresses.fastest();
        let several = addresses.urls.len() > 1;
        MediaServer {
            id: self.stored.id.clone(),
            name: self.stored.name.clone(),
            url: self.stored.url.clone(),
            other_urls: addresses.urls[1..].to_vec(),
            fastest_url: fastest.filter(|_| several).map(|(url, _)| url.to_owned()),
            over_udp: fastest.is_some_and(|(_, udp)| udp),
            pairing_code: key
                .and_then(|k| SpkiHash::parse(k).ok())
                .map(|k| k.pairing_code()),
            problem: self.health().problem.clone(),
        }
    }

    /// Its folder, as far as is known without asking.
    fn folder(&self) -> MediaEntry {
        MediaEntry {
            id: self.top(),
            parent: None,
            title: self.stored.name.clone(),
            kind: MediaKind::Folder,
            entries: None,
            ending: None,
            size: None,
            added_at: None,
            subtitles: Vec::new(),
            cover: None,
        }
    }

    /// What is in its own folder is in the top folder instead.
    fn at_the_top(&self, entry: &mut MediaEntry) {
        if entry.parent.as_ref() == Some(&self.top()) {
            entry.parent = None;
        }
    }

    fn rests(&self) -> Result<(), MediaError> {
        let health = self.health();
        match (&health.problem, health.rests_until) {
            (Some(p), Some(until)) if until > Instant::now() => {
                Err(MediaError::Unreachable(p.clone()))
            }
            _ => Ok(()),
        }
    }

    fn failed(&self, why: Text) -> MediaError {
        let mut health = self.health();
        if health.problem.as_ref() != Some(&why) {
            tracing::warn!(server = %self.stored.name, problem = %why, "another server's media can't be had");
        }
        health.problem = Some(why.clone());
        health.rests_until = Some(Instant::now() + REST);
        MediaError::Unreachable(why)
    }

    pub fn works(&self) {
        *self.health() = Health::default();
    }

    /// What an answer that isn't a success means.
    fn refused(&self, status: u16) -> MediaError {
        match status {
            404 => MediaError::NotFound,
            400 => MediaError::BadSearch,
            401 | 403 => {
                self.health().refuses = true;
                self.failed(refused())
            }
            _ => self.failed(text!("the server answered with status {status}", status)),
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, MediaError> {
        let read = |body: &[u8]| {
            serde_json::from_slice(body)
                .map_err(|_| self.failed(text!("the server's answer can't be read")))
        };
        let known = {
            let mut listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
            listed.retain(|_, (at, _)| at.elapsed() < LISTED_FOR);
            listed.get(path).map(|(_, body)| body.clone())
        };
        if let Some(body) = known {
            return read(&body);
        }
        self.rests()?;
        let answer = tokio::time::timeout(ANSWER_WITHIN, self.ask(path)).await;
        let body = answer.map_err(|_| self.failed(text!("the server doesn't answer")))??;
        let value = read(&body)?;
        self.works();
        let mut listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        if listed.len() < MAX_LISTED {
            listed.insert(path.to_owned(), (Instant::now(), body));
        }
        Ok(value)
    }

    async fn ask(&self, path: &str) -> Result<Bytes, MediaError> {
        let lost = |e: ClientError| self.failed(Text::from(e));
        let asked = self.addresses().open(path, None, None, ANSWER_WITHIN).await;
        let mut answer = asked.inspect_err(|e| self.lost(e))?;
        if answer.status() != 200 {
            return Err(self.refused(answer.status()));
        }
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(lost)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err(self.failed(text!("the server's answer is too long")));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body.into())
    }

    /// A folder or a file, by its id there.
    pub async fn entry(&self, id: &str) -> Result<MediaEntry, MediaError> {
        let entry = self.get(&format!("{SHARED}/{id}")).await?;
        self.here(entry).ok_or(MediaError::NotFound)
    }

    /// The folders that an entry, as shown here, is in: the nearest first, without the server's
    /// own.
    pub async fn folders_above(&self, entry: &MediaEntry) -> Result<Vec<MediaEntry>, MediaError> {
        let mut all: Vec<MediaEntry> = Vec::new();
        loop {
            let nearest = all.last().unwrap_or(entry);
            let Some((_, Some(id))) = nearest.parent.as_deref().and_then(elsewhere) else {
                return Ok(all);
            };
            if all.len() == MAX_DEPTH {
                return Err(MediaError::NotFound);
            }
            let folder = self.entry(id).await?;
            all.push(folder);
        }
    }

    /// A file's content, or a part of it. It asks even a server that rests.
    pub async fn content(
        &self,
        id: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<Answer, MediaError> {
        let asked = self.ask_content(id, range, if_range).await;
        let answer = asked.inspect_err(|e| self.lost(e))?;
        self.sends(answer.status())?;
        Ok(answer)
    }

    /// Ask for a file's content, whatever the answer is. When it can't be asked, that says
    /// nothing about the server yet: other connections may work. See [`Self::lost`].
    pub async fn ask_content(
        &self,
        id: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<Answer, MediaError> {
        self.is_here()?;
        let path = content_path(id);
        let addresses = self.addresses();
        addresses.open(&path, range, if_range, SEND_WITHIN).await
    }

    /// Nobody removed it.
    pub fn is_here(&self) -> Result<(), MediaError> {
        if self.gone.load(Ordering::Relaxed) {
            return Err(MediaError::NotFound);
        }
        Ok(())
    }

    /// No connection to it works: leave it alone for a while.
    pub fn lost(&self, e: &MediaError) {
        if let MediaError::Unreachable(why) = e {
            self.failed(why.clone());
        }
    }

    /// [`Self::sends`] for what came one way: only the server's own address says that it doesn't
    /// have something, or doesn't accept the token.
    pub fn sends_by(&self, way: usize, status: u16) -> Result<(), MediaError> {
        if way == 0 || matches!(status, 200 | 206 | 416) {
            self.sends(status)
        } else {
            Err(answered(status))
        }
    }

    /// Whether an answer with this status has the content.
    pub fn sends(&self, status: u16) -> Result<(), MediaError> {
        match status {
            200 | 206 | 416 => {
                self.works();
                Ok(())
            }
            // It has the file, and can't send it now.
            status @ (409 | 429 | 503) => Err(answered(status)),
            status => Err(self.refused(status)),
        }
    }

    /// The cover of a folder or a file, and what it is called there.
    pub async fn cover(
        &self,
        id: &str,
        small: bool,
    ) -> Result<(Option<String>, Bytes), MediaError> {
        self.rests()?;
        let size = if small { "?size=small" } else { "" };
        let path = format!("{SHARED}/{id}/cover{size}");
        let away = |e: ClientError| MediaError::Unreachable(Text::from(e));
        let ask = async {
            let addresses = self.addresses();
            let mut answer = addresses.open(&path, None, None, COVER_WITHIN).await?;
            match answer.status() {
                200 => {}
                status @ (401 | 403 | 404) => return Err(self.refused(status)),
                // Its other media can still be had.
                status => return Err(answered(status)),
            }
            let name = answer
                .header("etag")
                .map(|t| t.trim_matches('"').to_owned());
            let mut body = Vec::new();
            while let Some(chunk) = answer.chunk().await.map_err(away)? {
                if body.len() + chunk.len() > MAX_ANSWER {
                    return Err(MediaError::NotFound);
                }
                body.extend_from_slice(&chunk);
            }
            Ok((name, body.into()))
        };
        tokio::time::timeout(COVER_WITHIN, ask)
            .await
            .map_err(|_| MediaError::Unreachable(text!("the server doesn't answer")))?
    }

    /// An entry as it is shown here; `None` when it makes no sense.
    pub fn here(&self, mut e: MediaEntry) -> Option<MediaEntry> {
        let id =
            |id: &str| is_id(id).then(|| format!("{ELSEWHERE}{}{ELSEWHERE}{id}", self.stored.id));
        // A file has to be what its ending says.
        let kind = e.ending.as_deref().and_then(media_type).map(|t| t.kind);
        let fits = match e.kind {
            MediaKind::Folder => e.ending.is_none(),
            MediaKind::Video => kind == Some(Kind::Video),
            MediaKind::Audio => kind == Some(Kind::Audio),
            MediaKind::Image => kind == Some(Kind::Image),
            MediaKind::Subtitle => kind == Some(Kind::Subtitle),
        };
        if !fits {
            return None;
        }
        e.id = id(&e.id)?;
        e.parent = Some(match e.parent.as_deref() {
            Some(p) => id(p)?,
            None => self.top(),
        });
        if e.title.chars().count() > MAX_TITLE {
            e.title = e.title.chars().take(MAX_TITLE).collect();
        }
        e.cover = e.cover.filter(|c| super::covers::is_name(&c.name));
        e.subtitles.retain_mut(|s| {
            let is_one = media_type(&s.ending).is_some_and(|t| t.kind == Kind::Subtitle);
            match id(&s.id) {
                Some(new) if is_one => {
                    s.id = new;
                    true
                }
                _ => false,
            }
        });
        Some(e)
    }

    pub async fn page(
        &self,
        folder: Option<&str>,
        search: Option<&str>,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        let path = listing(folder, search, from, most);
        let page: MediaPage = self.get(&path).await?;
        Ok(MediaPage {
            total: page.total,
            entries: page
                .entries
                .into_iter()
                .take(most)
                .filter_map(|e| self.here(e))
                .collect(),
        })
    }
}

fn listing(folder: Option<&str>, search: Option<&str>, from: usize, most: usize) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    if let Some(folder) = folder {
        q.append_pair("in", folder);
    }
    if let Some(search) = search {
        q.append_pair("search", search);
    }
    q.append_pair("from", &from.to_string());
    q.append_pair("limit", &most.min(MOST_ENTRIES).to_string());
    format!("{SHARED}?{}", q.finish())
}

const SHARED: &str = "/api/v1/media/shared";
fn refused() -> Text {
    text!("the server doesn't accept the token (any more)")
}

/// Why a server can't be added.
fn why_not(e: MediaError) -> Text {
    match e {
        MediaError::Unreachable(why) if why == refused() => {
            text!("the server doesn't accept the token: it has to be one for playing media")
        }
        MediaError::Unreachable(why) => text!("the server can't be asked: {why}", why),
        MediaError::NotFound | MediaError::BadSearch => {
            text!("the server doesn't share media: it may need an update")
        }
    }
}

fn invalid(message: Text) -> CoreError {
    CoreError::InvalidRequest(message)
}

impl Core {
    async fn media_servers(&self) -> Result<&Mutex<Vec<Arc<Server>>>, CoreError> {
        let servers = self.inner.media.servers.all.get_or_try_init(|| async {
            let stored = self.db(|db| db.meta(SERVERS_KEY)).await?;
            let stored: Vec<Stored> = match stored {
                Some(s) => serde_json::from_str(&s)
                    .map_err(|e| invalid(text!("the other servers can't be read"; e)))?,
                None => Vec::new(),
            };
            let mut all = Vec::new();
            for s in stored {
                let server = Server::new(s).map_err(|e| invalid(Text::from(e)))?;
                all.push(Arc::new(server));
            }
            Ok::<_, CoreError>(Mutex::new(all))
        });
        servers.await
    }

    pub(super) async fn media_server_list(&self) -> Result<Vec<Arc<Server>>, CoreError> {
        let servers = self.media_servers().await?.lock();
        Ok(servers.unwrap_or_else(PoisonError::into_inner).clone())
    }

    /// The other servers whose shared media is shown here.
    pub async fn other_media_servers(&self) -> Result<Vec<MediaServer>, CoreError> {
        let all = self.media_server_list().await?;
        Ok(all.iter().map(|s| s.shown()).collect())
    }

    /// Show another server's shared media, once it has let this one see it.
    pub async fn add_media_server(
        &self,
        req: AddMediaServerRequest,
    ) -> Result<MediaServer, CoreError> {
        let name = req.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control)
        {
            return Err(invalid(text!(
                "a server's name must be 1 to {most} printable characters",
                most = MAX_NAME
            )));
        }
        let token = req.token.trim();
        if token.is_empty() || token.len() > 500 {
            return Err(invalid(text!("that isn't an API token")));
        }
        let url = apitorrent_client::remote::parse_base_url(&req.url)
            .map_err(|e| invalid(Text::from(e)))?
            .to_string();
        let code = req.pairing_code.as_deref().map(str::trim);
        let key = match code.filter(|c| !c.is_empty()) {
            Some(code) => Some(presented_key(&url, code).await?),
            None => None,
        };
        let server = Server::new(Stored {
            id: format!("{:08x}", rand::random::<u32>()),
            name: name.to_owned(),
            url,
            token: token.to_owned(),
            key: key.map(|k| k.to_hex()),
            other_urls: Vec::new(),
        })
        .map_err(|e| invalid(Text::from(e)))?;
        let asked = server.page(None, None, 0, 1).await;
        asked.map_err(|e| invalid(why_not(e)))?;
        let server = Arc::new(server);
        let adding = server.clone();
        self.change_media_servers(move |all| {
            if all.len() >= MAX_SERVERS {
                return Err(invalid(text!("at most {most} servers", most = MAX_SERVERS)));
            }
            all.push(adding);
            Ok(())
        })
        .await?;
        Ok(server.shown())
    }

    /// Change the other addresses of a server. New ones have to let this one see its media.
    pub async fn change_media_server(
        &self,
        id: &str,
        req: ChangeMediaServerRequest,
    ) -> Result<MediaServer, CoreError> {
        let all = self.media_server_list().await?;
        let found = all.into_iter().find(|s| s.stored.id == id);
        let server = found.ok_or(CoreError::NotFound)?;
        let known = server.addresses();
        let mut other_urls = Vec::new();
        for url in &req.other_urls {
            let url = apitorrent_client::remote::parse_base_url(url)
                .map_err(|e| invalid(Text::from(e)))?
                .to_string();
            if url == server.stored.url || other_urls.contains(&url) {
                return Err(invalid(text!("{url} is in the list twice", url)));
            }
            other_urls.push(url);
        }
        if other_urls.len() > MAX_OTHER_URLS {
            return Err(invalid(text!(
                "a server can have up to {most} extra addresses",
                most = MAX_OTHER_URLS
            )));
        }
        for url in other_urls.iter().filter(|u| !known.urls.contains(u)) {
            // As a server of its own, so that only this address is asked.
            let only = Server::new(Stored {
                url: url.clone(),
                ..server.stored.clone()
            })
            .map_err(|e| invalid(Text::from(e)))?;
            if let Err(e) = only.page(None, None, 0, 1).await {
                let why = why_not(e);
                return Err(invalid(text!("can't use {url}: {why}", url, why)));
            }
        }
        let new = Addresses::new(&Stored {
            other_urls,
            ..server.stored.clone()
        });
        let new = Arc::new(new.map_err(|e| invalid(Text::from(e)))?);
        let changing = server.clone();
        self.change_media_servers(move |all| {
            if !all.iter().any(|s| Arc::ptr_eq(s, &changing)) {
                return Err(CoreError::NotFound);
            }
            *changing
                .addresses
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = new;
            Ok(())
        })
        .await?;
        Ok(server.shown())
    }

    /// Add the servers from a backup that aren't here. `stored` is what it has under
    /// [`SERVERS_KEY`]. `dry`: only count them.
    pub(crate) async fn add_saved_media_servers(
        &self,
        stored: &str,
        dry: bool,
    ) -> Result<Tally, CoreError> {
        let mut out = Tally::new(RestoreKind::MediaServers);
        let saved: Vec<Stored> = serde_json::from_str(stored)
            .map_err(|e| invalid(text!("the backup's media servers can't be read"; e)))?;
        let mut here = self.media_server_list().await?;
        let mut new = Vec::new();
        for s in saved {
            out.total += 1;
            let same = |h: &Arc<Server>| {
                h.stored.id == s.id || (&h.stored.url, &h.stored.token) == (&s.url, &s.token)
            };
            if here.iter().any(same) {
                continue;
            }
            let name = s.name.clone();
            let id_ok = s.id.len() == 8 && s.id.bytes().all(|b| b.is_ascii_hexdigit());
            let name_ok = (1..=MAX_NAME).contains(&name.chars().count())
                && !name.chars().any(char::is_control);
            let url_ok = apitorrent_client::remote::parse_base_url(&s.url).is_ok();
            if !(id_ok && name_ok && url_ok) {
                out.problem(name, text!("apitorrent didn't write it"));
                continue;
            }
            if here.len() >= MAX_SERVERS {
                out.problem(name, text!("at most {most} servers", most = MAX_SERVERS));
                continue;
            }
            match Server::new(s) {
                Ok(server) => {
                    let server = Arc::new(server);
                    here.push(server.clone());
                    new.push(server);
                    out.added += 1;
                }
                Err(e) => out.problem(name, Text::from(e)),
            }
        }
        if !dry && !new.is_empty() {
            self.change_media_servers(move |all| {
                all.extend(new);
                Ok(())
            })
            .await?;
        }
        Ok(out)
    }

    /// Show a server's media no longer, and forget its token.
    pub async fn remove_media_server(&self, id: &str) -> Result<(), CoreError> {
        let removed = id;
        let id = id.to_owned();
        self.change_media_servers(move |all| {
            let at = all.iter().position(|s| s.stored.id == id);
            let removed = all.remove(at.ok_or(CoreError::NotFound)?);
            removed.gone.store(true, Ordering::Relaxed);
            Ok(())
        })
        .await?;
        if let Some(cache) = self.media_cache() {
            cache.forget_server(removed).await;
        }
        Ok(())
    }

    async fn change_media_servers(
        &self,
        change: impl FnOnce(&mut Vec<Arc<Server>>) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let servers = self.media_servers().await?;
        let _one = self.inner.media.changing.lock().await;
        let mut new = self.media_server_list().await?;
        change(&mut new)?;
        let stored: Vec<Stored> = new.iter().map(|s| s.to_store()).collect();
        let json = serde_json::to_string(&stored).expect("servers serialize");
        self.db(move |db| db.set_meta(SERVERS_KEY, &json)).await?;
        *servers.lock().unwrap_or_else(PoisonError::into_inner) = new;
        self.inner.media.version.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub(super) async fn media_server(&self, id: &str) -> Result<Arc<Server>, MediaError> {
        let all = self.servers_or_none().await;
        let found = all.into_iter().find(|s| s.stored.id == id);
        found.ok_or(MediaError::NotFound)
    }

    /// This server's own media is there even when the others can't be read.
    async fn servers_or_none(&self) -> Vec<Arc<Server>> {
        self.media_server_list().await.unwrap_or_else(|e| {
            tracing::error!(error = %e, "couldn't read the other media servers");
            Vec::new()
        })
    }

    /// The server whose folders are at the top in place of one named after it: there is nothing
    /// else to see here.
    async fn only_server(&self) -> Result<Option<Arc<Server>>, MediaError> {
        let mut servers = self.servers_or_none().await;
        if servers.len() != 1 {
            return Ok(None);
        }
        let own = self
            .media_children(View::All, ROOT, 0, MOST_ENTRIES)
            .await?;
        let empty = own.entries.iter().all(|e| e.entries == Some(0));
        Ok(servers.pop().filter(|_| empty))
    }

    /// What TVs see: a folder or a file, here or on another server.
    pub async fn tv_entry(&self, id: &str) -> Result<MediaEntry, MediaError> {
        let mut entry = self.listed_entry(id).await?;
        if let Some(only) = self.only_server().await? {
            only.at_the_top(&mut entry);
        }
        Ok(entry)
    }

    async fn listed_entry(&self, id: &str) -> Result<MediaEntry, MediaError> {
        let Some((server, there)) = elsewhere(id) else {
            return self.media_entry(View::All, id).await;
        };
        let server = self.media_server(server).await?;
        let Some(there) = there else {
            return Ok(server.folder());
        };
        let cache = self.media_cache().filter(|_| !server.refuses());
        if let Some(kept) = cache.as_ref().and_then(|c| c.entry(id)) {
            return Ok(kept);
        }
        let asked = server.entry(there).await;
        match cache.filter(|_| server.is_away(&asked)) {
            Some(c) => c.folder(&server, id).map_or(asked, Ok),
            None => asked,
        }
    }

    /// Part of a folder as TVs see it, from entry `from` on. Of a server that can't be reached,
    /// that is what is kept of it here.
    pub async fn tv_children(
        &self,
        folder: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        if let Some((server, id)) = elsewhere(folder) {
            let server = self.media_server(server).await?;
            let page = server.page(id, None, from, most).await;
            let cache = self.media_cache().filter(|_| server.is_away(&page));
            let kept = cache.map_or_else(Vec::new, |c| c.children(&server, folder));
            if kept.is_empty() {
                return page;
            }
            return Ok(MediaPage {
                total: u32::try_from(kept.len()).unwrap_or(u32::MAX),
                entries: kept.into_iter().skip(from).take(most).collect(),
            });
        }
        if folder != ROOT {
            return self.media_children(View::All, folder, from, most).await;
        }
        if let Some(only) = self.only_server().await? {
            // At least one is asked for, also when only their number is wanted.
            let page = Box::pin(self.tv_children(&only.top(), from, most.max(1))).await;
            // Otherwise its folder below says at least which server doesn't answer.
            if let Ok(mut page) = page {
                page.entries.truncate(most);
                page.entries.iter_mut().for_each(|e| only.at_the_top(e));
                return Ok(page);
            }
        }
        let mut top = self
            .media_children(View::All, ROOT, 0, MOST_ENTRIES)
            .await?;
        let servers = self.servers_or_none().await;
        top.entries.extend(servers.iter().map(|s| s.folder()));
        Ok(MediaPage {
            total: u32::try_from(top.entries.len()).unwrap_or(u32::MAX),
            entries: top.entries.into_iter().skip(from).take(most).collect(),
        })
    }

    /// Part of what fits a player's search. At the top that is this server's own media, and then
    /// what each of the others finds. One that can't be asked is left out.
    pub async fn tv_search(
        &self,
        folder: &str,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        let Some((server, id)) = elsewhere(folder) else {
            let page = self
                .media_search(View::All, folder, criteria, from, most)
                .await?;
            return Ok(if folder == ROOT {
                self.search_servers(page, criteria, from, most.min(MOST_ENTRIES))
                    .await
            } else {
                page
            });
        };
        Criteria::parse(criteria).ok_or(MediaError::BadSearch)?;
        let server = self.media_server(server).await?;
        server.page(id, Some(criteria), from, most).await
    }

    /// Add what the other servers find to a page of what this one does.
    async fn search_servers(
        &self,
        mut page: MediaPage,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> MediaPage {
        let servers = self.servers_or_none().await;
        // All at once: several that are off take no longer than one.
        let asked = servers.iter().map(|s| async move {
            let first = s.page(None, Some(criteria), 0, 1).await;
            first.map_or(0, |p| p.total as usize)
        });
        let totals = futures_util::future::join_all(asked).await;
        let mut before = page.total as usize;
        for (server, total) in servers.iter().zip(totals) {
            let skip = from.saturating_sub(before);
            let left = most.saturating_sub(page.entries.len());
            if skip < total && left > 0 {
                let Ok(p) = server.page(None, Some(criteria), skip, left).await else {
                    continue;
                };
                page.entries.extend(p.entries);
            }
            before += total;
        }
        page.total = u32::try_from(before).unwrap_or(u32::MAX);
        page
    }

    /// A file on another server, or the part of it that `range` asks for.
    pub async fn tv_pass(
        &self,
        id: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<Passing, MediaError> {
        let Some((server, Some(id))) = elsewhere(id) else {
            return Err(MediaError::NotFound);
        };
        let from = self.media_server(server).await?;
        from.rests()?;
        let answer = from.content(id, range, if_range).await?;
        Ok(Passing {
            rest: Rest::of(&answer),
            answer,
            id: id.to_owned(),
            from,
            lost: None,
        })
    }

    /// A film or a song on another server, to play it from the copy that is made of it here.
    /// Also its subtitles and its cover, once they are here. `None`: it isn't kept.
    pub async fn tv_cached(&self, entry: &MediaEntry) -> Option<Cached> {
        let cache = self.media_cache()?;
        let (server, there) = elsewhere(&entry.id)?;
        let server = self.media_server(server).await.ok()?;
        cache.play(entry, &server, there?).await
    }

    /// Whether an id is of something on another server.
    pub fn is_elsewhere(id: &str) -> bool {
        id.starts_with(ELSEWHERE)
    }
}

/// The key a server presents, if the pairing code names it.
async fn presented_key(url: &str, code: &str) -> Result<SpkiHash, CoreError> {
    let probe = tokio::time::timeout(ANSWER_WITHIN * 2, apitorrent_client::probe(url, &Trust::Os))
        .await
        .map_err(|_| invalid(text!("the server doesn't answer")))?
        .map_err(|e| invalid(Text::from(e)))?;
    let presented = probe
        .presented
        .ok_or_else(|| invalid(text!("the server didn't present a certificate")))?;
    if !presented.matches_code(code) {
        return Err(invalid(text!(
            "the server's key isn't the one the pairing code names"
        )));
    }
    Ok(presented)
}

#[cfg(test)]
pub(super) mod tests {
    use apitorrent_types::media::{MediaCover, MediaSubtitle};

    use super::*;

    pub(in crate::media) fn server() -> Server {
        Server::new(Stored {
            id: "ab".into(),
            name: "Seedbox".into(),
            url: "https://seedbox.example/".into(),
            token: "secret".into(),
            key: None,
            other_urls: Vec::new(),
        })
        .unwrap()
    }

    #[test]
    fn what_is_still_to_come() {
        let rest = |next, end, size| {
            Some(Rest {
                next,
                end,
                size,
                tag: None,
            })
        };
        assert_eq!(Rest::new(200, Some("10"), None, None), rest(0, 10, 10));
        let part = Rest::new(206, Some("3"), Some("bytes 2-4/10"), None);
        assert_eq!(part, rest(2, 5, 10));
        for unclear in [
            Rest::new(200, None, None, None),
            Rest::new(206, Some("3"), None, None),
            Rest::new(206, Some("3"), Some("bytes 2-4/*"), None),
            Rest::new(416, Some("0"), Some("bytes */10"), None),
        ] {
            assert_eq!(unclear, None);
        }
    }

    pub(in crate::media) fn film() -> MediaEntry {
        MediaEntry {
            id: "1.2.f0".into(),
            parent: None,
            title: "Alps".into(),
            kind: MediaKind::Video,
            entries: None,
            ending: Some("mkv".into()),
            size: Some(5),
            added_at: None,
            subtitles: vec![
                MediaSubtitle {
                    id: "1.2.f1".into(),
                    ending: "srt".into(),
                },
                MediaSubtitle {
                    id: "1.2.f2".into(),
                    ending: "exe".into(),
                },
            ],
            cover: None,
        }
    }

    #[test]
    fn ids() {
        assert_eq!(elsewhere("ab.cd"), None);
        assert_eq!(elsewhere("~ab"), Some(("ab", None)));
        assert_eq!(elsewhere("~ab~1.f2"), Some(("ab", Some("1.f2"))));
        for bad in ["~ab~", "~ab~~cd~1", "~ab~../x", "~ab~a b", "~ab~a?b"] {
            assert_eq!(elsewhere(bad), None, "{bad}");
        }
    }

    #[test]
    fn what_a_server_says_is_checked() {
        let s = server();
        let e = s.here(film()).unwrap();
        assert_eq!((&*e.id, e.parent.as_deref()), ("~ab~1.2.f0", Some("~ab")));
        assert_eq!(e.subtitles.len(), 1);
        assert_eq!(e.subtitles[0].id, "~ab~1.2.f1");
        let covered = |name: &str| {
            let cover = Some(MediaCover {
                name: name.into(),
                small: true,
            });
            s.here(MediaEntry { cover, ..film() }).unwrap().cover
        };
        assert!(covered("a.jpg").is_some() && covered("../a.jpg").is_none());
        let bad = [
            // It would lead on to another server.
            MediaEntry {
                id: "~cd".into(),
                ..film()
            },
            MediaEntry {
                ending: Some("html".into()),
                ..film()
            },
            MediaEntry {
                ending: Some("mp3".into()),
                ..film()
            },
            MediaEntry {
                ending: None,
                ..film()
            },
            MediaEntry {
                parent: Some("../x".into()),
                ..film()
            },
        ];
        for e in bad {
            assert!(s.here(e.clone()).is_none(), "{e:?}");
        }
    }

    #[tokio::test]
    async fn one_connection_of_several_says_nothing_about_a_server() {
        let mut stored = server().stored;
        // Nothing listens there.
        stored.url = "http://127.0.0.1:1/".into();
        let s = Server::new(stored).unwrap();
        let asked = s.ask_content("a", None, None).await;
        assert!(matches!(asked, Err(MediaError::Unreachable(_))));
        assert!(s.rests().is_ok());
        assert!(s.content("a", None, None).await.is_err());
        assert!(s.rests().is_err());
    }

    #[test]
    fn a_failed_server_rests() {
        let s = server();
        assert!(s.rests().is_ok());
        s.failed(Text::raw("gone"));
        assert_eq!(s.rests(), Err(MediaError::Unreachable(Text::raw("gone"))));
        assert_eq!(
            s.shown()
                .problem
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("gone")
        );
        s.works();
        assert!(s.rests().is_ok() && s.shown().problem.is_none());

        // Being unreachable doesn't undo that it takes the token no longer.
        assert!(!s.refuses());
        s.refused(401);
        s.failed(Text::raw("gone"));
        assert!(s.refuses());
        s.works();
        assert!(!s.refuses());
    }
}
