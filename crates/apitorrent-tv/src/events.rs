//! TVs that want to hear when the shared media changed (GENA, the events of UPnP).
//!
//! A subscriber names the address it wants to be told at. Only its own is taken, so nobody can
//! have this server send requests to someone else.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpSocket;
use url::Url;

use apitorrent_dlna::{event, media};

use crate::Library;

/// The longest a subscription holds before it is renewed, which is also what one without a
/// wish gets.
const LONGEST: Duration = Duration::from_mins(30);
const SHORTEST: Duration = Duration::from_mins(1);
/// How often it is looked whether something changed, while someone wants to know.
const LOOK_EVERY: Duration = Duration::from_secs(30);
/// How long telling one subscriber may take.
const TELL_WITHIN: Duration = Duration::from_secs(3);
/// A subscriber that can't be reached this many times in a row is forgotten.
const MOST_MISSED: u32 = 3;

const MOST: usize = 64;
const MOST_EACH: usize = 8;

/// The service a subscription is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Topic {
    Content,
    Connections,
}

#[derive(Debug, Clone)]
struct Subscriber {
    id: String,
    topic: Topic,
    at: Url,
    ip: IpAddr,
    until: Instant,
    /// The number of the next event; the first is 0.
    next: u32,
    /// The version of the media it knows about.
    told: Option<u32>,
    missed: u32,
}

/// Those on one network.
#[derive(Debug, Clone)]
pub(super) struct Subscribers {
    all: Arc<Mutex<Vec<Subscriber>>>,
    /// The server's address on that network, which they are told from.
    own: Ipv4Addr,
}

impl Subscribers {
    pub(super) fn new(own: Ipv4Addr) -> Self {
        Self {
            all: Arc::default(),
            own,
        }
    }

    fn all(&self) -> std::sync::MutexGuard<'_, Vec<Subscriber>> {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|s| s.until > Instant::now());
        all
    }

    /// Answer `SUBSCRIBE` and `UNSUBSCRIBE`.
    pub(super) fn answer(
        &self,
        library: &impl Library,
        topic: Topic,
        peer: IpAddr,
        method: &Method,
        headers: &HeaderMap,
    ) -> Response {
        let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
        let sid = get("sid").map(str::trim);
        let lasts = get("timeout")
            .and_then(event::timeout)
            .map_or(LONGEST, |s| Duration::from_secs(s.into()))
            .clamp(SHORTEST, LONGEST);
        match (method.as_str(), sid) {
            ("SUBSCRIBE", Some(sid)) => {
                let mut all = self.all();
                let known = all.iter_mut().find(|s| s.is(sid, topic, peer));
                let Some(s) = known else {
                    return StatusCode::PRECONDITION_FAILED.into_response();
                };
                s.until = Instant::now() + lasts;
                subscribed(&s.id, lasts)
            }
            ("SUBSCRIBE", None) => {
                if get("nt").map(str::trim) != Some("upnp:event") {
                    return StatusCode::PRECONDITION_FAILED.into_response();
                }
                let at = get("callback").and_then(|c| own_address(c, peer));
                let Some(at) = at else {
                    return StatusCode::PRECONDITION_FAILED.into_response();
                };
                let mut all = self.all();
                let mine = all.iter().filter(|s| s.ip == peer).count();
                if all.len() >= MOST || mine >= MOST_EACH {
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
                let id = new_id();
                all.push(Subscriber {
                    id: id.clone(),
                    topic,
                    at,
                    ip: peer,
                    until: Instant::now() + lasts,
                    next: 0,
                    told: None,
                    missed: 0,
                });
                drop(all);
                // The first event says how things are, once the subscriber has its answer.
                let (subscribers, library, first) = (self.clone(), library.clone(), id.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let version = library.version().await;
                    subscribers.tell(version, |s| s.id == first).await;
                });
                subscribed(&id, lasts)
            }
            ("UNSUBSCRIBE", Some(sid)) => {
                let mut all = self.all();
                let before = all.len();
                all.retain(|s| !s.is(sid, topic, peer));
                if all.len() == before {
                    StatusCode::PRECONDITION_FAILED.into_response()
                } else {
                    StatusCode::OK.into_response()
                }
            }
            ("UNSUBSCRIBE", None) => StatusCode::PRECONDITION_FAILED.into_response(),
            _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
        }
    }

    /// Tell those that `to` picks how things are.
    async fn tell(&self, version: u32, to: impl Fn(&Subscriber) -> bool) {
        let picked: Vec<Subscriber> = {
            let mut all = self.all();
            all.iter_mut()
                .filter(|s| to(s))
                .map(|s| {
                    let now = s.clone();
                    // After the largest number comes 1: 0 is only the first event.
                    s.next = s.next.checked_add(1).unwrap_or(1);
                    s.told = Some(version);
                    now
                })
                .collect()
        };
        for s in picked {
            let told = tokio::time::timeout(TELL_WITHIN, s.tell(self.own, version)).await;
            let reached = matches!(told, Ok(Ok(())));
            let mut all = self.all();
            if let Some(now) = all.iter_mut().find(|n| n.id == s.id) {
                now.missed = if reached { 0 } else { now.missed + 1 };
            }
            all.retain(|s| s.missed < MOST_MISSED);
        }
    }
}

