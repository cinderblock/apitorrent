//! What TVs ask over HTTP: what the server is, what it has, and the files themselves.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};

use apitorrent_core::Core;
use apitorrent_core::media::{MOST_ENTRIES, MediaError, Passing, ROOT, View};
use apitorrent_dlna::criteria::CAPABILITIES;
use apitorrent_dlna::description::{self, path};
use apitorrent_dlna::didl::{self, Cover, Filter, Object, Subtitle, What};
use apitorrent_dlna::media::{self, Type, media_type};
use apitorrent_dlna::soap::{self, Action, Fault};
use apitorrent_dlna::{CONNECTION_MANAGER, CONTENT_DIRECTORY, SERVER};
use apitorrent_types::media::{MediaEntry, MediaKind, MediaPage};

use super::Place;
use super::events::{Subscribers, Topic};
use crate::content_routes::{Access, Outgoing, Slot, Slots, Source, refusal};
use crate::listen::Conn;

/// No request a TV makes is near this.
const LONGEST_REQUEST: usize = 64 * 1024;
/// How long a file waits for another to end when a TV has too many: it opens a new connection
/// before it closes the last.
const WAIT_FOR_A_SLOT: Duration = Duration::from_secs(3);
/// The sizes of covers, in their addresses.
const LARGE: &str = "large";
const SMALL: &str = "small";

#[derive(Debug, Clone)]
pub(super) struct Tv {
    pub core: Core,
    pub on: SocketAddr,
    pub place: Place,
    /// Its UUID.
    pub device: String,
    pub slots: Slots,
    pub subscribers: Subscribers,
}

pub(super) fn router(tv: Tv) -> Router {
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
        .route(path::CONTENT_DIRECTORY_CONTROL, post(content))
        .route(path::CONNECTION_MANAGER_CONTROL, post(connections))
        .route(path::CONTENT_DIRECTORY_EVENTS, any(content_events))
        .route(path::CONNECTION_MANAGER_EVENTS, any(connection_events))
        // The name is for players that go by the ending.
        .route("/media/{id}/{name}", get(file))
        .route("/cover/{size}/{id}/{name}", get(cover))
        .layer(DefaultBodyLimit::max(LONGEST_REQUEST))
        .layer(middleware::from_fn_with_state(tv.clone(), guard))
        .with_state(tv)
}

