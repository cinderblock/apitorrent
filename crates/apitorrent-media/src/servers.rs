//! Other apitorrent servers whose shared media TVs see here, each as a folder of its own. A
//! single one takes the place of the top folder when this server has nothing of its own to show.
//!
//! They are asked with a token that reads their shared media and nothing else, and what they
//! send is passed on. What plays is kept too, if the settings say so (see [`super::cache`]).
//! It is one hop: a server is asked for what it shares itself, so two that show each other
//! can't go in circles.
//!
//! A server may have several addresses, such as its own and a relay near this one. Whatever is
//! asked goes the way that works, and large files the way that is fastest, unless the addresses
//! have priorities ([`apitorrent_transfer::Ways`]). Large files may come over UDP too, by each
//! address, if the server offers it ([`apitorrent_quic`]).
//!
//! **A server that is off holds up nothing but its own folder.** The top folder is made without
//! asking anyone but a single server that takes its place; an answer is waited for only a few
//! seconds, and after a failure the server isn't asked again for a while.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_client::{Answer, ClientError, Remote, SpkiHash, Token, Trust, Via};
use apitorrent_dlna::{Kind, media_type};
use apitorrent_quic::{Ask, Line};
use apitorrent_transfer::{No, Ways};
use apitorrent_types::media::{
    MediaAddress, MediaEntry, MediaKind, MediaPage, MediaServer, MediaTransport, MediaUdpOffer,
};
use bytes::Bytes;
use futures_util::future::join_all;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{MOST_ENTRIES, MediaError};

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
/// A server has at most this many addresses.
pub const MAX_ADDRESSES: usize = 8;
/// A page of the longest listing is far smaller.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

const MAX_TITLE: usize = 500;
/// No usual file system has longer ones.
const MAX_FILE_NAME: usize = 255;
/// No torrent has folders this deep.
const MAX_DEPTH: usize = 32;

/// Starts the ids of other servers' things: `~<server>~<its id there>`.
const ELSEWHERE: char = '~';

/// A server, as it is kept, with its token.
#[derive(Clone, Serialize, Deserialize)]
#[serde(from = "Kept")]
pub struct Stored {
    /// Part of the ids of what it has, as they are here.
    pub id: String,
    pub name: String,
    pub token: String,
    /// The hash of the key it must have; `None`: the system's authorities vouch for it.
    pub key: Option<String>,
    /// One at least ([`checked`]).
    pub addresses: Vec<MediaAddress>,
}

/// [`Stored`] as it is read. Before 0.6.8 a server had an address of its own, and others.
#[derive(Deserialize)]
struct Kept {
    id: String,
    name: String,
    token: String,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    addresses: Vec<MediaAddress>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    other_urls: Vec<String>,
}

impl From<Kept> for Stored {
    fn from(k: Kept) -> Self {
        let mut addresses = k.addresses;
        addresses.extend(k.url.into_iter().chain(k.other_urls).map(address));
        Self {
            id: k.id,
            name: k.name,
            token: k.token,
            key: k.key,
            addresses,
        }
    }
}

/// An address with nothing said about it.
pub fn address(url: String) -> MediaAddress {
    MediaAddress {
        url,
        ..MediaAddress::default()
    }
}

/// The addresses of one server as they are kept, if they can be.
pub fn checked(addresses: Vec<MediaAddress>) -> Result<Vec<MediaAddress>, Text> {
    if addresses.is_empty() {
        return Err(text!("a server needs an address"));
    }
    if addresses.len() > MAX_ADDRESSES {
        return Err(text!(
            "a server can have up to {most} addresses",
            most = MAX_ADDRESSES
        ));
    }
    let mut out: Vec<MediaAddress> = Vec::new();
    for a in addresses {
        let url = apitorrent_client::remote::parse_base_url(&a.url)
            .map_err(|e| {
                text!(
                    "can't use {url}: {why}",
                    url = a.url.clone(),
                    why = Text::from(e)
                )
            })?
            .to_string();
        let via = via(&a)?;
        if via != Via::Direct && a.transport == Some(MediaTransport::Udp) {
            return Err(text!(
                "{url} can't use UDP with a proxy: everything through a proxy goes over TCP",
                url
            ));
        }
        let proxy = via.written();
        // One entry may be for TCP and another for UDP, or one with a proxy and another without.
        let same = |o: &MediaAddress| {
            o.url == url
                && o.proxy == proxy
                && (o.transport.is_none() || a.transport.is_none() || o.transport == a.transport)
        };
        if out.iter().any(same) {
            return Err(text!("{url} is in the list twice", url));
        }
        out.push(MediaAddress { url, proxy, ..a });
    }
    Ok(out)
}

