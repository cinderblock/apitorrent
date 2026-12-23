//! Other apitorrent servers whose shared media TVs see here, each as a folder of its own.
//!
//! They are asked with a token that reads their shared media and nothing else, and what they
//! send is passed on, never kept. It is one hop: a server is asked for what it shares itself,
//! so two that show each other can't go in circles.
//!
//! **A server that is off holds up nothing but its own folder.** The top folder is made without
//! asking anyone; an answer is waited for only a few seconds, and after a failure the server
//! isn't asked again for a while.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_client::{ClientError, Remote, SpkiHash, Token, Trust};
use apitorrent_dlna::{Criteria, Kind, media_type};
use apitorrent_types::media::{
    AddMediaServerRequest, MediaEntry, MediaKind, MediaPage, MediaServer,
};
use bytes::Bytes;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;

use super::{MOST_ENTRIES, MediaError, ROOT, View};
use crate::{Core, CoreError};

/// Where the servers are kept, tokens included, as other secrets of this database are.
const SERVERS_KEY: &str = "media_servers";
/// How long a server may take to list something.
const ANSWER_WITHIN: Duration = Duration::from_secs(6);
/// How long it may take to start sending a file: it may have to download that part first.
const SEND_WITHIN: Duration = Duration::from_secs(50);
/// A server that failed isn't asked again for this long.
const REST: Duration = Duration::from_secs(30);
/// How long a listing is good: a TV asks for the same several times in a row.
const LISTED_FOR: Duration = Duration::from_secs(20);
const MAX_LISTED: usize = 128;
/// A page of the longest listing is far smaller.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

const MAX_SERVERS: usize = 16;
const MAX_NAME: usize = 64;
const MAX_TITLE: usize = 500;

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
}

struct Server {
    stored: Stored,
    remote: Remote,
    health: Mutex<Health>,
    listed: Mutex<HashMap<String, (Instant, Bytes)>>,
    /// Someone removed it.
    gone: AtomicBool,
}

#[derive(Debug, Default)]
struct Health {
    problem: Option<String>,
    rests_until: Option<Instant>,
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

/// A file on its way from another server.
pub struct Passing {
    answer: apitorrent_client::Answer,
    from: Arc<Server>,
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
        let next = self.answer.chunk().await;
        next.map_err(|e| MediaError::Unreachable(e.to_string()))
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
fn elsewhere(id: &str) -> Option<(&str, Option<&str>)> {
    let id = id.strip_prefix(ELSEWHERE)?;
    match id.split_once(ELSEWHERE) {
        Some((server, id)) => is_id(id).then_some((server, Some(id))),
        None => Some((id, None)),
    }
}

impl Server {
    fn new(stored: Stored) -> Result<Self, ClientError> {
        let trust = match &stored.key {
            Some(key) => Trust::Pinned {
                spki_sha256: SpkiHash::parse(key)?,
            },
            None => Trust::Os,
        };
        let token = Token::new(stored.token.as_str());
        Ok(Self {
            remote: Remote::new(&stored.url, &trust, Some(token))?,
            stored,
            health: Mutex::default(),
            listed: Mutex::default(),
            gone: AtomicBool::new(false),
        })
    }

    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn shown(&self) -> MediaServer {
        let key = self.stored.key.as_deref();
        MediaServer {
            id: self.stored.id.clone(),
            name: self.stored.name.clone(),
            url: self.stored.url.clone(),
            pairing_code: key
                .and_then(|k| SpkiHash::parse(k).ok())
                .map(|k| k.pairing_code()),
            problem: self.health().problem.clone(),
        }
    }

