use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use apitorrent_metainfo::Sha1Hash;
use apitorrent_netif::Net;
use apitorrent_proxy::{Proxy, Target, UdpAssociation};
use reqwest::StatusCode;
use tokio::net::UdpSocket;
use tokio::time::Instant;
use url::{Host, Url};

use crate::error::TrackerError;
use crate::http;
use crate::strict::{Http, Rules, Strict};
use crate::types::{AnnounceRequest, AnnounceResponse, ScrapeResponse};
use crate::udp::{self, ConnectionCache, PeerFamily, RetryPolicy};

/// Settings for a [`TrackerClient`].
///
/// There are deliberately no TLS settings: HTTPS trackers are always verified against the
/// OS trust store (see the `tls` module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerConfig {
    /// The whole HTTP request, from connecting to the last byte of the body.
    pub http_timeout: Duration,
    /// TCP and TLS connection set-up for HTTP, and DNS resolution for UDP.
    pub connect_timeout: Duration,
    /// The largest HTTP response body accepted. A response with a real peer list is a few
    /// kilobytes.
    pub max_response_size: usize,
    /// Redirects followed per HTTP request. A redirect from HTTPS to plain HTTP is always
    /// refused.
    pub max_redirects: usize,
    pub user_agent: String,
    /// UDP retransmission, applied to each step (connect, then announce or scrape).
    pub udp_retry: RetryPolicy,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            http_timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            max_response_size: 2 * 1024 * 1024,
            max_redirects: 5,
            user_agent: concat!("apitorrent/", env!("CARGO_PKG_VERSION")).into(),
            udp_retry: RetryPolicy::default(),
        }
    }
}

/// A client for HTTP, HTTPS and UDP trackers.
///
/// Cloning is cheap and clones share the HTTP connection pool and the UDP connection-id
/// cache, so one client should serve the whole session.
#[derive(Debug, Clone)]
pub struct TrackerClient {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    /// Rebuilt when the proxy changes; requests in flight keep the client they started
    /// with.
    http: RwLock<Http>,
    net: Net,
    config: TrackerConfig,
    /// The connection ids, and the network generation they were given in: they belong to
    /// the address we had then.
    connections: Mutex<(u64, ConnectionCache)>,
    /// Where tracker connections go: straight to the tracker, or through this proxy.
    proxy: RwLock<Option<Arc<Proxy>>>,
    /// Trackers already warned about sending bytes after their response.
    trailing_warned: Mutex<HashSet<String>>,
}

enum Scheme {
    Http,
    Udp,
}

fn parse_url(url: &str) -> Result<(Url, Scheme), TrackerError> {
    let parsed = Url::parse(url).map_err(|e| TrackerError::InvalidUrl(e.to_string()))?;
    let scheme = match parsed.scheme() {
        "http" | "https" => Scheme::Http,
        "udp" => Scheme::Udp,
        other => return Err(TrackerError::UnsupportedScheme(other.into())),
    };
    if parsed.host_str().is_some_and(apitorrent_netif::is_i2p_host) {
        return Err(TrackerError::OnlyOverI2p);
    }
    Ok((parsed, scheme))
}

/// The tracker HTTP client, direct or through `proxy`.
fn build_http(
    config: &TrackerConfig,
    net: Net,
    proxy: Option<Proxy>,
) -> Result<Http, TrackerError> {
    let strict = Strict {
        user_agent: &config.user_agent,
        timeout: config.http_timeout,
        connect_timeout: config.connect_timeout,
    };
    let rules = Rules {
        proxy,
        redirects: Some(config.max_redirects),
        // A tracker that closes an idle connection as we reuse it fails the announce ("error
        // sending request"). libtorrent doesn't reuse them either (it sends `Connection:
        // close`), and announces are minutes apart, so this costs a handshake nobody would
        // have saved.
        keep_alive: false,
        ..Rules::default()
    };
    Http::with_rules(net, strict, rules)
}