/// How an address is reached.
fn via(a: &MediaAddress) -> Result<Via, Text> {
    Via::parse(a.proxy.as_deref()).map_err(|e| {
        text!(
            "can't use the proxy for {url}: {why}",
            url = a.url.clone(),
            why = Text::from(e)
        )
    })
}

/// An address as people see it: without the password of its proxy.
fn shown(a: &MediaAddress) -> MediaAddress {
    let via = Via::parse(a.proxy.as_deref());
    MediaAddress {
        proxy: via.ok().and_then(|v| v.shown()),
        ..a.clone()
    }
}

/// Put back the passwords that [`Server::shown`] left out, from the addresses it has now.
pub fn with_passwords(
    new: Vec<MediaAddress>,
    known: &[MediaAddress],
) -> Result<Vec<MediaAddress>, Text> {
    let filled = new.into_iter().map(|a| {
        if !via(&a)?.lacks_password() {
            return Ok(a);
        }
        let typed = shown(&a).proxy;
        let same = known.iter().find(|k| shown(k).proxy == typed);
        let proxy = same.map(|k| k.proxy.clone()).ok_or_else(|| {
            text!(
                "enter the proxy password for {url} again, in place of *****",
                url = a.url.clone()
            )
        })?;
        Ok(MediaAddress { proxy, ..a })
    });
    filled.collect()
}

impl std::fmt::Debug for Stored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stored")
            .field("id", &self.id)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// The addresses of a server.
pub struct Addresses {
    all: Vec<MediaAddress>,
    /// Those that differ. An address may be listed once for TCP and once for UDP.
    hosts: Vec<Host>,
    /// Which of the hosts each address in `all` is.
    host_of: Vec<usize>,
    /// Which of the hosts work.
    works: Ways,
    token: String,
    /// The ways for large files, in the order of `ways`: the number of the address in `all`, and
    /// whether it is over UDP.
    for_files: Vec<(usize, bool)>,
    pub(crate) ways: Arc<Ways>,
}

struct Host {
    remote: Remote,
    /// The same by UDP.
    line: Line,
    /// When it was last said there that nothing is sent over UDP.
    no_udp: Mutex<Option<Instant>>,
}

/// What came of asking one address.
#[derive(Debug)]
pub struct Tried {
    pub address: MediaAddress,
    /// How long the answer took, or why there is none.
    pub answer: Result<Duration, Text>,
    /// Large files can come over UDP too. `None`: it isn't to be used.
    pub over_udp: Option<bool>,
    /// The proxy that it went through, without a username and password.
    pub proxy: Option<String>,
}

/// Whether large files may come over UDP by this address. That doesn't go through a proxy.
fn may_be_udp(a: &MediaAddress) -> bool {
    a.proxy.is_none() && a.transport != Some(MediaTransport::Tcp)
}

/// Lower ones go first.
fn rank(a: &MediaAddress) -> u32 {
    a.priority.map_or(u32::MAX, u32::from)
}

/// Why something couldn't be had by one address.
enum Not {
    Away(MediaError),
    /// It answered with something else.
    Said(Answer),
}

/// Whether an answer with this status only says that the server itself can't be reached.
fn is_a_gateways(status: u16) -> bool {
    matches!(status, 502 | 504 | 520..=530)
}

/// A file on its way from another server.
pub(crate) enum Sent {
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

impl std::fmt::Debug for Addresses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let all: Vec<_> = self.all.iter().map(shown).collect();
        f.debug_struct("Addresses")
            .field("all", &all)
            .finish_non_exhaustive()
    }
}

