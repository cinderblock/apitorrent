//! Announcing to HTTP trackers on I2P, over streams the caller opens.
//!
//! The requests are as the I2P project describes them (<https://i2p.net/en/docs/applications/bittorrent/>):
//! our destination in place of an IP address, a port that means nothing, and peers named by the
//! hashes of their destinations. Nothing here can open a connection to anywhere else, and
//! nothing is asked of DNS.

use std::future::Future;
use std::io;
use std::time::Duration;

use apitorrent_i2p::sam::To;
use apitorrent_i2p::{DestHash, Destination};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use percent_encoding::percent_decode_str;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::bound::basic;
use crate::error::TrackerError;
use crate::http;
use crate::types::{AnnounceRequest, AnnounceResponse};

/// What every browser behind I2P's own HTTP proxy calls itself.
const USER_AGENT: &str = "MYOB/6.66 (AN/ON)";
/// Trackers want one, and ignore it.
const PORT: u16 = 6881;
/// For the answer, once connected. A round trip takes seconds.
const TIMEOUT: Duration = Duration::from_mins(2);
const MAX_RESPONSE: usize = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;

/// A successful announce over I2P.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct I2pAnnounce {
    /// Everything but the peers.
    pub response: AnnounceResponse,
    pub peers: Vec<DestHash>,
}

/// Announce to the tracker at `url`, as the destination `us`. `connect` opens a stream to it.
pub async fn announce<S, C>(
    url: &str,
    req: &AnnounceRequest,
    us: &Destination,
    connect: impl Fn(To) -> C + Sync,
) -> Result<I2pAnnounce, TrackerError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    C: Future<Output = io::Result<S>>,
{
    let mut url = http::announce_url(
        url,
        &AnnounceRequest {
            port: PORT,
            ..req.clone()
        },
    );
    url.push_str("&ip=");
    url.push_str(&us.to_base64());
    url.push_str(".i2p");
    for _ in 0..=MAX_REDIRECTS {
        let at = Place::of(&url)?;
        let stream = connect(at.to.clone()).await.map_err(network)?;
        let (status, location, body) = tokio::time::timeout(TIMEOUT, get(stream, &at))
            .await
            .map_err(|_| TrackerError::Timeout)??;
        if status.is_redirection()
            && let Some(location) = location
        {
            url = at.follow(&location)?;
            continue;
        }
        return crate::client::interpret(status, &body, http::parse_i2p_announce);
    }
    Err(TrackerError::network("too many redirects"))
}

fn network(e: io::Error) -> TrackerError {
    if e.kind() == io::ErrorKind::TimedOut {
        TrackerError::Timeout
    } else {
        TrackerError::network(e)
    }
}

/// A URL on I2P, taken apart. Not with the `url` crate, which writes host names in small
/// letters: a whole destination can be one, and its letters matter.
struct Place<'a> {
    /// The host, and the port if there is one.
    authority: &'a str,
    /// The user name and password in front of it.
    login: Option<&'a str>,
    to: To,
    /// The path and query.
    path: String,
}

impl<'a> Place<'a> {
    fn of(url: &'a str) -> Result<Self, TrackerError> {
        let invalid = |why: &str| TrackerError::InvalidUrl(why.to_owned());
        let (scheme, rest) = url
            .split_once("://")
            .ok_or_else(|| invalid("no scheme in it"))?;
        if !scheme.eq_ignore_ascii_case("http") {
            return Err(TrackerError::UnsupportedOverI2p(scheme.to_owned()));
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let (login, authority) = match authority.rsplit_once('@') {
            Some((login, authority)) => (Some(login), authority),
            None => (None, authority),
        };
        let host = authority
            .split_once(':')
            .map_or(authority, |(host, _)| host);
        let to = To::name(host).map_err(|_| invalid("not an I2P address"))?;
        let path = path.split('#').next().unwrap_or_default();
        Ok(Self {
            authority,
            login,
            to,
            path: if path.starts_with('/') {
                path.to_owned()
            } else {
                format!("/{path}")
            },
        })
    }

    /// Where a redirect leads: on I2P, or nowhere.
    fn follow(&self, location: &str) -> Result<String, TrackerError> {
        let url = if location.starts_with('/') && !location.starts_with("//") {
            format!("http://{}{location}", self.authority)
        } else {
            location.to_owned()
        };
        match Place::of(&url) {
            Ok(_) => Ok(url),
            Err(_) => Err(TrackerError::network(
                "it redirects to somewhere outside I2P",
            )),
        }
    }
}

type Answer = (StatusCode, Option<String>, Vec<u8>);

async fn get<S>(stream: S, at: &Place<'_>) -> Result<Answer, TrackerError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut request = Request::get(&at.path)
        .header(header::HOST, at.authority)
        .header(header::USER_AGENT, USER_AGENT)
        .header(header::CONNECTION, "close");
    if let Some(login) = at.login {
        let (name, password) = login.split_once(':').unwrap_or((login, ""));
        let plain = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
        let login = basic(&plain(name), &plain(password)).map_err(TrackerError::network)?;
        request = request.header(header::AUTHORIZATION, login);
    }
    let request = request
        .body(Empty::<Bytes>::new())
        .map_err(|e| TrackerError::InvalidUrl(e.to_string()))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(TrackerError::network)?;
    let answer = async move {
        let response = sender
            .send_request(request)
            .await
            .map_err(TrackerError::network)?;
        read(response).await
    };
    tokio::pin!(answer, connection);
    let mut open = true;
    loop {
        tokio::select! {
            done = &mut answer => return done,
            // What it received is still to be read.
            _ = &mut connection, if open => open = false,
        }
    }
}

async fn read(response: Response<Incoming>) -> Result<Answer, TrackerError> {
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|l| l.to_str().ok())
        .map(str::to_owned);
    let body = Limited::new(response.into_body(), MAX_RESPONSE)
        .collect()
        .await
        .map_err(|e| {
            if e.is::<http_body_util::LengthLimitError>() {
                TrackerError::ResponseTooLarge {
                    limit: MAX_RESPONSE,
                }
            } else {
                TrackerError::Network(e)
            }
        })?;
    Ok((status, location, body.to_bytes().to_vec()))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use apitorrent_metainfo::Sha1Hash;
    use apitorrent_wire::PeerId;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