/// Only devices on the interface's own network, and only when they ask for this very address:
/// a website that points its name here (DNS rebinding) is told nothing.
async fn guard(
    State(tv): State<Tv>,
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

async fn content_events(
    State(tv): State<Tv>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let peer = conn.peer.ip().to_canonical();
    tv.subscribers
        .answer(&tv.core, Topic::Content, peer, &method, &headers)
}

async fn connection_events(
    State(tv): State<Tv>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let peer = conn.peer.ip().to_canonical();
    tv.subscribers
        .answer(&tv.core, Topic::Connections, peer, &method, &headers)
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

async fn content(State(tv): State<Tv>, body: Bytes) -> Response {
    let Some(a) = soap::parse(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let done = match a.name.as_str() {
        "Browse" => tv.browse(&a).await,
        "Search" => tv.search(&a).await,
        "GetSearchCapabilities" => Ok(vec![("SearchCaps", CAPABILITIES.to_owned())]),
        // Folders come sorted, and only that way.
        "GetSortCapabilities" => Ok(vec![("SortCaps", String::new())]),
        "GetSystemUpdateID" => {
            let version = tv.core.media_version().await;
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

impl Tv {
    async fn browse(&self, a: &Action) -> Result<Values, Fault> {
        // Some players of old call it that.
        let id = a.get("ObjectID").or_else(|| a.get("ContainerID"));
        let id = id.ok_or(Fault::INVALID_ARGS)?;
        let filter = Filter::parse(a.get("Filter").unwrap_or("*"));
        match a.get("BrowseFlag") {
            Some("BrowseMetadata") => {
                let object = if id == ROOT {
                    let top = self.core.tv_children(ROOT, 0, 0).await;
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
                    let entry = self.core.tv_entry(id).await.map_err(|e| fault(&e))?;
                    self.object(entry).ok_or(Fault::NO_SUCH_OBJECT)?
                };
                Ok(self.listing(&[object], 1, &filter).await)
            }
            Some("BrowseDirectChildren") => {
                let (from, most) = part(a)?;
                let page = self.core.tv_children(id, from, most).await;
                let page = page.map_err(|e| match e {
                    MediaError::NotFound => Fault::NO_SUCH_CONTAINER,
                    e => fault(&e),
                })?;
                Ok(self.page(page, &filter).await)
            }
            _ => Err(Fault::INVALID_ARGS),
        }
    }

    async fn search(&self, a: &Action) -> Result<Values, Fault> {
        let folder = a.get("ContainerID").ok_or(Fault::INVALID_ARGS)?;
        let criteria = a.get("SearchCriteria").ok_or(Fault::INVALID_ARGS)?;
        let filter = Filter::parse(a.get("Filter").unwrap_or("*"));
        let (from, most) = part(a)?;
        let page = self.core.tv_search(folder, criteria, from, most).await;
        let page = page.map_err(|e| match e {
            MediaError::NotFound => Fault::NO_SUCH_CONTAINER,
            e => fault(&e),
        })?;
        Ok(self.page(page, &filter).await)
    }

    async fn page(&self, page: MediaPage, filter: &Filter) -> Values {
        let objects: Vec<Object> = page
            .entries
            .into_iter()
            .filter_map(|e| self.object(e))
            .collect();
        self.listing(&objects, page.total, filter).await
    }

    async fn listing(&self, objects: &[Object], total: u32, filter: &Filter) -> Values {
        vec![
            ("Result", didl::write(objects, filter)),
            ("NumberReturned", objects.len().to_string()),
            ("TotalMatches", total.to_string()),
            ("UpdateID", self.core.media_version().await.to_string()),
        ]
    }

    /// An entry of the shared media as players see it; `None` for what they can't play.
    fn object(&self, e: MediaEntry) -> Option<Object> {
        let cover = e.cover.map(|c| {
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
            let ending = e.ending?;
            What::Item {
                media: media_type(&ending)?,
                url: self.url(&e.id, &ending),
                size: e.size,
                date: e.added_at,
                subtitles: e
                    .subtitles
                    .into_iter()
                    .filter_map(|s| {
                        Some(Subtitle {
                            media: media_type(&s.ending)?,
                            url: self.url(&s.id, &s.ending),
                            ending: s.ending,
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

    fn url(&self, id: &str, ending: &str) -> String {
        format!("http://{}/media/{id}/file.{ending}", self.on)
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
async fn cover(
    State(tv): State<Tv>,
    Path((size, id, name)): Path<(String, String, String)>,
) -> Response {
    let small = match &*size {
        LARGE => false,
        SMALL => true,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let cover = match tv.core.tv_cover(&id, &name, small).await {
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

/// A file, or a part of it.
async fn file(
    State(tv): State<Tv>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    Path((id, _)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let started = tokio::time::Instant::now();
    let entry = match tv.core.tv_entry(&id).await {
        Ok(e) => e,
        Err(e) => return unavailable(&e),
    };
    let kind = entry.ending.as_deref().and_then(media_type);
    let Some(kind) = kind else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let who = conn.peer.ip().to_canonical().to_string();
    let outgoing = |file, tag, access| Outgoing {
        file,
        tag,
        content_type: kind.mime,
        started,
        slots: &tv.slots,
        wait: WAIT_FOR_A_SLOT,
        who: &who,
        access,
    };
    let r = if Core::is_elsewhere(&id) {
        // To say how long it is, nothing has to be read.
        let copy = if method == Method::HEAD {
            None
        } else {
            tv.core.tv_cached(&entry).await
        };
        match copy {
            Some(copy) => {
                let tag = copy.tag();
                outgoing(Source::Copy(copy), tag, Access::tv_elsewhere())
                    .send(&method, &headers)
                    .await
            }
            None => pass(&tv, &entry, kind, &method, &headers, &who).await,
        }
    } else {
        let place = match tv.core.media_file(View::All, &id).await {
            Ok(p) => p,
            Err(e) => return unavailable(&e),
        };
        let file = match tv.core.open_media(&place).await {
            Ok(f) => f,
            Err(e) => return bare(&refusal(&e)),
        };
        let (tag, access) = (format!("\"{id}\""), Access::tv(&tv.core, &id));
        outgoing(Source::Media(file), tag, access)
            .send(&method, &headers)
            .await
    };
    if r.status().is_success() {
        described(&tv, r, &entry, kind, &headers)
    } else {
        bare(&r)
    }
}

/// What DLNA adds to the headers of a file.
fn described(
    tv: &Tv,
    mut r: Response,
    entry: &MediaEntry,
    kind: Type,
    asked: &HeaderMap,
) -> Response {
    let h = r.headers_mut();
    h.insert(
        "contentfeatures.dlna.org",
        HeaderValue::from_static(kind.kind.features()),
    );
    // Anything can also be fetched in the background, when that is what it asks for.
    let background = asked
        .get("transfermode.dlna.org")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"background"));
    let mode = if background {
        "Background"
    } else {
        kind.kind.transfer_mode()
    };
    h.insert("transfermode.dlna.org", HeaderValue::from_static(mode));
    // Samsung's way to ask for a film's subtitles.
    if let Some(s) = entry.subtitles.first()
        && asked.contains_key("getcaptioninfo.sec")
        && let Ok(url) = HeaderValue::try_from(tv.url(&s.id, &s.ending))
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
async fn pass(
    tv: &Tv,
    entry: &MediaEntry,
    kind: Type,
    method: &Method,
    headers: &HeaderMap,
    who: &str,
) -> Response {
    let answer = Response::builder()
        .header(header::CONTENT_TYPE, kind.mime)
        .header(header::ACCEPT_RANGES, "bytes");
    if method == Method::HEAD {
        let answer = match entry.size {
            Some(n) => answer.header(header::CONTENT_LENGTH, n),
            None => answer,
        };
        return answer.body(Body::empty()).expect("the headers are valid");
    }
    let Some(slot) = tv.slots.take_within(who, WAIT_FOR_A_SLOT).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let given = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let (range, if_range) = (given(header::RANGE), given(header::IF_RANGE));
    let passing = match tv.core.tv_pass(&entry.id, range, if_range).await {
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