impl Addresses {
    pub fn new(stored: &Stored) -> Result<Self, ClientError> {
        let trust = match &stored.key {
            Some(key) => Trust::Pinned {
                spki_sha256: SpkiHash::parse(key)?,
            },
            None => Trust::Os,
        };
        let all = stored.addresses.clone();
        let (mut hosts, mut ranks) = (Vec::new(), Vec::new());
        let mut host_of: Vec<usize> = Vec::new();
        let is_host = |a: &MediaAddress, b: &MediaAddress| a.url == b.url && a.proxy == b.proxy;
        for (n, a) in all.iter().enumerate() {
            if let Some(same) = all[..n].iter().position(|b| is_host(a, b)) {
                host_of.push(host_of[same]);
                continue;
            }
            host_of.push(hosts.len());
            let token = Token::new(stored.token.as_str());
            let via = Via::parse(a.proxy.as_deref())?;
            let remote = Remote::new_via(&a.url, &trust, Some(token), &via)?;
            hosts.push(Host {
                line: Line::new(remote.base_url().host_str().unwrap_or_default()),
                remote,
                no_udp: Mutex::default(),
            });
            let same = all.iter().filter(|b| is_host(a, b));
            ranks.push(same.map(rank).min().unwrap_or(u32::MAX));
        }
        let both = all.iter().enumerate().flat_map(|(n, a)| {
            let tcp = (a.transport != Some(MediaTransport::Udp)).then_some((n, false));
            let udp = may_be_udp(a).then_some((n, true));
            tcp.into_iter().chain(udp)
        });
        let for_files: Vec<_> = both.collect();
        Ok(Self {
            ways: Arc::new(Ways::new(for_files.iter().map(|(n, _)| rank(&all[*n])))),
            works: Ways::new(ranks),
            token: stored.token.clone(),
            for_files,
            hosts,
            host_of,
            all,
        })
    }

    pub fn all(&self) -> &[MediaAddress] {
        &self.all
    }

    fn host(&self, address: usize) -> &Host {
        &self.hosts[self.host_of[address]]
    }

    /// Ask each of them for the same small thing, all at once.
    pub async fn try_each(&self) -> Vec<Tried> {
        join_all((0..self.all.len()).map(|a| self.try_one(a))).await
    }

    async fn try_one(&self, address: usize) -> Tried {
        let (host, about) = (self.host(address), self.all[address].clone());
        let start = Instant::now();
        let path = listing(None, None, 0, 1);
        let asked = host.remote.open(&path, None, None);
        let answer = match within(ANSWER_WITHIN, asked).await {
            Ok(a) => match a.status() {
                200 => Ok(start.elapsed()),
                401 | 403 => Err(MediaError::Unreachable(refused())),
                404 => Err(MediaError::NotFound),
                status => Err(answered(status)),
            },
            Err(e) => Err(e),
        };
        let over_udp = if may_be_udp(&about) {
            // No file is called that. Any answer tells that the way works.
            let asked = self.ask_over_udp(host, "0", None);
            let asked = tokio::time::timeout(ANSWER_WITHIN, asked);
            Some(answer.is_ok() && asked.await.is_ok_and(|answer| answer.is_ok()))
        } else {
            None
        };
        Tried {
            proxy: host.remote.proxy(),
            address: shown(&about),
            answer: answer.map_err(why_not),
            over_udp,
        }
    }

    /// The address that large files come by, and whether over UDP, once that was measured.
    fn fastest(&self) -> Option<(&MediaAddress, bool)> {
        let (address, udp) = self.for_files[self.ways.fastest()?];
        Some((&self.all[address], udp))
    }

    /// Whether a way for large files is over UDP.
    pub(crate) fn is_udp(&self, way: usize) -> bool {
        self.for_files[way].1
    }

    /// Ask for a file's content one way, whatever the answer is.
    pub(crate) async fn ask_content(
        &self,
        way: usize,
        id: &str,
        range: Option<&str>,
    ) -> Result<Sent, MediaError> {
        let (address, udp) = self.for_files[way];
        let host = self.host(address);
        if udp {
            return self.ask_over_udp(host, id, range).await;
        }
        let path = content_path(id);
        let asked = host.remote.open(&path, range, None);
        within(SEND_WITHIN, asked).await.map(Sent::Http)
    }

    async fn ask_over_udp(
        &self,
        host: &Host,
        id: &str,
        range: Option<&str>,
    ) -> Result<Sent, MediaError> {
        let ask = Ask {
            id: id.to_owned(),
            range: range.map(str::to_owned),
            token: self.token.clone(),
        };
        let asked = host.line.ask(host.offer(), &ask);
        tokio::time::timeout(SEND_WITHIN, asked)
            .await
            .map_err(|_| MediaError::Unreachable(text!("the server doesn't answer")))?
            .map(Sent::Udp)
            .map_err(MediaError::Unreachable)
    }