impl TrackerClient {
    /// A client with the default [`TrackerConfig`].
    pub fn new() -> Result<Self, TrackerError> {
        Self::with_config(TrackerConfig::default())
    }

    pub fn with_config(config: TrackerConfig) -> Result<Self, TrackerError> {
        Self::on(Net::unbound(), config)
    }

    /// A client whose requests go where `net` says: through the network interface it is
    /// bound to, or nowhere while that is down.
    pub fn on(net: Net, config: TrackerConfig) -> Result<Self, TrackerError> {
        let http = build_http(&config, net.clone(), None)?;
        Ok(Self {
            inner: Arc::new(Inner {
                http: RwLock::new(http),
                net,
                config,
                connections: Mutex::new((0, ConnectionCache::default())),
                proxy: RwLock::new(None),
                trailing_warned: Mutex::new(HashSet::new()),
            }),
        })
    }

    pub fn config(&self) -> &TrackerConfig {
        &self.inner.config
    }

    /// Send every tracker request through `proxy` from now on, or straight to the tracker
    /// with `None`. HTTP(S) trackers go through any kind of proxy; UDP trackers only
    /// through SOCKS5 (a UDP association). Through an HTTP or SOCKS4 proxy, UDP trackers
    /// fail with [`TrackerError::UdpNotProxied`] rather than going around the proxy.
    pub fn set_proxy(&self, proxy: Option<Proxy>) -> Result<(), TrackerError> {
        let http = build_http(&self.inner.config, self.inner.net.clone(), proxy.clone())?;
        *self
            .inner
            .http
            .write()
            .unwrap_or_else(PoisonError::into_inner) = http;
        *self
            .inner
            .proxy
            .write()
            .unwrap_or_else(PoisonError::into_inner) = proxy.map(Arc::new);
        Ok(())
    }

