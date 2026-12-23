//! Requests to URLs that someone else chose: a user of the web UI, or a plugin. They must
//! not become a way to reach this machine or its network.
//!
//! - Host names must resolve to public addresses; others are dropped ([`PublicOnly`]), so a
//!   name that points at the LAN (or comes to: DNS rebinding) leads nowhere.
//! - Redirects are followed by the caller, one hop at a time ([`next_hop`]), so each is
//!   checked like the first URL.
//! - Bodies are read up to a limit ([`read_capped`]).
//!
//! The plugin host's `fetch` is built from these parts, with its own rules about which
//! hosts a plugin may ask. [`PublicFetch`] is the plain download of a file: whole
//! ([`get`](PublicFetch::get)), or as it comes ([`open`](PublicFetch::open)).

use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_netif::{Net, is_public};
use apitorrent_proxy::Proxy;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::HeaderMap;
use reqwest::{Method, Request, Response};
use url::{Host, Url};

use crate::TrackerError;
use crate::strict::{Http, Rules, Strict};

/// How many redirects a [`PublicFetch`] follows.
const MAX_REDIRECTS: usize = 10;

/// Resolves names where requests go, keeping only public addresses (except for `localhost`,
/// which the caller allows or refuses before asking).
#[derive(Debug, Clone)]
pub struct PublicOnly {
    net: Net,
    /// Added to the error about a name without a public address.
    advice: &'static str,
    /// A name that may lead anywhere: the proxy's own, often on the network.
    proxy: Option<Arc<str>>,
}

impl PublicOnly {
    pub fn new(net: Net, advice: &'static str) -> Self {
        Self {
            net,
            advice,
            proxy: None,
        }
    }
}

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let Self { net, advice, proxy } = self.clone();
        Box::pin(async move {
            let found = net.resolve(&host, 0).await?;
            if proxy.is_some_and(|p| p.eq_ignore_ascii_case(&host)) {
                return Ok(Box::new(found.into_iter()) as Addrs);
            }
            let kept = keep_reachable(&host, found);
            if kept.is_empty() {
                return Err(
                    format!("{host} points only to local or private addresses{advice}").into(),
                );
            }
            Ok(Box::new(kept.into_iter()) as Addrs)
        })
    }
}

/// Resolves names, keeping only addresses on this machine or its network: for a service the
/// user pointed at by name, whose traffic must not go anywhere else.
#[derive(Debug, Clone)]
pub struct LocalOnly {
    net: Net,
}

impl LocalOnly {
    pub fn new(net: Net) -> Self {
        Self { net }
    }
}