    /// Ask for something the usual way, and then the others.
    async fn open(
        &self,
        path: &str,
        range: Option<&str>,
        if_range: Option<&str>,
        time: Duration,
    ) -> Result<Answer, MediaError> {
        let ask = |host: usize| async move {
            let asked = self.hosts[host].remote.open(path, range, if_range);
            let away = |e| No::ThisWay(Not::Away(e));
            let answer = within(time, asked).await.map_err(away)?;
            match answer.status() {
                200 | 206 | 416 => Ok(answer),
                status if is_a_gateways(status) => Err(away(answered(status))),
                _ => Err(No::Refused(Not::Said(answer))),
            }
        };
        match self.works.ask(self.works.usual(), ask).await {
            Ok((_, answer)) | Err(Not::Said(answer)) => Ok(answer),
            Err(Not::Away(e)) => Err(e),
        }
    }
}

impl Host {
    /// Where the server sends over UDP. Its certificate was checked, so its word is good.
    async fn offer(&self) -> Result<(u16, SpkiHash), Text> {
        let none = || text!("UDP isn't available on the server");
        let no_udp = || self.no_udp.lock().unwrap_or_else(PoisonError::into_inner);
        if no_udp().is_some_and(|t| t.elapsed() < OFFER_AGAIN) {
            return Err(none());
        }
        let path = format!("{SHARED}/udp");
        let asked = self.remote.request("GET", &path, None, None);
        let answer = tokio::time::timeout(ANSWER_WITHIN, asked)
            .await
            .map_err(|_| text!("the server doesn't answer"))?
            .map_err(Text::from)?;
        if answer.status != 200 {
            // An older one knows no such thing.
            if answer.status == 404 {
                *no_udp() = Some(Instant::now());
            }
            return Err(none());
        }
        let offer: MediaUdpOffer = serde_json::from_slice(&answer.body).map_err(|_| none())?;
        let key = SpkiHash::parse(&offer.key).map_err(|_| none())?;
        Ok((offer.port, key))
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
pub(crate) fn answered(status: u16) -> MediaError {
    MediaError::Unreachable(text!("the server answered with status {status}", status))
}

pub struct Server {
    /// Its addresses may have changed since: see `addresses`.
    stored: Stored,
    addresses: Mutex<Arc<Addresses>>,
    health: Mutex<Health>,
    listed: Mutex<HashMap<String, (Instant, Bytes)>>,
    /// Someone removed it.
    gone: AtomicBool,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.stored.fmt(f)
    }
}

#[derive(Debug, Default)]
struct Health {
    problem: Option<Text>,
    rests_until: Option<Instant>,
    /// It didn't accept the token, and nothing it said since tells otherwise.
    refuses: bool,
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

