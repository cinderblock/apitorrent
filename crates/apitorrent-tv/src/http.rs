//! What TVs ask over HTTP: what the server is, what it has, and the files themselves.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};

use apitorrent_dlna::criteria::CAPABILITIES;
use apitorrent_dlna::description::{self, path};
use apitorrent_dlna::didl::{self, Converted, Cover, Filter, Object, Subtitle, What};
use apitorrent_dlna::media::{self, CONVERTED, Kind, MP4, Type, media_type};
use apitorrent_dlna::soap::{self, Action, Fault};
use apitorrent_dlna::{CONNECTION_MANAGER, CONTENT_DIRECTORY, SERVER};
use apitorrent_http::{Always, Conn, Contents, FIRST_WAIT, Grant, Outgoing, Slot, Slots};
use apitorrent_media::servers::{Passing, is_elsewhere};
use apitorrent_media::{MOST_ENTRIES, MediaError, ROOT};
use apitorrent_types::media::{MediaEntry, MediaKind, MediaPage, MediaSubtitle};

use crate::events::{Subscribers, Topic};
use crate::mp4::{self, Plans};
use crate::names::{self, Asked};
use crate::{Library, Mp4, Place};

/// No request a TV makes is near this.
const LONGEST_REQUEST: usize = 64 * 1024;
/// How long a file waits for another to end when a TV has too many: it opens a new connection
/// before it closes the last.
const WAIT_FOR_A_SLOT: Duration = Duration::from_secs(3);
/// The sizes of covers, in their addresses.
const LARGE: &str = "large";
const SMALL: &str = "small";
/// Of a film's MP4.
const CONVERTED_ENDING: &str = "mp4";
/// Of this many players and what they do it is remembered that it was logged.
const MOST_PLAYERS: usize = 1000;

#[derive(Clone)]
pub(super) struct Tv<L> {
    pub library: L,
    pub on: SocketAddr,
    pub place: Place,
    /// Its UUID.
    pub device: String,
    pub slots: Slots,
    pub subscribers: Subscribers,
    pub plans: Plans,
    pub players: Players,
}