impl Resolve for LocalOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        let net = self.net.clone();
        Box::pin(async move {
            let mut found = net.resolve(&host, 0).await?;
            found.retain(|a| !is_public(a.ip()));
            if found.is_empty() {
                return Err(format!("{host} has no address on this server's network").into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Of the addresses a name resolved to, those a request may go to: the public ones, or for
/// `localhost` this machine's own.
pub fn keep_reachable(host: &str, addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return addrs.into_iter().filter(|a| a.ip().is_loopback()).collect();
    }
    addrs.into_iter().filter(|a| is_public(a.ip())).collect()
}

/// Whether a host is, by itself, an address on this machine or its network.
pub fn is_local_host<S: AsRef<str>>(host: &Host<S>) -> bool {
    match host {
        Host::Ipv4(a) => !is_public((*a).into()),
        Host::Ipv6(a) => !is_public((*a).into()),
        Host::Domain(d) => {
            let d = d.as_ref().trim_end_matches('.');
            d == "localhost" || d.ends_with(".localhost")
        }
    }
}

/// Whether a host name is of a kind that only local networks use. A proxy that looks names
/// up itself doesn't say where they lead, so their form is all there is to go by.
pub fn is_local_name(name: &str) -> bool {
    let name = name.trim_end_matches('.');
    !name.contains('.')
        || [
            "local",
            "localdomain",
            "internal",
            "intranet",
            "lan",
            "home",
            "corp",
            "private",
            "home.arpa",
        ]
        .iter()
        .any(|s| name.strip_suffix(s).is_some_and(|rest| rest.ends_with('.')))
}

pub fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Where a redirect from `url` leads. Never from HTTPS to plain HTTP; the caller checks the
/// rest of the URL as it did the first. The error is worded for the user.
pub fn next_hop(url: &Url, location: &str) -> Result<Url, String> {
    let next = url
        .join(location)
        .map_err(|e| format!("bad redirect location: {e}"))?;
    if url.scheme() == "https" && next.scheme() == "http" {
        return Err("it redirects from HTTPS to unencrypted HTTP".to_owned());
    }
    Ok(next)
}

/// A response's whole body, unless it is over `max` bytes. The error is worded for the user.
pub async fn read_capped(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    let over = || format!("the download is over the limit of {max} bytes");
    if resp
        .content_length()
        .is_some_and(|n| usize::try_from(n).unwrap_or(usize::MAX) > max)
    {
        return Err(over());
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| describe(&e.without_url()))? {
        if out.len() + chunk.len() > max {
            return Err(over());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// reqwest's top-level message is vague ("error sending request"); the cause chain says
/// what happened (a certificate error, a refused connection, a resolver refusal).
pub fn describe(e: &dyn Error) -> String {
    let mut msg = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let s_text = s.to_string();
        if !msg.contains(&s_text) {
            msg.push_str(": ");
            msg.push_str(&s_text);
        }
        source = s.source();
    }
    msg
}

/// What a URL led to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    Body(Vec<u8>),
    /// It redirected to a magnet link, as some indexers' download links do.
    Magnet(String),
}

/// What a URL led to, before its body is read.
#[derive(Debug)]
pub enum Opened {
    /// The answer at the end of the redirects, whatever its status.
    Answer(Answer),
    /// It redirected to a magnet link.
    Magnet(String),
}

/// A server's answer, its body still to come.
#[derive(Debug)]
pub struct Answer {
    pub response: Response,
    /// Where it came from, after redirects.
    pub url: Url,
    /// The network it comes over: reading the body belongs in [`Line::hold`].
    pub line: Line,
}

/// The network that a connection was made over.
#[derive(Debug, Clone)]
pub struct Line {
    net: Net,
    generation: u64,
}

impl Line {
    /// Run `work`, unless the network changes first: then it is dropped, with the
    /// connections it holds. The error is worded for the user.
    pub async fn hold<F: Future>(&self, work: F) -> Result<F::Output, String> {
        self.net
            .hold_from(self.generation, work)
            .await
            .map_err(|e| e.to_string())
    }
}

/// Why a URL couldn't be opened. Worded for the user, without the URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// It may not be asked: trying again won't help.
    Refused(String),
    /// The network or the server failed.
    Failed(String),
}

impl OpenError {
    pub fn into_message(self) -> String {
        match self {
            Self::Refused(m) | Self::Failed(m) => m,
        }
    }
}

/// Downloads files from public addresses. Its errors are worded for the user and leave the
/// URL out, which may hold a passkey.
#[derive(Debug, Clone)]
pub struct PublicFetch {
    http: Http,
    /// The host name or address of the proxy, which may look names up itself.
    proxy: Option<Arc<str>>,
    timeout: Duration,
}

impl PublicFetch {
    /// Through `net`, and through `proxy` if there is one. `strict.timeout` is for a whole
    /// download, redirects included.
    pub fn new(net: Net, strict: Strict<'_>, proxy: Option<Proxy>) -> Result<Self, TrackerError> {
        let timeout = strict.timeout;
        let host: Option<Arc<str>> = proxy.as_ref().map(|p| p.host.as_str().into());
        let resolver = Arc::new(PublicOnly {
            proxy: host.clone(),
            ..PublicOnly::new(net.clone(), "")
        });
        let rules = Rules {
            proxy,
            redirects: None,
            names: Some(resolver),
            ..Rules::default()
        };
        let http = Http::with_rules(net, strict, rules)?;
        Ok(Self {
            http,
            proxy: host,
            timeout,
        })
    }

    /// Download what is at `url`, up to `max` bytes.
    pub async fn get(&self, url: &str, max: usize) -> Result<Fetched, String> {
        tokio::time::timeout(self.timeout, self.follow(url, max))
            .await
            .map_err(|_| {
                format!(
                    "the download took longer than {} seconds",
                    self.timeout.as_secs()
                )
            })?
    }

    async fn follow(&self, url: &str, max: usize) -> Result<Fetched, String> {
        let url = Url::parse(url.trim()).map_err(|e| format!("it isn't a URL: {e}"))?;
        let answer = match self.open(url, |_| HeaderMap::new()).await {
            Ok(Opened::Magnet(uri)) => return Ok(Fetched::Magnet(uri)),
            Ok(Opened::Answer(answer)) => answer,
            Err(e) => return Err(e.into_message()),
        };
        let status = answer.response.status();
        if !status.is_success() {
            return Err(format!("the website answered HTTP {status}"));
        }
        let body = read_capped(answer.response, max);
        answer.line.hold(body).await?.map(Fetched::Body)
    }

    /// Ask for `url` and follow its redirects, but leave the body for the caller to read.
    /// `headers` gives the headers for each URL on the way: what is meant for one server must
    /// not reach the next. [`Strict::timeout`] covers each request with its body.
    pub async fn open(
        &self,
        mut url: Url,
        headers: impl Fn(&Url) -> HeaderMap,
    ) -> Result<Opened, OpenError> {
        for _ in 0..=MAX_REDIRECTS {
            self.check(&url).map_err(OpenError::Refused)?;
            let (generation, client) = self
                .http
                .client()
                .map_err(|e| OpenError::Failed(e.to_string()))?;
            let line = Line {
                net: self.http.net().clone(),
                generation,
            };
            let mut request = Request::new(Method::GET, url.clone());
            *request.headers_mut() = headers(&url);
            let response = line
                .hold(client.send(request))
                .await
                .map_err(OpenError::Failed)?
                .map_err(|e| OpenError::Failed(describe(&e)))?;
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok());
            if is_redirect(response.status().as_u16())
                && let Some(location) = location
            {
                url = next_hop(&url, location).map_err(OpenError::Refused)?;
                if url.scheme() == "magnet" {
                    return Ok(Opened::Magnet(url.into()));
                }
                continue;
            }
            return Ok(Opened::Answer(Answer {
                response,
                url,
                line,
            }));
        }
        Err(OpenError::Refused("too many redirects".to_owned()))
    }

    /// Whether this URL may be asked, as the first one or after a redirect.
    fn check(&self, url: &Url) -> Result<(), String> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!(
                "only HTTP and HTTPS URLs work, not {}",
                url.scheme()
            ));
        }
        let host = url.host().ok_or("the URL has no host name")?;
        let local = is_local_host(&host)
            || self.proxy.as_ref().is_some_and(|proxy| {
                matches!(host, Host::Domain(name)
                    if is_local_name(name) || name.eq_ignore_ascii_case(proxy))
            });
        if local {
            return Err(format!(
                "{host} is an address on the server or its network; only public addresses \
                 are allowed"
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn resolver_keeps_only_reachable_addresses() {
        let addrs: Vec<SocketAddr> = ["127.0.0.1:0", "10.0.0.1:0", "93.184.215.14:0", "[::1]:0"]
            .iter()
            .map(|a| a.parse().unwrap())
            .collect();
        assert_eq!(
            keep_reachable("feeds.example.com", addrs.clone()),
            ["93.184.215.14:0".parse::<SocketAddr>().unwrap()]
        );
        assert_eq!(keep_reachable("localhost", addrs.clone()).len(), 2);
        assert_eq!(keep_reachable("app.localhost.", addrs).len(), 2);
        // A name that only resolves to the LAN yields nothing.
        assert!(keep_reachable("nas.example", vec!["192.168.1.2:0".parse().unwrap()]).is_empty());
    }

    #[tokio::test]
    async fn a_near_name_leads_nowhere_else() {
        let near = LocalOnly::new(Net::unbound());
        let found = near.resolve("localhost".parse().unwrap()).await.unwrap();
        assert!(found.into_iter().all(|a| a.ip().is_loopback()));
        let Err(e) = near.resolve("192.0.32.7".parse().unwrap()).await else {
            panic!("that is a public address");
        };
        assert!(
            e.to_string()
                .contains("no address on this server's network")
        );
    }

    #[test]
    fn local_names() {
        for name in ["nas", "nas.", "nas.local", "x.home.arpa", "a.b.internal"] {
            assert!(is_local_name(name), "{name}");
        }
        for name in ["example.com", "local.example", "mylan.org", "arpa.example."] {
            assert!(!is_local_name(name), "{name}");
        }
    }

    fn strict() -> Strict<'static> {
        Strict {
            user_agent: "test",
            timeout: Duration::from_secs(20),
            connect_timeout: Duration::from_secs(5),
        }
    }

    /// A proxy that answers plain HTTP requests itself: the only way to have a "public"
    /// server in a test.
    async fn proxied(answer: fn(&str) -> String) -> PublicFetch {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        head.push(s.read_u8().await?);
                    }
                    let head = String::from_utf8_lossy(&head);
                    let url = head.split(' ').nth(1).unwrap_or_default();
                    s.write_all(answer(url).as_bytes()).await
                });
            }
        });
        let proxy = Proxy {
            kind: apitorrent_proxy::ProxyKind::Http,
            host: addr.ip().to_string(),
            port: addr.port(),
            credentials: None,
            remote_dns: true,
        };
        PublicFetch::new(Net::unbound(), strict(), Some(proxy)).unwrap()
    }

    fn redirect(to: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    fn ok(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn local_addresses_are_refused() {
        let direct = PublicFetch::new(Net::unbound(), strict(), None).unwrap();
        for url in [
            "http://127.0.0.1:8080/a.torrent",
            "http://localhost/a",
            "http://[::1]/a",
            "http://192.168.1.1/a",
            "http://169.254.169.254/latest/meta-data",
            "http://0x7f.1/a",
            "http://2130706433/a",
        ] {
            let e = direct.get(url, 1000).await.unwrap_err();
            assert!(e.contains("only public addresses"), "{url}: {e}");
        }
        for url in ["ftp://example.com/a", "file:///etc/passwd"] {
            let e = direct.get(url, 1000).await.unwrap_err();
            assert!(e.contains("only HTTP and HTTPS"), "{url}: {e}");
        }
    }

    #[tokio::test]
    async fn each_redirect_is_checked() {
        let f = proxied(|url| match url {
            "http://site.example/ok" => redirect("/file"),
            "http://site.example/file" => ok("the file"),
            "http://site.example/magnet" => redirect("magnet:?xt=urn:btih:abc"),
            "http://site.example/lan" => redirect("http://10.0.0.1/admin"),
            "http://site.example/name" => redirect("http://router.lan/admin"),
            "http://site.example/loop" => redirect("/loop"),
            "http://site.example/big" => ok(&"x".repeat(101)),
            "http://site.example/endless" => {
                format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}",
                    "x".repeat(5000)
                )
            }
            _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        })
        .await;
        let get = async |path: &str| f.get(&format!("http://site.example/{path}"), 100).await;
        assert_eq!(get("ok").await, Ok(Fetched::Body(b"the file".to_vec())));
        assert_eq!(
            get("magnet").await,
            Ok(Fetched::Magnet("magnet:?xt=urn:btih:abc".into()))
        );
        for (path, why) in [
            ("lan", "only public addresses"),
            ("name", "only public addresses"),
            ("loop", "too many redirects"),
            ("big", "over the limit of 100 bytes"),
            ("endless", "over the limit of 100 bytes"),
            ("gone?passkey=secret", "HTTP 404"),
        ] {
            let e = get(path).await.unwrap_err();
            assert!(e.contains(why), "{path}: {e}");
            assert!(!e.contains("secret"), "{e}");
        }
    }

    #[test]
    fn redirects_never_drop_tls() {
        let url = Url::parse("https://site.example/a/b").unwrap();
        assert!(next_hop(&url, "http://site.example/").is_err());
        assert_eq!(
            next_hop(&url, "c").unwrap().as_str(),
            "https://site.example/a/c"
        );
    }
}