    /// Ask a server for a file by its id there, or for the part of it that `range` asks for.
    pub(crate) async fn open(
        from: Arc<Server>,
        id: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<Self, MediaError> {
        from.rests()?;
        let answer = from.content(id, range, if_range).await?;
        Ok(Self {
            rest: Rest::of(&answer),
            answer,
            id: id.to_owned(),
            from,
            lost: None,
        })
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

/// A file on another server, read without a copy of it here. To read on where the last piece ended
/// takes nothing; for any other place the server is asked again.
#[derive(Debug)]
pub struct Distant {
    from: Arc<Server>,
    /// The file's id there.
    id: String,
    size: u64,
    going: Option<Going>,
}

#[derive(Debug)]
struct Going {
    passing: Passing,
    /// The place in the file of what comes next.
    at: u64,
    left: Bytes,
}

impl Distant {
    pub(crate) fn new(from: Arc<Server>, id: &str, size: u64) -> Self {
        Self {
            from,
            id: id.to_owned(),
            size,
            going: None,
        }
    }

    pub fn length(&self) -> u64 {
        self.size
    }

    /// Up to `len` bytes from `at` on: at least one, unless the file ends there.
    pub async fn read(&mut self, at: u64, len: usize) -> Result<Bytes, MediaError> {
        if at >= self.size || len == 0 {
            return Ok(Bytes::new());
        }
        let mut going = match self.going.take().filter(|g| g.at == at) {
            Some(g) => g,
            None => Going {
                passing: self.open(at).await?,
                at,
                left: Bytes::new(),
            },
        };
        while going.left.is_empty() {
            let next = going.passing.chunk().await?;
            going.left =
                next.ok_or_else(|| MediaError::Unreachable(text!("the server stopped sending")))?;
        }
        let bytes = going.left.split_to(going.left.len().min(len));
        going.at += bytes.len() as u64;
        self.going = Some(going);
        Ok(bytes)
    }

    /// All from `at` on.
    async fn open(&self, at: u64) -> Result<Passing, MediaError> {
        let range = format!("bytes={at}-{}", self.size - 1);
        let passing = Passing::open(self.from.clone(), &self.id, Some(&range), None).await?;
        let right = |r: &Rest| (r.next, r.end, r.size) == (at, self.size, self.size);
        // Anything else is of another file.
        if passing.rest.as_ref().is_some_and(right) {
            Ok(passing)
        } else {
            Err(MediaError::NotFound)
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
pub fn elsewhere(id: &str) -> Option<(&str, Option<&str>)> {
    let id = id.strip_prefix(ELSEWHERE)?;
    match id.split_once(ELSEWHERE) {
        Some((server, id)) => is_id(id).then_some((server, Some(id))),
        None => Some((id, None)),
    }
}

/// Whether an id is of something on another server.
pub fn is_elsewhere(id: &str) -> bool {
    id.starts_with(ELSEWHERE)
}

impl Server {
    pub fn new(stored: Stored) -> Result<Self, ClientError> {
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

    /// What it was made from. Its addresses and its token may have changed since: see
    /// [`Self::to_store`].
    pub fn stored(&self) -> &Stored {
        &self.stored
    }

    pub fn addresses(&self) -> Arc<Addresses> {
        let addresses = self.addresses.lock();
        addresses.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Go by these addresses from now on, and by the token they were made with.
    pub fn change_addresses(&self, new: Addresses) {
        let mut addresses = self
            .addresses
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if addresses.token != new.token {
            // What was said to the old one says nothing about this one.
            *self.health() = Health::default();
        }
        *addresses = Arc::new(new);
    }

    /// It was removed: nothing more of it is played.
    pub fn remove(&self) {
        self.gone.store(true, Ordering::Relaxed);
    }

    pub fn to_store(&self) -> Stored {
        let addresses = self.addresses();
        Stored {
            addresses: addresses.all.clone(),
            token: addresses.token.clone(),
            ..self.stored.clone()
        }
    }

    /// The id of its own folder.
    pub fn top(&self) -> String {
        format!("{ELSEWHERE}{}", self.stored.id)
    }

    /// Whether an answer means that it can't be reached, so that what is kept of it counts.
    pub(crate) fn is_away<T>(&self, answer: &Result<T, MediaError>) -> bool {
        matches!(answer, Err(MediaError::Unreachable(_))) && !self.refuses()
    }

    /// Whether what it sent before can't be played either: it takes the token no longer.
    pub fn refuses(&self) -> bool {
        self.gone.load(Ordering::Relaxed) || self.health().refuses
    }

    fn health(&self) -> std::sync::MutexGuard<'_, Health> {
        self.health.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn shown(&self) -> MediaServer {
        let key = self.stored.key.as_deref();
        let addresses = self.addresses();
        let fastest = addresses.fastest();
        let several = addresses.all.len() > 1;
        let taken = fastest.filter(|_| several).map(|(a, _)| shown(a));
        let mut urls = addresses.all.iter().map(|a| a.url.clone());
        MediaServer {
            id: self.stored.id.clone(),
            name: self.stored.name.clone(),
            url: urls.next().unwrap_or_default(),
            other_urls: urls.collect(),
            addresses: addresses.all.iter().map(shown).collect(),
            fastest_url: taken.as_ref().map(|a| a.url.clone()),
            fastest_proxy: taken.and_then(|a| a.proxy),
            over_udp: fastest.is_some_and(|(_, udp)| udp),
            pairing_code: key
                .and_then(|k| SpkiHash::parse(k).ok())
                .map(|k| k.pairing_code()),
            problem: self.health().problem.clone(),
        }
    }

    /// Its folder, as far as is known without asking.
    pub(crate) fn folder(&self) -> MediaEntry {
        MediaEntry {
            id: self.top(),
            parent: None,
            title: self.stored.name.clone(),
            kind: MediaKind::Folder,
            entries: None,
            ending: None,
            name: None,
            size: None,
            added_at: None,
            subtitles: Vec::new(),
            cover: None,
        }
    }

    /// What is in its own folder is in the top folder instead.
    pub(crate) fn at_the_top(&self, entry: &mut MediaEntry) {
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
        e.name = e
            .name
            .filter(|n| e.ending.as_deref().is_some_and(|end| is_file_name(n, end)));
        e.cover = e.cover.filter(|c| crate::covers::is_name(&c.name));
        e.subtitles.retain_mut(|s| {
            let is_one = media_type(&s.ending).is_some_and(|t| t.kind == Kind::Subtitle);
            match id(&s.id) {
                Some(new) if is_one => {
                    s.id = new;
                    s.name = s.name.take().filter(|n| is_file_name(n, &s.ending));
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

/// Whether a file with this ending can be called that: it has the ending, and names no folder.
fn is_file_name(name: &str, ending: &str) -> bool {
    let ends = name
        .rsplit_once('.')
        .is_some_and(|(stem, e)| !stem.is_empty() && e.eq_ignore_ascii_case(ending));
    let strange = |c: char| c.is_control() || matches!(c, '/' | '\\');
    ends && name.chars().count() <= MAX_FILE_NAME && !name.contains(strange)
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
pub fn why_not(e: MediaError) -> Text {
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

/// The key a server presents, if the pairing code names it.
pub async fn presented_key(at: &MediaAddress, code: &str) -> Result<SpkiHash, Text> {
    let via = via(at)?;
    let probe = apitorrent_client::probe_via(&at.url, &Trust::Os, &via);
    let probe = tokio::time::timeout(ANSWER_WITHIN * 2, probe)
        .await
        .map_err(|_| text!("the server doesn't answer"))?
        .map_err(Text::from)?;
    let presented = probe
        .presented
        .ok_or_else(|| text!("the server didn't present a certificate"))?;
    if !presented.matches_code(code) {
        return Err(text!(
            "the server's key isn't the one the pairing code names"
        ));
    }
    Ok(presented)
}

#[cfg(test)]
pub(crate) mod tests {
    use apitorrent_types::media::{MediaCover, MediaSubtitle};

    use super::*;

    pub(crate) fn server() -> Server {
        Server::new(Stored {
            id: "ab".into(),
            name: "Seedbox".into(),
            token: "secret".into(),
            key: None,
            addresses: vec![address("https://seedbox.example/".into())],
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

    pub(crate) fn film() -> MediaEntry {
        MediaEntry {
            id: "1.2.f0".into(),
            parent: None,
            title: "Alps".into(),
            kind: MediaKind::Video,
            entries: None,
            ending: Some("mkv".into()),
            name: Some("Alps.2020.MKV".into()),
            size: Some(5),
            added_at: None,
            subtitles: vec![
                MediaSubtitle {
                    id: "1.2.f1".into(),
                    ending: "srt".into(),
                    name: Some("Alps.2020.en.srt".into()),
                },
                MediaSubtitle {
                    id: "1.2.f2".into(),
                    ending: "exe".into(),
                    name: None,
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
        assert_eq!(e.name.as_deref(), Some("Alps.2020.MKV"));
        assert_eq!(e.subtitles[0].name.as_deref(), Some("Alps.2020.en.srt"));
        let long = format!("{}.mkv", "a".repeat(MAX_FILE_NAME));
        for bad in [
            "../a.mkv",
            "a\\b.mkv",
            "a\r\n.mkv",
            ".mkv",
            "a.exe",
            "mkv",
            &long,
        ] {
            let e = MediaEntry {
                name: Some(bad.into()),
                ..film()
            };
            assert_eq!(s.here(e).unwrap().name, None, "{bad}");
        }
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
        stored.addresses = vec![address("http://127.0.0.1:1/".into())];
        let s = Server::new(stored).unwrap();
        let asked = s.ask_content("a", None, None).await;
        assert!(matches!(asked, Err(MediaError::Unreachable(_))));
        assert!(s.rests().is_ok());
        assert!(s.content("a", None, None).await.is_err());
        assert!(s.rests().is_err());
    }

    #[test]
    fn servers_from_before_there_was_a_list() {
        let old = r#"{"id":"ab","name":"Seedbox","url":"https://a.example/","token":"t",
            "key":null,"other_urls":["https://b.example/"]}"#;
        let stored: Stored = serde_json::from_str(old).unwrap();
        let all = ["https://a.example/", "https://b.example/"].map(|u| address(u.into()));
        assert_eq!(stored.addresses, all);
        let again = serde_json::to_string(&stored).unwrap();
        let again: Stored = serde_json::from_str(&again).unwrap();
        assert_eq!(again.addresses, all);
    }

    #[test]
    fn addresses_with_a_proxy() {
        let through = |proxy: &str| MediaAddress {
            proxy: Some(proxy.into()),
            ..address("https://a.example".into())
        };
        // The same address can be there without one too, and is another way.
        let own = address("https://a.example".into());
        let (secret, other) = ("socks5h://me:secret@p.example", "http://p.example:3128");
        let all = [
            own.clone(),
            through(secret),
            through(other),
            through("SYSTEM"),
        ];
        let all = checked(all.to_vec()).unwrap();
        let kept = |n: usize| all[n].proxy.as_deref();
        assert_eq!(kept(0), None);
        assert_eq!(kept(1), Some("socks5h://me:secret@p.example:1080"));
        assert_eq!(kept(3), Some("system"));
        let stored = Stored {
            addresses: all.clone(),
            ..server().stored
        };
        let server = Server::new(stored).unwrap();
        let addresses = server.addresses();
        assert_eq!(addresses.hosts.len(), 4);
        // Only the one without a proxy may come over UDP.
        let udp = addresses.for_files.iter().filter(|(_, udp)| *udp);
        assert_eq!(udp.collect::<Vec<_>>(), [&(0, true)]);

        // The password is only here, and stays when the list comes back without it.
        let seen = server.shown().addresses;
        assert!(!format!("{seen:?} {server:?} {addresses:?} {all:?}").contains("secret"));
        let hidden = "socks5h://me:*****@p.example:1080";
        assert_eq!(seen[1].proxy.as_deref(), Some(hidden));
        assert_eq!(with_passwords(seen.clone(), &all).unwrap(), all);
        let moved = through(&hidden.replace("p.example", "evil.example"));
        assert!(with_passwords(vec![moved], &all).is_err());

        let udp = MediaAddress {
            transport: Some(MediaTransport::Udp),
            ..through(other)
        };
        for bad in [
            vec![udp],
            vec![through(other), through(other)],
            vec![through("ssh://p.example")],
        ] {
            assert!(checked(bad.clone()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn which_addresses_can_be() {
        let over = |url: &str, transport| MediaAddress {
            transport,
            ..address(url.into())
        };
        let (tcp, udp) = (Some(MediaTransport::Tcp), Some(MediaTransport::Udp));
        let a = "https://a.example";
        let all = checked(vec![over(a, udp), over(a, tcp)]).unwrap();
        assert_eq!(all[0].url, "https://a.example/");
        for bad in [
            vec![],
            vec![over(a, None), over("https://a.example/", None)],
            vec![over(a, None), over(a, udp)],
            vec![over(a, tcp), over(a, tcp)],
            vec![over("http://a.example", None)],
            vec![over("a.example", None)],
            (0..9).map(|n| over(&format!("{a}/{n}"), None)).collect(),
        ] {
            assert!(checked(bad.clone()).is_err(), "{bad:?}");
        }
    }

    /// The ways for large files: the address, whether it is over UDP, and what is taken first.
    #[test]
    fn ways_by_transport_and_priority() {
        let one = |url: &str, priority, transport| MediaAddress {
            url: url.into(),
            priority,
            transport,
            proxy: None,
        };
        let ways = |all: Vec<MediaAddress>| {
            let stored = Stored {
                addresses: checked(all).unwrap(),
                ..server().stored
            };
            let a = Addresses::new(&stored).unwrap();
            let first = a.for_files[a.ways.usual()];
            (a.for_files.clone(), first, a.hosts.len(), a.works.usual())
        };
        let (tcp, udp) = (Some(MediaTransport::Tcp), Some(MediaTransport::Udp));
        let (a, b) = ("https://a.example", "https://b.example");
        assert_eq!(
            ways(vec![one(a, None, None), one(b, Some(1), None)]),
            (
                vec![(0, false), (0, true), (1, false), (1, true)],
                (1, false),
                2,
                1
            )
        );
        // One address, over UDP if that works.
        assert_eq!(
            ways(vec![one(a, None, tcp), one(a, Some(1), udp)]),
            (vec![(0, false), (1, true)], (1, true), 1, 0)
        );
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