/// What each player did already, by its address. The first time is logged, to see which of the
/// formats it is offered it takes.
#[derive(Clone, Default)]
pub(super) struct Players(Arc<Mutex<HashSet<(IpAddr, &'static str)>>>);

impl Players {
    fn is_new(&self, player: IpAddr, what: &'static str) -> bool {
        let mut seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        seen.len() < MOST_PLAYERS && seen.insert((player, what))
    }

    /// `own`: the setting for films as MP4 that is for this player.
    fn looks(&self, player: IpAddr, name: &str, own: Option<Mp4>) {
        if self.is_new(player, "looks") {
            let mp4 = own.map(Mp4::name);
            tracing::info!(%player, name, mp4, "a player browses the media");
        }
    }

    fn takes(&self, player: IpAddr, headers: &HeaderMap, format: Type) {
        let plays = matches!(format.kind, Kind::Video | Kind::Audio);
        if plays && self.is_new(player, format.mime) {
            tracing::info!(%player, name = name_of(headers), format = format.mime, "a player asked for this format");
        }
    }
}

/// What a player calls itself.
fn name_of(headers: &HeaderMap) -> &str {
    let name = headers.get(header::USER_AGENT);
    let name = name.and_then(|n| n.to_str().ok()).unwrap_or_default();
    // It is plain ASCII.
    &name[..name.len().min(200)]
}

pub(super) fn router<L: Library>(tv: Tv<L>) -> Router {
    let device = description::device(&tv.place.name, &tv.device);
    let xml = |text: String| get(move || async move { document(StatusCode::OK, text) });
    Router::new()
        .route(path::DEVICE, xml(device))
        .route(
            path::CONTENT_DIRECTORY,
            xml(description::content_directory()),
        )
        .route(
            path::CONNECTION_MANAGER,
            xml(description::connection_manager()),
        )
        .route(path::ICON, get(icon))
        .route(path::CONTENT_DIRECTORY_CONTROL, post(content::<L>))
        .route(path::CONNECTION_MANAGER_CONTROL, post(connections))
        .route(path::CONTENT_DIRECTORY_EVENTS, any(content_events::<L>))
        .route(path::CONNECTION_MANAGER_EVENTS, any(connection_events::<L>))
        // The id says which file it is. The name is for players that show it or go by the
        // ending, and those that look for subtitles next to a film (see `names`).
        .route("/media/{id}/{name}", get(file::<L>))
        .route("/mp4/{id}/{name}", get(as_mp4::<L>))
        .route("/cover/{size}/{id}/{name}", get(cover::<L>))
        .layer(DefaultBodyLimit::max(LONGEST_REQUEST))
        .layer(middleware::from_fn_with_state(tv.clone(), guard::<L>))
        .with_state(tv)
}

/// Only devices on the interface's own network, and only when they ask for this very address:
/// a website that points its name here (DNS rebinding) is told nothing.
async fn guard<L: Library>(
    State(tv): State<Tv<L>>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    req: Request,
    next: Next,
) -> Response {
    let near = match conn.peer.ip().to_canonical() {
        IpAddr::V4(ip) => tv.place.has(ip),
        IpAddr::V6(_) => false,
    };
    if !near {
        return StatusCode::FORBIDDEN.into_response();
    }
    let named = req.headers().get(header::HOST);
    let host = match named {
        Some(h) => h.to_str().ok(),
        // HTTP/2, or a player old enough to say nothing. A browser always says it.
        None => Some(req.uri().authority().map_or("", |a| a.as_str())),
    };
    let ours = host.is_some_and(|h| {
        h.is_empty()
            || h == tv.on.to_string()
            || (tv.on.port() == 80 && h == tv.on.ip().to_string())
    });
    // Only a page in a browser says where it is from, and no page has anything to ask here.
    let page = req.method() != Method::GET && req.headers().contains_key(header::ORIGIN);
    if !ours || page {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    h.insert(header::SERVER, HeaderValue::from_static(SERVER));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

fn document(status: StatusCode, text: String) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "text/xml; charset=\"utf-8\""),
        // The control part of UPnP wants it there, empty.
        (HeaderName::from_static("ext"), ""),
    ];
    (status, headers, text).into_response()
}

async fn icon() -> Response {
    ([(header::CONTENT_TYPE, "image/png")], description::ICON).into_response()
}

async fn content_events<L: Library>(
    State(tv): State<Tv<L>>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let peer = conn.peer.ip().to_canonical();
    tv.subscribers
        .answer(&tv.library, Topic::Content, peer, &method, &headers)
}

async fn connection_events<L: Library>(
    State(tv): State<Tv<L>>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let peer = conn.peer.ip().to_canonical();
    tv.subscribers
        .answer(&tv.library, Topic::Connections, peer, &method, &headers)
}

fn answered(service: &str, action: &str, done: Result<Vec<(&str, String)>, Fault>) -> Response {
    match done {
        Ok(values) => {
            let values: Vec<(&str, &str)> = values.iter().map(|(n, v)| (*n, v.as_str())).collect();
            document(StatusCode::OK, soap::answer(service, action, &values))
        }
        Err(f) => document(StatusCode::INTERNAL_SERVER_ERROR, soap::fault(f)),
    }
}

async fn content<L: Library>(
    State(tv): State<Tv<L>>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(a) = soap::parse(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let (player, name) = (conn.peer.ip().to_canonical(), name_of(&headers));
    let offers = tv.library.mp4();
    let own = offers.own(player, name);
    tv.players.looks(player, name, own);
    let mp4 = own.unwrap_or(offers.usual);
    let done = match a.name.as_str() {
        "Browse" => tv.browse(&a, mp4).await,
        "Search" => tv.search(&a, mp4).await,
        "GetSearchCapabilities" => Ok(vec![("SearchCaps", CAPABILITIES.to_owned())]),
        // Folders come sorted, and only that way.
        "GetSortCapabilities" => Ok(vec![("SortCaps", String::new())]),
        "GetSystemUpdateID" => {
            let version = tv.library.version().await;
            Ok(vec![("Id", version.to_string())])
        }
        _ => Err(Fault::INVALID_ACTION),
    };
    answered(CONTENT_DIRECTORY, &a.name, done)
}

async fn connections(body: Bytes) -> Response {
    let Some(a) = soap::parse(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let done = match a.name.as_str() {
        "GetProtocolInfo" => Ok(vec![
            ("Source", media::source_protocols()),
            ("Sink", String::new()),
        ]),
        "GetCurrentConnectionIDs" => Ok(vec![("ConnectionIDs", "0".to_owned())]),
        "GetCurrentConnectionInfo" if a.get("ConnectionID").map(str::trim) != Some("0") => {
            Err(Fault::INVALID_CONNECTION)
        }
        "GetCurrentConnectionInfo" => Ok(vec![
            ("RcsID", "-1".to_owned()),
            ("AVTransportID", "-1".to_owned()),
            ("ProtocolInfo", String::new()),
            ("PeerConnectionManager", String::new()),
            ("PeerConnectionID", "-1".to_owned()),
            ("Direction", "Output".to_owned()),
            ("Status", "OK".to_owned()),
        ]),
        _ => Err(Fault::INVALID_ACTION),
    };
    answered(CONNECTION_MANAGER, &a.name, done)
}

fn fault(e: &MediaError) -> Fault {
    match e {
        MediaError::NotFound => Fault::NO_SUCH_OBJECT,
        MediaError::BadSearch => Fault::BAD_SEARCH,
        MediaError::Unreachable(_) => Fault::ACTION_FAILED,
    }
}

type Values = Vec<(&'static str, String)>;

impl<L: Library> Tv<L> {
    async fn browse(&self, a: &Action, mp4: Mp4) -> Result<Values, Fault> {
        // Some players of old call it that.
        let id = a.get("ObjectID").or_else(|| a.get("ContainerID"));
        let id = id.ok_or(Fault::INVALID_ARGS)?;
        let filter = Filter::parse(a.get("Filter").unwrap_or("*"));
        match a.get("BrowseFlag") {
            Some("BrowseMetadata") => {
                let object = if id == ROOT {
                    let top = self.library.everything().await.children(ROOT, 0, 0).await;
                    Object {
                        id: ROOT.to_owned(),
                        parent: "-1".to_owned(),
                        title: self.place.name.clone(),
                        cover: None,
                        what: What::Folder {
                            children: Some(top.map_err(|e| fault(&e))?.total),
                        },
                    }
                } else {
                    let entry = self.library.everything().await.entry(id).await;
                    let entry = entry.map_err(|e| fault(&e))?;
                    let subtitles = self.library.settings().subtitles;
                    self.object(entry, subtitles, mp4)
                        .ok_or(Fault::NO_SUCH_OBJECT)?
                };
                Ok(self.listing(&[object], 1, &filter).await)
            }
            Some("BrowseDirectChildren") => {
                let (from, most) = part(a)?;
                let all = self.library.everything().await;
                let page = all.children(id, from, most).await;
                let page = page.map_err(|e| match e {
                    MediaError::NotFound => Fault::NO_SUCH_CONTAINER,
                    e => fault(&e),
                })?;
                Ok(self.page(page, &filter, mp4).await)
            }
            _ => Err(Fault::INVALID_ARGS),
        }
    }

    async fn search(&self, a: &Action, mp4: Mp4) -> Result<Values, Fault> {
        let folder = a.get("ContainerID").ok_or(Fault::INVALID_ARGS)?;
        let criteria = a.get("SearchCriteria").ok_or(Fault::INVALID_ARGS)?;
        let filter = Filter::parse(a.get("Filter").unwrap_or("*"));
        let (from, most) = part(a)?;
        let all = self.library.everything().await;
        let page = all.search(folder, criteria, from, most).await;
        let page = page.map_err(|e| match e {
            MediaError::NotFound => Fault::NO_SUCH_CONTAINER,
            e => fault(&e),
        })?;
        Ok(self.page(page, &filter, mp4).await)
    }

    async fn page(&self, page: MediaPage, filter: &Filter, mp4: Mp4) -> Values {
        let subtitles = self.library.settings().subtitles;
        let objects: Vec<Object> = page
            .entries
            .into_iter()
            .filter_map(|e| self.object(e, subtitles, mp4))
            .collect();
        self.listing(&objects, page.total, filter).await
    }

    async fn listing(&self, objects: &[Object], total: u32, filter: &Filter) -> Values {
        vec![
            ("Result", didl::write(objects, filter)),
            ("NumberReturned", objects.len().to_string()),
            ("TotalMatches", total.to_string()),
            ("UpdateID", self.library.version().await.to_string()),
        ]
    }

    /// An entry of the shared media as a player sees it that is offered `mp4`, with its `subtitles`
    /// or without; `None` for what players can't play.
    fn object(&self, e: MediaEntry, subtitles: bool, mp4: Mp4) -> Option<Object> {
        let mp4 = self.mp4(&e, mp4);
        let cover = e.cover.as_ref().map(|c| {
            // Its name is in the address, so that a player that keeps pictures sees a new one.
            let url = |size| format!("http://{}/cover/{size}/{}/{}", self.on, e.id, c.name);
            Cover {
                url: url(LARGE),
                small: c.small.then(|| url(SMALL)),
            }
        });
        let what = if e.kind == MediaKind::Folder {
            What::Folder {
                children: e.entries,
            }
        } else {
            let its = e.subtitles.iter().filter(|_| subtitles);
            What::Item {
                mp4,
                media: media_type(e.ending.as_deref()?)?,
                url: self.url(&e.id, &names::of(&e)?),
                size: e.size,
                date: e.added_at,
                subtitles: its
                    .filter_map(|s| {
                        Some(Subtitle {
                            media: media_type(&s.ending)?,
                            url: self.subtitle_url(&e, s),
                            ending: s.ending.clone(),
                        })
                    })
                    .collect(),
            }
        };
        Some(Object {
            id: e.id,
            parent: e.parent.unwrap_or_else(|| ROOT.to_owned()),
            title: e.title,
            cover,
            what,
        })
    }

    /// The MP4 of a film that is in another format, unless it is known that it can't be one. To find
    /// that out, parts of the film are needed, so nobody looks only to list it.
    fn mp4(&self, e: &MediaEntry, offered: Mp4) -> Option<Converted> {
        if offered == Mp4::Off || !is_elsewhere(&e.id) || !mp4::is_for(e) {
            return None;
        }
        let known = self.plans.known(&e.id, e.size?);
        Some(Converted {
            url: format!(
                "http://{}/mp4/{}/{}",
                self.on,
                e.id,
                names::escaped(&names::with_ending(&names::of(e)?, CONVERTED_ENDING))
            ),
            size: known.transpose().ok()?,
            first: offered == Mp4::First,
        })
    }

    fn url(&self, id: &str, name: &str) -> String {
        format!("http://{}/media/{id}/{}", self.on, names::escaped(name))
    }

    fn subtitle_url(&self, film: &MediaEntry, s: &MediaSubtitle) -> String {
        self.url(&s.id, &names::of_subtitles(film, s))
    }

    /// Whether players may have it: subtitles only when they are to go with the films.
    fn gives(&self, e: &MediaEntry) -> bool {
        e.kind != MediaKind::Subtitle || self.library.settings().subtitles
    }

    /// What a player asks for that wants `name` next to a file, which has `ending` there: the
    /// file itself, which is `None`, or subtitles of it.
    async fn next_to(
        &self,
        file: &MediaEntry,
        ending: &str,
        name: &str,
    ) -> Result<Option<MediaEntry>, MediaError> {
        match names::asked(file, ending, name).ok_or(MediaError::NotFound)? {
            Asked::Itself => Ok(None),
            Asked::Subtitles(s) => {
                let found = self.library.everything().await.entry(&s.id).await?;
                Ok(Some(found))
            }
        }
    }
}

/// Which part of a folder is asked for. No number means all, of which there may be more than
/// fit in one answer; players then ask on.
fn part(a: &Action) -> Result<(usize, usize), Fault> {
    let from = a.number("StartingIndex")? as usize;
    let most = match a.number("RequestedCount")? as usize {
        0 => MOST_ENTRIES,
        n => n.min(MOST_ENTRIES),
    };
    Ok((from, most))
}

/// The cover of a folder or a file.
async fn cover<L: Library>(
    State(tv): State<Tv<L>>,
    Path((size, id, name)): Path<(String, String, String)>,
) -> Response {
    let small = match &*size {
        LARGE => false,
        SMALL => true,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let cover = match tv.library.cover(&id, &name, small).await {
        Ok(c) => c,
        Err(e) => return unavailable(&e),
    };
    let kind = media::Kind::Image;
    let headers = [
        (header::CONTENT_TYPE, cover.mime),
        (header::CACHE_CONTROL, "max-age=86400"),
        (
            HeaderName::from_static("contentfeatures.dlna.org"),
            kind.features(),
        ),
        (
            HeaderName::from_static("transfermode.dlna.org"),
            kind.transfer_mode(),
        ),
    ];
    (headers, cover.bytes).into_response()
}

/// A TV that wants a file, or a part of it.
struct Asks<'a> {
    slots: &'a Slots,
    /// The TV, by its address.
    who: String,
    started: tokio::time::Instant,
    method: &'a Method,
    headers: &'a HeaderMap,
    kind: Type,
}

impl Asks<'_> {
    async fn send(&self, file: impl Contents, tag: String, access: impl Grant) -> Response {
        let outgoing = Outgoing {
            file,
            tag,
            content_type: self.kind.mime,
            started: self.started,
            slots: self.slots,
            wait: WAIT_FOR_A_SLOT,
            who: &self.who,
            access,
        };
        outgoing.send(self.method, self.headers).await
    }

    /// Send a film as MP4. How that is laid out takes the film's start and its index.
    async fn send_mp4<C: Contents>(&self, plans: &Plans, id: &str, film: C) -> Response {
        let converted = plans.convert(id, film);
        match tokio::time::timeout_at(self.started + FIRST_WAIT, converted).await {
            Ok(Ok((mp4, tag))) => self.send(mp4, tag, Always).await,
            Ok(Err(e)) => mp4::Converted::<C>::refusal(&e),
            Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }
}

/// A file, or a part of it. Or the subtitles next to it.
async fn file<L: Library>(
    State(tv): State<Tv<L>>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    Path((id, name)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let started = tokio::time::Instant::now();
    let entry = match tv.library.everything().await.entry(&id).await {
        Ok(e) => e,
        Err(e) => return unavailable(&e),
    };
    let ending = entry.ending.as_deref().unwrap_or_default();
    let entry = match tv.next_to(&entry, ending, &name).await {
        Ok(subtitles) => subtitles.unwrap_or(entry),
        Err(e) => return unavailable(&e),
    };
    send_file(&tv, entry, &conn, started, &method, &headers).await
}

async fn send_file<L: Library>(
    tv: &Tv<L>,
    entry: MediaEntry,
    conn: &Conn,
    started: tokio::time::Instant,
    method: &Method,
    headers: &HeaderMap,
) -> Response {
    let kind = entry.ending.as_deref().and_then(media_type);
    let Some(kind) = kind.filter(|_| tv.gives(&entry)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let all = tv.library.everything().await;
    let id = &entry.id;
    let player = conn.peer.ip().to_canonical();
    tv.players.takes(player, headers, kind);
    let asks = Asks {
        slots: &tv.slots,
        who: player.to_string(),
        started,
        method,
        headers,
        kind,
    };
    let r = if is_elsewhere(id) {
        // To say how long it is, nothing has to be read.
        let copy = if method == Method::HEAD {
            None
        } else {
            all.cached(&entry).await
        };
        match copy {
            Some(copy) => {
                let tag = copy.tag();
                asks.send(copy, tag, Always).await
            }
            None => pass(tv, &entry, &asks).await,
        }
    } else {
        match tv.library.open(id).await {
            Ok((file, access)) => asks.send(file, format!("\"{id}\""), access).await,
            Err(e) => L::File::refusal(&e),
        }
    };
    if r.status().is_success() {
        described(tv, r, &entry, kind.kind, kind.kind.features(), headers)
    } else {
        bare(&r)
    }
}

/// A film as MP4, or a part of it. Or the subtitles next to it.
async fn as_mp4<L: Library>(
    State(tv): State<Tv<L>>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    Path((id, name)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let started = tokio::time::Instant::now();
    let all = tv.library.everything().await;
    let entry = match all.entry(&id).await {
        Ok(e) => e,
        Err(e) => return unavailable(&e),
    };
    if !tv.library.mp4().to_anyone() || tv.mp4(&entry, Mp4::Also).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    match tv.next_to(&entry, CONVERTED_ENDING, &name).await {
        Ok(None) => {}
        Ok(Some(subtitles)) => {
            return send_file(&tv, subtitles, &conn, started, &method, &headers).await;
        }
        Err(e) => return unavailable(&e),
    }
    let player = conn.peer.ip().to_canonical();
    tv.players.takes(player, &headers, MP4);
    let asks = Asks {
        slots: &tv.slots,
        who: player.to_string(),
        started,
        method: &method,
        headers: &headers,
        kind: MP4,
    };
    let r = match all.cached(&entry).await {
        Some(copy) => asks.send_mp4(&tv.plans, &id, copy).await,
        None => match all.distant(&entry) {
            Ok(film) => asks.send_mp4(&tv.plans, &id, film).await,
            Err(e) => unavailable(&e),
        },
    };
    if r.status().is_success() {
        described(&tv, r, &entry, MP4.kind, CONVERTED, &headers)
    } else {
        bare(&r)
    }
}

/// What DLNA adds to the headers of a file.
fn described<L: Library>(
    tv: &Tv<L>,
    mut r: Response,
    entry: &MediaEntry,
    kind: Kind,
    features: &'static str,
    asked: &HeaderMap,
) -> Response {
    let h = r.headers_mut();
    h.insert(
        "contentfeatures.dlna.org",
        HeaderValue::from_static(features),
    );
    // Anything can also be fetched in the background, when that is what it asks for.
    let background = asked
        .get("transfermode.dlna.org")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"background"));
    let mode = if background {
        "Background"
    } else {
        kind.transfer_mode()
    };
    h.insert("transfermode.dlna.org", HeaderValue::from_static(mode));
    // Samsung's way to ask for a film's subtitles.
    if let Some(s) = entry.subtitles.first()
        && asked.contains_key("getcaptioninfo.sec")
        && tv.library.settings().subtitles
        && let Ok(url) = HeaderValue::try_from(tv.subtitle_url(entry, s))
    {
        h.insert("captioninfo.sec", url);
    }
    r
}

/// A refusal without its reason: a TV can do nothing with it, and it could name something.
fn bare(r: &Response) -> Response {
    let mut new = r.status().into_response();
    for name in [header::RETRY_AFTER, header::CONTENT_RANGE, header::ETAG] {
        if let Some(v) = r.headers().get(&name) {
            new.headers_mut().insert(name, v.clone());
        }
    }
    new
}

fn unavailable(e: &MediaError) -> Response {
    match e {
        MediaError::NotFound | MediaError::BadSearch => StatusCode::NOT_FOUND,
        MediaError::Unreachable(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
    .into_response()
}

/// Pass a file on from another server.
async fn pass<L: Library>(tv: &Tv<L>, entry: &MediaEntry, asks: &Asks<'_>) -> Response {
    let answer = Response::builder()
        .header(header::CONTENT_TYPE, asks.kind.mime)
        .header(header::ACCEPT_RANGES, "bytes");
    if asks.method == Method::HEAD {
        let answer = match entry.size {
            Some(n) => answer.header(header::CONTENT_LENGTH, n),
            None => answer,
        };
        return answer.body(Body::empty()).expect("the headers are valid");
    }
    let Some(slot) = asks.slots.take_within(&asks.who, WAIT_FOR_A_SLOT).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let given = |name| asks.headers.get(name).and_then(|v| v.to_str().ok());
    let (range, if_range) = (given(header::RANGE), given(header::IF_RANGE));
    let all = tv.library.everything().await;
    let passing = match all.pass(&entry.id, range, if_range).await {
        Ok(p) => p,
        Err(e) => return unavailable(&e),
    };
    let status = StatusCode::from_u16(passing.status()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut answer = answer.status(status);
    for name in [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ETAG] {
        if let Some(v) = passing.header(name.as_str()) {
            answer = answer.header(name, v);
        }
    }
    let body = if status.is_success() {
        passed_on(passing, slot)
    } else {
        Body::empty()
    };
    answer
        .body(body)
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

fn passed_on(passing: Passing, slot: Slot) -> Body {
    Body::from_stream(futures_util::stream::try_unfold(
        (passing, slot),
        |(mut p, slot)| async move {
            let next = p.chunk().await.map_err(io::Error::other)?;
            slot.sent();
            Ok::<_, io::Error>(next.map(|bytes| (bytes, (p, slot))))
        },
    ))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn a_part() {
        let asked = |from: &str, most: &str| {
            let mut body = String::from("<Envelope><Body><Browse>");
            for (name, value) in [("StartingIndex", from), ("RequestedCount", most)] {
                write!(body, "<{name}>{value}</{name}>").unwrap();
            }
            body.push_str("</Browse></Body></Envelope>");
            part(&soap::parse(body.as_bytes()).unwrap())
        };
        assert_eq!(asked("0", "0"), Ok((0, MOST_ENTRIES)));
        assert_eq!(asked("20", "10"), Ok((20, 10)));
        assert_eq!(asked("0", "999999"), Ok((0, MOST_ENTRIES)));
        assert_eq!(asked("-1", "10"), Err(Fault::INVALID_ARGS));
    }
}