impl Subscriber {
    fn is(&self, sid: &str, topic: Topic, peer: IpAddr) -> bool {
        self.id == sid && self.topic == topic && self.ip == peer
    }

    async fn tell(&self, own: Ipv4Addr, version: u32) -> std::io::Result<()> {
        let version = version.to_string();
        let sources = media::source_protocols();
        let body = event::properties(&match self.topic {
            Topic::Content => vec![("SystemUpdateID", version.as_str())],
            Topic::Connections => vec![
                ("SourceProtocolInfo", sources.as_str()),
                ("SinkProtocolInfo", ""),
                ("CurrentConnectionIDs", "0"),
            ],
        });
        let to = SocketAddr::new(self.ip, self.at.port_or_known_default().unwrap_or(80));
        // What `Url` gives has no spaces or line breaks.
        let path = &self.at[url::Position::BeforePath..url::Position::AfterQuery];
        let request = format!(
            "NOTIFY {path} HTTP/1.1\r\nHOST: {to}\r\nCONTENT-TYPE: text/xml; charset=\"utf-8\"\r\n\
             NT: upnp:event\r\nNTS: upnp:propchange\r\nSID: {}\r\nSEQ: {}\r\n\
             CONTENT-LENGTH: {}\r\nCONNECTION: close\r\n\r\n{body}",
            self.id,
            self.next,
            body.len()
        );
        // From the address it subscribed at: with several networks, the way there may depend on it.
        let from = TcpSocket::new_v4()?;
        from.bind(SocketAddr::from((own, 0)))?;
        let mut stream = from.connect(to).await?;
        stream.write_all(request.as_bytes()).await?;
        // It answers something; what doesn't matter.
        let mut answer = [0; 64];
        stream.read(&mut answer).await.map(|_| ())
    }
}

/// The first address in a `CALLBACK` header that is the subscriber's own.
fn own_address(header: &str, peer: IpAddr) -> Option<Url> {
    event::callbacks(header).take(8).find_map(|url| {
        let url = Url::parse(url).ok()?;
        let ip = match url.host()? {
            url::Host::Ipv4(ip) => IpAddr::V4(ip),
            url::Host::Ipv6(_) | url::Host::Domain(_) => return None,
        };
        (url.scheme() == "http" && ip == peer && url.as_str().len() <= 1024).then_some(url)
    })
}

fn subscribed(id: &str, lasts: Duration) -> Response {
    let value = |s: String| HeaderValue::try_from(s).expect("plain ASCII");
    let mut r = StatusCode::OK.into_response();
    r.headers_mut().insert("sid", value(id.to_owned()));
    r.headers_mut()
        .insert("timeout", value(format!("Second-{}", lasts.as_secs())));
    r
}

fn new_id() -> String {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).expect("the system has random numbers");
    let hex = format!("{:032x}", u128::from_be_bytes(random));
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    format!("uuid:{}", parts.join("-"))
}

/// Look now and then whether the media changed, while someone wants to know.
pub(super) async fn follow(subscribers: Subscribers, library: impl Library) {
    loop {
        tokio::time::sleep(LOOK_EVERY).await;
        if !subscribers.all().iter().any(|s| s.topic == Topic::Content) {
            continue;
        }
        let now = library.version().await;
        let news = |s: &Subscriber| {
            s.topic == Topic::Content && s.told.is_some_and(|before| before != now)
        };
        subscribers.tell(now, news).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_own_address_is_told() {
        let peer = "192.168.1.5".parse().unwrap();
        let ok = |h: &str| own_address(h, peer).map(|u| u.to_string());
        assert_eq!(
            ok("<http://192.168.1.9:80/a><http://192.168.1.5:49152/b?c>").as_deref(),
            Some("http://192.168.1.5:49152/b?c")
        );
        for bad in [
            "",
            "<http://192.168.1.9:1/>",
            "<https://192.168.1.5/>",
            "<http://tv.example/>",
            "<ftp://192.168.1.5/>",
            "http://192.168.1.5/",
        ] {
            assert_eq!(ok(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_id() {
        assert_eq!(new_id().len(), 41);
        assert_ne!(new_id(), new_id());
    }
}