    fn proxy(&self) -> Option<Arc<Proxy>> {
        self.inner
            .proxy
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Announce to the tracker at `url` (`http://`, `https://` or `udp://`).
    pub async fn announce(
        &self,
        url: &str,
        req: &AnnounceRequest,
    ) -> Result<AnnounceResponse, TrackerError> {
        let (parsed, scheme) = parse_url(url)?;
        let result = match scheme {
            Scheme::Http => {
                let (status, body) = self.http_get(&http::announce_url(url, req)).await?;
                self.note_trailing(&parsed, &body);
                interpret(status, &body, http::parse_announce)
            }
            Scheme::Udp => {
                self.udp_request(
                    &parsed,
                    |conn, tx| udp::encode_announce(conn, tx, req).to_vec(),
                    udp::decode_announce,
                )
                .await
            }
        };
        tracing::debug!(
            tracker = parsed.host_str().unwrap_or(""),
            ok = result.is_ok(),
            "announce"
        );
        result
    }

    /// Log the bytes a tracker sent after its response, which the parser ignores: a warning
    /// the first time for each tracker, then at debug level.
    fn note_trailing(&self, url: &Url, body: &[u8]) {
        const SHOWN: usize = 64;
        let Some(rest) = http::trailing_bytes(body) else {
            return;
        };
        let tracker = url.host_str().unwrap_or("");
        let shown = rest[..rest.len().min(SHOWN)].escape_ascii().to_string();
        let first = self
            .inner
            .trailing_warned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(tracker.to_owned());
        if first {
            tracing::warn!(
                tracker,
                len = rest.len(),
                bytes = %shown,
                "tracker sent data after its response; ignoring it"
            );
        } else {
            tracing::debug!(tracker, len = rest.len(), bytes = %shown, "tracker trailing data");
        }
    }

    /// Scrape swarm statistics for up to [`crate::MAX_SCRAPE_HASHES`] torrents.
    pub async fn scrape(
        &self,
        url: &str,
        hashes: &[Sha1Hash],
    ) -> Result<ScrapeResponse, TrackerError> {
        http::check_scrape_hashes(hashes)?;
        let (parsed, scheme) = parse_url(url)?;
        match scheme {
            Scheme::Http => {
                let (status, body) = self.http_get(&http::scrape_url(url, hashes)?).await?;
                self.note_trailing(&parsed, &body);
                interpret(status, &body, |b| http::parse_scrape(b, hashes))
            }
            Scheme::Udp => {
                self.udp_request(
                    &parsed,
                    |conn, tx| udp::encode_scrape(conn, tx, hashes).expect("hashes checked"),
                    |buf, tx, _| udp::decode_scrape(buf, tx, hashes),
                )
                .await
            }
        }
    }

    /// GET `url` and read the body, up to the size limit.
    async fn http_get(&self, url: &str) -> Result<(StatusCode, Vec<u8>), TrackerError> {
        let limit = self.inner.config.max_response_size;
        let http = self
            .inner
            .http
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        http.run(|http| async move {
            let mut resp = http.get(url).await?;
            let status = resp.status();
            if resp
                .content_length()
                .is_some_and(|len| len > u64::try_from(limit).unwrap_or(u64::MAX))
            {
                return Err(TrackerError::ResponseTooLarge { limit });
            }
            let mut body = Vec::new();
            while let Some(chunk) = resp.chunk().await? {
                if body.len() + chunk.len() > limit {
                    return Err(TrackerError::ResponseTooLarge { limit });
                }
                body.extend_from_slice(&chunk);
            }
            Ok((status, body))
        })
        .await?
    }

    /// One UDP tracker request: straight to the tracker, or through the proxy when there
    /// is one.
    async fn udp_request<T>(
        &self,
        url: &Url,
        encode: impl Fn(u64, u32) -> Vec<u8>,
        decode: impl Fn(&[u8], u32, PeerFamily) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        let request = async {
            if let Some(proxy) = self.proxy() {
                return self.udp_proxied(&proxy, url, encode, decode).await;
            }
            let addr = self.resolve_udp(url).await?;
            self.udp_exchange(addr, encode, decode).await
        };
        self.inner
            .net
            .hold(request)
            .await
            .map_err(TrackerError::network)?
    }

    /// A UDP tracker request through a SOCKS5 UDP association, with a fresh connection id
    /// each time: the tracker's address may be a name only the proxy resolves, so there
    /// is no address to cache the id under.
    async fn udp_proxied<T>(
        &self,
        proxy: &Proxy,
        url: &Url,
        encode: impl Fn(u64, u32) -> Vec<u8>,
        decode: impl Fn(&[u8], u32, PeerFamily) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        if !proxy.kind.carries_udp() {
            return Err(TrackerError::UdpNotProxied);
        }
        let port = url
            .port()
            .ok_or_else(|| TrackerError::InvalidUrl("a UDP tracker URL needs a port".into()))?;
        let target = match url.host() {
            Some(Host::Ipv4(ip)) => Target::Addr(SocketAddr::new(ip.into(), port)),
            Some(Host::Ipv6(ip)) => Target::Addr(SocketAddr::new(ip.into(), port)),
            Some(Host::Domain(name)) if !name.is_empty() => Target::Name(name.to_owned(), port),
            _ => return Err(TrackerError::InvalidUrl("missing host".into())),
        };
        let association = tokio::time::timeout(
            self.inner.config.connect_timeout,
            proxy.udp_associate(&self.inner.net),
        )
        .await
        .map_err(|_| TrackerError::Timeout)?
        .map_err(TrackerError::network)?;
        let path = UdpPath::Proxied(&association, &target);
        let mut buf = vec![0u8; udp::MAX_DATAGRAM];
        let tx = rand::random::<u32>();
        let connection_id = self
            .transact(&path, &udp::encode_connect(tx), tx, &mut buf, |b, _| {
                udp::decode_connect(b, tx)
            })
            .await?;
        let tx = rand::random::<u32>();
        let packet = encode(connection_id, tx);
        self.transact(&path, &packet, tx, &mut buf, |b, family| {
            decode(b, tx, family)
        })
        .await
    }

    async fn resolve_udp(&self, url: &Url) -> Result<SocketAddr, TrackerError> {
        let port = url
            .port()
            .ok_or_else(|| TrackerError::InvalidUrl("a UDP tracker URL needs a port".into()))?;
        match url.host() {
            Some(Host::Ipv4(ip)) => Ok(SocketAddr::new(ip.into(), port)),
            Some(Host::Ipv6(ip)) => Ok(SocketAddr::new(ip.into(), port)),
            // `udp` is not a "special" URL scheme, so IPv4 literals arrive as domains;
            // `resolve` parses them without a DNS query.
            Some(Host::Domain(name)) if !name.is_empty() => {
                let lookup = self.inner.net.resolve(name, port);
                let addrs = tokio::time::timeout(self.inner.config.connect_timeout, lookup)
                    .await
                    .map_err(|_| TrackerError::Timeout)?
                    .map_err(TrackerError::network)?;
                addrs
                    .into_iter()
                    .next()
                    .ok_or_else(|| TrackerError::network(format!("{name} has no address")))
            }
            _ => Err(TrackerError::InvalidUrl("missing host".into())),
        }
    }

    fn cached_connection(&self, addr: &SocketAddr) -> Option<u64> {
        self.connections().1.get(addr, Instant::now().into_std())
    }

    fn connections(&self) -> std::sync::MutexGuard<'_, (u64, ConnectionCache)> {
        let mut held = self
            .inner
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let now = self.inner.net.generation();
        if held.0 != now {
            *held = (now, ConnectionCache::default());
        }
        held
    }