    use super::*;
    use crate::types::AnnounceEvent;

    fn us() -> Destination {
        Destination::from_prefix(&[0; 387]).unwrap()
    }

    fn request() -> AnnounceRequest {
        AnnounceRequest {
            info_hash: Sha1Hash([1; 20]),
            peer_id: PeerId([2; 20]),
            port: 51413,
            uploaded: 0,
            downloaded: 0,
            left: 5,
            event: AnnounceEvent::Started,
            num_want: Some(50),
            key: 7,
            tracker_id: None,
        }
    }

    /// Announce to a tracker that gives these answers in turn. Returns what it was asked too.
    async fn ask(
        url: &str,
        answers: &[&[u8]],
    ) -> (Result<I2pAnnounce, TrackerError>, Vec<(To, String)>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let answers = Mutex::new(
            answers
                .iter()
                .map(|a| a.to_vec())
                .collect::<Vec<_>>()
                .into_iter(),
        );
        let connect = |to: To| {
            let (ours, mut theirs): (DuplexStream, _) = tokio::io::duplex(4096);
            let (asked, answer) = (asked.clone(), answers.lock().unwrap().next().unwrap());
            tokio::spawn(async move {
                let mut got = Vec::new();
                while !got.ends_with(b"\r\n\r\n") {
                    got.push(theirs.read_u8().await.unwrap());
                }
                let got = String::from_utf8(got).unwrap();
                asked.lock().unwrap().push((to, got));
                theirs.write_all(&answer).await.unwrap();
            });
            std::future::ready(Ok(ours))
        };
        let result = announce(url, &request(), &us(), connect).await;
        let asked = asked.lock().unwrap().clone();
        (result, asked)
    }

    fn ok(body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
        out.push_str("");
        [out.as_bytes(), body].concat()
    }

    #[tokio::test]
    async fn the_request_says_who_we_are_on_i2p_and_nothing_else() {
        let mut body = b"d8:intervali1800e5:peers64:".to_vec();
        body.extend([[3; 32], [4; 32]].concat());
        body.push(b'e');
        let (result, asked) = ask("http://Tracker.i2p/a", &[&ok(&body)]).await;
        let peers = result.unwrap().peers;
        assert_eq!(peers, [DestHash([3; 32]), DestHash([4; 32])]);
        let (to, text) = &asked[0];
        assert_eq!(*to, To::Name("tracker.i2p".to_owned()));
        assert!(text.starts_with("GET /a?info_hash="), "{text}");
        assert!(
            text.contains(&format!("&ip={}.i2p ", us().to_base64())),
            "{text}"
        );
        assert!(text.contains("&port=6881&"), "{text}");
        assert!(
            text.contains("\r\nuser-agent: MYOB/6.66 (AN/ON)\r\n"),
            "{text}"
        );
        assert!(!text.to_lowercase().contains("apitorrent") && !text.contains("51413"));
        // The host, the user agent, and the connection's end.
        assert_eq!(text.lines().count(), 5, "{text}");
    }

    #[tokio::test]
    async fn a_login_in_the_address_is_used_and_does_not_hide_the_host() {
        let good = ok(b"d8:intervali60ee");
        let (result, asked) = ask("http://me:a%40b@t.i2p:80/a", &[&good]).await;
        result.unwrap();
        let (to, text) = &asked[0];
        assert_eq!(*to, To::Name("t.i2p".to_owned()));
        assert!(text.contains("\r\nhost: t.i2p:80\r\n"), "{text}");
        // `me:a@b`.
        assert!(
            text.contains("\r\nauthorization: Basic bWU6YUBi\r\n"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn redirects_stay_on_i2p() {
        let moved = |to: &str| {
            format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n")
                .into_bytes()
        };
        let good = ok(b"d8:intervali60ee");
        let (result, asked) = ask(
            "http://a.i2p/announce",
            &[&moved("/b"), &moved("http://c.i2p/d"), &good],
        )
        .await;
        assert_eq!(result.unwrap().peers, []);
        assert!(asked[1].1.starts_with("GET /b "));
        assert_eq!(asked[2].0, To::Name("c.i2p".to_owned()));
        for out in ["http://example.com/", "https://a.i2p/", "//example.com/x"] {
            let (result, asked) = ask("http://a.i2p/announce", &[&moved(out)]).await;
            assert!(result.is_err(), "{out}");
            assert_eq!(asked.len(), 1, "{out}");
        }
    }

    #[tokio::test]
    async fn other_addresses_are_refused_before_anything_is_opened() {
        for url in [
            "http://example.com/announce",
            "http://a.i2p@example.com/announce",
            "http://example.com:80/x.i2p",
            "https://a.i2p/announce",
            "udp://a.i2p:6969",
            "a.i2p",
        ] {
            let (result, asked) = ask(url, &[]).await;
            assert!(result.is_err() && asked.is_empty(), "{url}");
        }
    }

    #[test]
    fn a_whole_destination_can_be_the_host() {
        let us = us();
        let url = format!("http://{}.i2p/announce.php", us.to_base64());
        assert_eq!(Place::of(&url).unwrap().to, To::Hash(us.hash()));
    }
}