    /// Its folder, as far as is known without asking.
    fn folder(&self) -> MediaEntry {
        MediaEntry {
            id: format!("{ELSEWHERE}{}", self.stored.id),
            parent: None,
            title: self.stored.name.clone(),
            kind: MediaKind::Folder,
            entries: None,
            ending: None,
            size: None,
            added_at: None,
            subtitles: Vec::new(),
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

    fn failed(&self, why: String) -> MediaError {
        let mut health = self.health();
        if health.problem.as_ref() != Some(&why) {
            tracing::warn!(server = %self.stored.name, problem = %why, "another server's media can't be had");
        }
        health.problem = Some(why.clone());
        health.rests_until = Some(Instant::now() + REST);
        MediaError::Unreachable(why)
    }

    fn works(&self) {
        *self.health() = Health::default();
    }

    /// What an answer that isn't a success means.
    fn refused(&self, status: u16) -> MediaError {
        match status {
            404 => MediaError::NotFound,
            400 => MediaError::BadSearch,
            401 | 403 => self.failed(REFUSED.to_owned()),
            _ => self.failed(format!("the server answered with status {status}")),
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, MediaError> {
        let read = |body: &[u8]| {
            serde_json::from_slice(body)
                .map_err(|_| self.failed("the server's answer can't be read".to_owned()))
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
        let body = answer.map_err(|_| self.failed("the server doesn't answer".to_owned()))??;
        let value = read(&body)?;
        self.works();
        let mut listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        if listed.len() < MAX_LISTED {
            listed.insert(path.to_owned(), (Instant::now(), body));
        }
        Ok(value)
    }

    async fn ask(&self, path: &str) -> Result<Bytes, MediaError> {
        let lost = |e: ClientError| self.failed(e.to_string());
        let mut answer = self.remote.open(path, None, None).await.map_err(lost)?;
        if answer.status() != 200 {
            return Err(self.refused(answer.status()));
        }
        let mut body = Vec::new();
        while let Some(chunk) = answer.chunk().await.map_err(lost)? {
            if body.len() + chunk.len() > MAX_ANSWER {
                return Err(self.failed("the server's answer is too long".to_owned()));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body.into())
    }

    /// An entry as it is shown here; `None` when it makes no sense.
    fn here(&self, mut e: MediaEntry) -> Option<MediaEntry> {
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
            None => format!("{ELSEWHERE}{}", self.stored.id),
        });
        if e.title.chars().count() > MAX_TITLE {
            e.title = e.title.chars().take(MAX_TITLE).collect();
        }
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

    async fn page(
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
const REFUSED: &str = "the server doesn't accept the token (any more)";

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

impl Core {
    async fn media_servers(&self) -> Result<&Mutex<Vec<Arc<Server>>>, CoreError> {
        let servers = self.inner.media.servers.all.get_or_try_init(|| async {
            let stored = self.db(|db| db.meta(SERVERS_KEY)).await?;
            let stored: Vec<Stored> = match stored {
                Some(s) => serde_json::from_str(&s)
                    .map_err(|e| invalid(format!("the other servers can't be read: {e}")))?,
                None => Vec::new(),
            };
            let mut all = Vec::new();
            for s in stored {
                let server = Server::new(s).map_err(|e| invalid(e.to_string()))?;
                all.push(Arc::new(server));
            }
            Ok::<_, CoreError>(Mutex::new(all))
        });
        servers.await
    }

    async fn media_server_list(&self) -> Result<Vec<Arc<Server>>, CoreError> {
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
            return Err(invalid(format!(
                "a server's name must be 1 to {MAX_NAME} printable characters"
            )));
        }
        let token = req.token.trim();
        if token.is_empty() || token.len() > 500 {
            return Err(invalid("that isn't an API token"));
        }
        let url = apitorrent_client::remote::parse_base_url(&req.url)
            .map_err(|e| invalid(e.to_string()))?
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
        })
        .map_err(|e| invalid(e.to_string()))?;
        if let Err(e) = server.page(None, None, 0, 1).await {
            return Err(invalid(match e {
                MediaError::Unreachable(why) if why == REFUSED => {
                    "the server doesn't accept the token: it has to be one for playing media"
                        .to_owned()
                }
                MediaError::Unreachable(why) => format!("the server can't be asked: {why}"),
                MediaError::NotFound | MediaError::BadSearch => {
                    "the server doesn't share media: it may need an update".to_owned()
                }
            }));
        }
        let server = Arc::new(server);
        let adding = server.clone();
        self.change_media_servers(move |all| {
            if all.len() >= MAX_SERVERS {
                return Err(invalid(format!("at most {MAX_SERVERS} servers")));
            }
            all.push(adding);
            Ok(())
        })
        .await?;
        Ok(server.shown())
    }

    /// Show a server's media no longer, and forget its token.
    pub async fn remove_media_server(&self, id: &str) -> Result<(), CoreError> {
        let id = id.to_owned();
        self.change_media_servers(move |all| {
            let at = all.iter().position(|s| s.stored.id == id);
            let removed = all.remove(at.ok_or(CoreError::NotFound)?);
            removed.gone.store(true, Ordering::Relaxed);
            Ok(())
        })
        .await
    }

    async fn change_media_servers(
        &self,
        change: impl FnOnce(&mut Vec<Arc<Server>>) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let servers = self.media_servers().await?;
        let _one = self.inner.media.changing.lock().await;
        let mut new = self.media_server_list().await?;
        change(&mut new)?;
        let stored: Vec<&Stored> = new.iter().map(|s| &s.stored).collect();
        let json = serde_json::to_string(&stored).expect("servers serialize");
        self.db(move |db| db.set_meta(SERVERS_KEY, &json)).await?;
        *servers.lock().unwrap_or_else(PoisonError::into_inner) = new;
        self.inner.media.version.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn media_server(&self, id: &str) -> Result<Arc<Server>, MediaError> {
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

    /// What TVs see: a folder or a file, here or on another server.
    pub async fn tv_entry(&self, id: &str) -> Result<MediaEntry, MediaError> {
        let Some((server, id)) = elsewhere(id) else {
            return self.media_entry(View::All, id).await;
        };
        let server = self.media_server(server).await?;
        let Some(id) = id else {
            return Ok(server.folder());
        };
        let entry = server.get(&format!("{SHARED}/{id}")).await?;
        server.here(entry).ok_or(MediaError::NotFound)
    }

    /// Part of a folder as TVs see it, from entry `from` on.
    pub async fn tv_children(
        &self,
        folder: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        if let Some((server, id)) = elsewhere(folder) {
            let server = self.media_server(server).await?;
            return server.page(id, None, from, most).await;
        }
        if folder != ROOT {
            return self.media_children(View::All, folder, from, most).await;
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

    /// Part of what fits a player's search. At the top that is this server's own media: another
    /// server is searched from its folder on.
    pub async fn tv_search(
        &self,
        folder: &str,
        criteria: &str,
        from: usize,
        most: usize,
    ) -> Result<MediaPage, MediaError> {
        let Some((server, id)) = elsewhere(folder) else {
            return self
                .media_search(View::All, folder, criteria, from, most)
                .await;
        };
        Criteria::parse(criteria).ok_or(MediaError::BadSearch)?;
        let server = self.media_server(server).await?;
        server.page(id, Some(criteria), from, most).await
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
        let path = format!("{SHARED}/{id}/content");
        let answer = tokio::time::timeout(SEND_WITHIN, from.remote.open(&path, range, if_range))
            .await
            .map_err(|_| MediaError::Unreachable("the server doesn't answer".to_owned()))?
            .map_err(|e| from.failed(e.to_string()))?;
        match answer.status() {
            200 | 206 | 416 => {
                from.works();
                Ok(Passing { answer, from })
            }
            // It has the file, and can't send it now.
            409 | 429 | 503 => Err(MediaError::Unreachable(format!(
                "the server answered with status {}",
                answer.status()
            ))),
            status => Err(from.refused(status)),
        }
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
        .map_err(|_| invalid("the server doesn't answer"))?
        .map_err(|e| invalid(e.to_string()))?;
    let presented = probe
        .presented
        .ok_or_else(|| invalid("the server didn't present a certificate"))?;
    if !presented.matches_code(code) {
        return Err(invalid(
            "the server's key isn't the one the pairing code names",
        ));
    }
    Ok(presented)
}

#[cfg(test)]
mod tests {
    use apitorrent_types::media::MediaSubtitle;

    use super::*;

    fn server() -> Server {
        Server::new(Stored {
            id: "ab".into(),
            name: "Seedbox".into(),
            url: "https://seedbox.example/".into(),
            token: "secret".into(),
            key: None,
        })
        .unwrap()
    }

    fn film() -> MediaEntry {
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

    #[test]
    fn a_failed_server_rests() {
        let s = server();
        assert!(s.rests().is_ok());
        s.failed("gone".into());
        assert_eq!(s.rests(), Err(MediaError::Unreachable("gone".into())));
        assert_eq!(s.shown().problem.as_deref(), Some("gone"));
        s.works();
        assert!(s.rests().is_ok() && s.shown().problem.is_none());
    }
}