    /// Connect (or reuse the cached connection id for `addr`), then send one request.
    async fn udp_exchange<T>(
        &self,
        addr: SocketAddr,
        encode: impl Fn(u64, u32) -> Vec<u8>,
        decode: impl Fn(&[u8], u32, PeerFamily) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        let socket = self
            .inner
            .net
            .udp(addr.is_ipv6())
            .map_err(TrackerError::network)?;
        // A connected socket only receives datagrams from the tracker's address.
        socket.connect(addr).await.map_err(TrackerError::network)?;
        let path = UdpPath::Direct(&socket, PeerFamily::of(&addr));
        let mut buf = vec![0u8; udp::MAX_DATAGRAM];

        let mut used_cached = self.cached_connection(&addr);
        loop {
            let connection_id = if let Some(id) = used_cached {
                id
            } else {
                let tx = rand::random::<u32>();
                let id = self
                    .transact(&path, &udp::encode_connect(tx), tx, &mut buf, |b, _| {
                        udp::decode_connect(b, tx)
                    })
                    .await?;
                self.connections()
                    .1
                    .insert(addr, id, Instant::now().into_std());
                id
            };

            let tx = rand::random::<u32>();
            let packet = encode(connection_id, tx);
            match self
                .transact(&path, &packet, tx, &mut buf, |b, family| {
                    decode(b, tx, family)
                })
                .await
            {
                Ok(v) => return Ok(v),
                Err(e @ (TrackerError::Failure(_) | TrackerError::Timeout)) => {
                    // The tracker may have restarted and forgotten our connection id; many
                    // report that as an error packet. Retry once with a fresh one.
                    self.connections().1.remove(&addr);
                    if used_cached.take().is_some() && matches!(e, TrackerError::Failure(_)) {
                        continue;
                    }
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Send `packet` and wait for the response with transaction id `tx`, retransmitting on
    /// the configured schedule. The same transaction id is kept across retransmissions, so
    /// a late answer to an earlier copy still counts. `decode` gets the family of the
    /// address the answer came from, which says how its peers are encoded.
    async fn transact<T>(
        &self,
        path: &UdpPath<'_>,
        packet: &[u8],
        tx: u32,
        buf: &mut [u8],
        decode: impl Fn(&[u8], PeerFamily) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        let policy = self.inner.config.udp_retry;
        for attempt in 0..policy.attempts.max(1) {
            path.send(packet).await.map_err(TrackerError::network)?;
            let deadline = Instant::now() + policy.timeout(attempt);
            loop {
                let Ok(received) = tokio::time::timeout_at(deadline, path.recv(buf)).await else {
                    break;
                };
                let (n, family) = received.map_err(TrackerError::network)?;
                let datagram = &buf[..n];
                match udp::response_header(datagram) {
                    Some((_, got)) if got == tx => return decode(datagram, family),
                    // Not an answer to this request: stale, or forged.
                    _ => {}
                }
            }
        }
        Err(TrackerError::Timeout)
    }
}

/// Where UDP tracker datagrams go: a socket connected to the tracker, or a SOCKS5 UDP
/// association with the tracker's address.
enum UdpPath<'a> {
    Direct(&'a UdpSocket, PeerFamily),
    Proxied(&'a UdpAssociation, &'a Target),
}

impl UdpPath<'_> {
    async fn send(&self, packet: &[u8]) -> std::io::Result<()> {
        match self {
            UdpPath::Direct(socket, _) => socket.send(packet).await.map(drop),
            UdpPath::Proxied(association, target) => association.send_to(packet, target).await,
        }
    }

    /// The next datagram's length, and the family of the address it came from.
    async fn recv(&self, buf: &mut [u8]) -> std::io::Result<(usize, PeerFamily)> {
        match self {
            UdpPath::Direct(socket, family) => Ok((socket.recv(buf).await?, *family)),
            UdpPath::Proxied(association, _) => loop {
                // The relay names the sender; a name (which no relay sends back) can't
                // say how peers are encoded, so such a datagram is skipped.
                if let (n, Target::Addr(from)) = association.recv_from(buf).await? {
                    return Ok((n, PeerFamily::of(&from)));
                }
            },
        }
    }
}

/// Turn an HTTP status and body into a result. Trackers often send a bencoded
/// `failure reason` with an error status; that is more useful than the status alone.
pub(crate) fn interpret<T>(
    status: StatusCode,
    body: &[u8],
    parse: impl Fn(&[u8]) -> Result<T, TrackerError>,
) -> Result<T, TrackerError> {
    match parse(body) {
        Ok(v) if status.is_success() => Ok(v),
        Err(e) if status.is_success() || e.is_tracker_failure() => Err(e),
        _ => Err(TrackerError::HttpStatus(status.as_u16())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_schemes() {
        assert!(matches!(
            parse_url("wss://t.example/announce"),
            Err(TrackerError::UnsupportedScheme(s)) if s == "wss"
        ));
        for url in ["http://a.i2p/announce", "https://A.I2P.", "udp://a.i2p:80"] {
            assert!(
                matches!(parse_url(url), Err(TrackerError::OnlyOverI2p)),
                "{url}"
            );
        }
        assert!(matches!(
            parse_url("not a url"),
            Err(TrackerError::InvalidUrl(_))
        ));
        assert!(parse_url("udp://t.example:80").is_ok());
        assert!(parse_url("HTTPS://t.example/announce").is_ok());
    }

    #[test]
    fn interprets_status() {
        let ok = |b: &[u8]| http::parse_announce(b);
        let fail = b"d14:failure reason4:nopee";
        assert!(matches!(
            interpret(StatusCode::FORBIDDEN, fail, ok),
            Err(TrackerError::Failure(_))
        ));
        assert!(matches!(
            interpret(StatusCode::BAD_GATEWAY, b"<html>", ok),
            Err(TrackerError::HttpStatus(502))
        ));
        assert!(matches!(
            interpret(StatusCode::OK, b"<html>", ok),
            Err(TrackerError::Malformed(_))
        ));
        assert!(matches!(
            interpret(StatusCode::NOT_FOUND, b"d8:intervali1ee", ok),
            Err(TrackerError::HttpStatus(404))
        ));
    }

    #[test]
    fn client_builds_and_clones() {
        let client = TrackerClient::new().expect("client builds");
        let clone = client.clone();
        assert!(Arc::ptr_eq(&client.inner, &clone.inner));
        assert_eq!(client.config().max_response_size, 2 * 1024 * 1024);
    }
}
