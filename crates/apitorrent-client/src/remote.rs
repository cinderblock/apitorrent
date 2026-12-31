//! Talking to a daemon: the `/api/v1` HTTP calls and the sync WebSocket, over TLS verified
//! by a [`Trust`] setting, authenticated with an API token.

use std::fmt;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_text::{Language, Text, text};
use bytes::Bytes;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioIo;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::{HeaderValue, Uri};
use tower_service::Service;
use url::Url;

use crate::trust::{self, PinMismatch, Recorder, SpkiHash, Trust, TrustError};
use crate::via::{self, Proxy, Via};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Generous: a Deluge import or a big `.torrent` upload can take a while.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
/// For whole files, which may be large and the connection slow.
const TRANSFER_TIMEOUT: Duration = Duration::from_hours(6);
/// For an answer read as it comes: whoever reads it knows when to stop waiting.
const OPEN_TIMEOUT: Duration = Duration::from_hours(720);

const USER_AGENT: &str = concat!("apitorrent-client/", env!("CARGO_PKG_VERSION"));

/// The largest API response read into memory. A channel feed with many torrents is the
/// biggest legitimate one; this leaves it plenty of room.
pub const MAX_RESPONSE: usize = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum ClientError {
    Url(Text),
    Trust(#[from] TrustError),
    PinMismatch(PinMismatch),
    Connect(Text),
    Status { status: u16, body: String },
    WebSocket(Text),
    TooLarge(usize),
    Write(std::io::Error),
}

impl ClientError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Url(why) => why.clone(),
            Self::Trust(e) => e.text(),
            Self::PinMismatch(e) => e.text(),
            Self::Connect(why) => text!("could not reach the server"; why),
            Self::Status { status, body } => text!("the server answered {status}", status; body),
            Self::WebSocket(why) => text!("the live connection broke"; why),
            Self::TooLarge(bytes) => {
                text!("the server's answer is larger than {bytes} bytes", bytes)
            }
            Self::Write(why) => text!("couldn't write the file"; why),
        }
    }

    /// Classify a transport error, surfacing a pin mismatch (with the key the server
    /// presented) when that is what it was.
    fn transport(e: &(dyn std::error::Error + 'static)) -> Self {
        if let Some(m) = trust::find_pin_mismatch(e) {
            return Self::PinMismatch(m);
        }
        Self::Connect(Text::of(e))
    }
}

apitorrent_text::told!(ClientError);

/// An API token. Never printed.
#[derive(Clone)]
pub struct Token(Arc<str>);

impl Token {
    pub fn new(token: impl Into<Arc<str>>) -> Self {
        Self(token.into())
    }

    fn header(&self) -> Result<HeaderValue, ClientError> {
        let mut v = HeaderValue::from_str(&format!("Bearer {}", self.0))
            .map_err(|_| ClientError::Url(text!("the API token contains invalid characters")))?;
        v.set_sensitive(true);
        Ok(v)
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(…)")
    }
}

/// A host name that only reaches this machine.
pub(crate) fn is_loopback(url: &Url) -> bool {
    match url.host() {
        // Of a scheme that isn't the web's, an IPv4 address counts as a name.
        Some(url::Host::Domain(d)) => {
            d == "localhost"
                || d.ends_with(".localhost")
                || d.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Whether `path` is an API path: `/api/…`, or `/api/…` in a space (`/s/<slug>/api/…`),
/// with no `.` or `..` segments and no backslashes.
pub fn is_api_path(path: &str) -> bool {
    let Some(rel) = path.strip_prefix('/') else {
        return false;
    };
    let (route, _) = rel.split_once(['?', '#']).unwrap_or((rel, ""));
    let in_space = match route.strip_prefix("s/") {
        Some(rest) => match rest.split_once('/') {
            Some((slug, tail)) if apitorrent_types::spaces::valid_slug(slug) => tail,
            _ => return false,
        },
        None => route,
    };
    in_space.starts_with("api/")
        && !route.split('/').any(|s| s == ".." || s == ".")
        && !rel.contains('\\')
}

/// `path` in `space` (`None`: the user's default space).
fn in_space(space: Option<&str>, path: &str) -> Result<String, ClientError> {
    match space {
        None => Ok(path.to_owned()),
        Some(s) if apitorrent_types::spaces::valid_slug(s) => Ok(format!("/s/{s}{path}")),
        Some(s) => Err(ClientError::Url(text!("not a space: {name}", name = s))),
    }
}

/// What to ask of the sync socket. An older daemon ignores what it doesn't know.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncOptions {
    /// Send a large snapshot in parts (`SyncMessage::SnapshotPart`).
    pub chunks: bool,
    /// Send the downloads that aren't torrents, too (`SyncMessage::Downloads`).
    pub downloads: bool,
}

impl SyncOptions {
    /// The query that asks for them, without a `?`. Empty for none.
    pub fn query(self) -> String {
        let mut out = Vec::new();
        if self.chunks {
            out.push("chunks=1");
        }
        if self.downloads {
            out.push("downloads=1");
        }
        out.join("&")
    }
}

/// The sync socket's path in `space` (`None`: the user's default space).
pub fn sync_path(space: Option<&str>) -> Result<String, ClientError> {
    in_space(space, "/api/v1/sync")
}

/// Check and normalise a daemon's base URL: `https://`, or `http://` to a loopback address
/// only (an SSH tunnel, say), since a token sent in plain HTTP across a network can be
/// read by anyone on the path. The path, if any, is a prefix the API lives under.
pub fn parse_base_url(input: &str) -> Result<Url, ClientError> {
    let mut url =
        Url::parse(input.trim()).map_err(|e| ClientError::Url(text!("not a valid URL"; e)))?;
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        "http" => {
            return Err(ClientError::Url(text!(
                "use https:// for a server on another machine (plain http:// is allowed only \
                 for localhost, such as an SSH tunnel)"
            )));
        }
        other => {
            return Err(ClientError::Url(text!(
                "unsupported scheme `{scheme}`; use https://",
                scheme = other
            )));
        }
    }
    if url.host().is_none() {
        return Err(ClientError::Url(text!("the URL has no host")));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ClientError::Url(text!(
            "don't put credentials in the URL; use an API token"
        )));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(ClientError::Url(text!(
            "the URL can't have a query or fragment"
        )));
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

/// Anything a WebSocket can run over: TLS, plain TCP, or an in-memory pipe.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

impl fmt::Debug for dyn Io {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Io")
    }
}

/// The sync WebSocket.
pub type SyncSocket = WebSocketStream<Box<dyn Io>>;

/// An HTTP response, passed on as it came.
#[derive(Debug, Clone)]
pub struct RawResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// What an API path answers, read a piece at a time, however long it is.
#[derive(Debug)]
pub struct Answer(reqwest::Response);

impl Answer {
    pub fn status(&self) -> u16 {
        self.0.status().as_u16()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.0.headers().get(name)?.to_str().ok()
    }

    /// The next piece of the body; `None` at its end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, ClientError> {
        self.0.chunk().await.map_err(|e| ClientError::transport(&e))
    }
}

/// A connection profile's view of one daemon.
#[derive(Clone)]
pub struct Remote {
    base: Url,
    token: Option<Token>,
    tls: Arc<ClientConfig>,
    http: reqwest::Client,
    /// What the connection goes through.
    proxy: Option<Arc<Proxy>>,
    /// Ask for answers in this process's language.
    for_reader: bool,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote")
            .field("base", &self.base.as_str())
            .field("token", &self.token)
            .finish_non_exhaustive()
    }
}

/// Read an API response, of at most [`MAX_RESPONSE`] bytes.
async fn read(mut resp: reqwest::Response) -> Result<RawResponse, ClientError> {
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    // Read at most MAX_RESPONSE bytes: a broken or hostile server must not make us
    // buffer without end.
    if resp
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err(ClientError::TooLarge(MAX_RESPONSE));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| ClientError::transport(&e))? {
        if body.len() + chunk.len() > MAX_RESPONSE {
            return Err(ClientError::TooLarge(MAX_RESPONSE));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(RawResponse {
        status,
        content_type,
        body,
    })
}

impl Remote {
    pub fn new(base_url: &str, trust: &Trust, token: Option<Token>) -> Result<Self, ClientError> {
        Self::new_via(base_url, trust, token, &Via::Direct)
    }

    /// One that is reached another way. The system's proxy is looked up now, and not again.
    pub fn new_via(
        base_url: &str,
        trust: &Trust,
        token: Option<Token>,
        via: &Via,
    ) -> Result<Self, ClientError> {
        let base = parse_base_url(base_url)?;
        let tls = trust::client_config(trust)?;
        Self::with_config(base, tls, token, via)
    }

    fn with_config(
        base: Url,
        tls: Arc<ClientConfig>,
        token: Option<Token>,
        via: &Via,
    ) -> Result<Self, ClientError> {
        let failed = |e: reqwest::Error| ClientError::Connect(Text::of(&e));
        let proxy = via.proxy_for(&base)?.map(Arc::new);
        let mut http = reqwest::Client::builder()
            .use_preconfigured_tls((*tls).clone())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .user_agent(USER_AGENT);
        if let Some(p) = &proxy {
            http = http.proxy(p.for_requests().map_err(failed)?);
        }
        Ok(Self {
            base,
            token,
            tls,
            http: http.build().map_err(failed)?,
            proxy,
            for_reader: false,
        })
    }

    /// Ask for answers in the language this process shows ([`apitorrent_text::set_default`]):
    /// for a program that a person uses. Without it they are in English, as another program
    /// wants them.
    #[must_use]
    pub fn for_reader(mut self) -> Self {
        self.for_reader = true;
        self
    }

    fn language(&self) -> Option<Language> {
        self.for_reader.then(apitorrent_text::current).flatten()
    }

    /// The address of the proxy it is reached through, without a username and password.
    pub fn proxy(&self) -> Option<String> {
        self.proxy.as_ref().map(|p| p.address())
    }

    pub fn base_url(&self) -> &Url {
        &self.base
    }

    /// The full URL for an API path such as `/api/v1/torrents?x=1`, or the same in a space
    /// (`/s/tv/api/v1/torrents?x=1`). Only API paths are allowed (see [`is_api_path`]), so
    /// the token is never sent anywhere else on the server.
    pub fn api_url(&self, path: &str) -> Result<Url, ClientError> {
        if !is_api_path(path) {
            return Err(ClientError::Url(text!("not an API path: {path}", path)));
        }
        self.url(path)
    }

    /// The full URL for a path that begins with `/`.
    fn url(&self, path: &str) -> Result<Url, ClientError> {
        let rel = &path[1..];
        let url = self
            .base
            .join(rel)
            .map_err(|e| ClientError::Url(Text::raw(e)))?;
        if url.origin() != self.base.origin() || !url.path().starts_with(self.base.path()) {
            return Err(ClientError::Url(text!("not an API path: {path}", path)));
        }
        Ok(url)
    }

    /// Send one API request and return the response, whatever its status.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
    ) -> Result<RawResponse, ClientError> {
        let mut req = self.call(method, path)?;
        if let Some(body) = body {
            req = req.body(body);
        }
        if let Some(ct) = content_type {
            req = req.header(reqwest::header::CONTENT_TYPE, ct);
        }
        read(req.send().await.map_err(|e| ClientError::transport(&e))?).await
    }

    /// Send a file as the body of one API request, a piece at a time, however large it is.
    pub async fn upload(
        &self,
        path: &str,
        file: std::fs::File,
        content_type: &str,
    ) -> Result<RawResponse, ClientError> {
        let req = self
            .call("POST", path)?
            .timeout(TRANSFER_TIMEOUT)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(tokio::fs::File::from_std(file));
        read(req.send().await.map_err(|e| ClientError::transport(&e))?).await
    }

    /// Write what an API path answers to `out`, a piece at a time, however large it is. An
    /// answer that isn't a success is returned instead, and nothing is written.
    pub async fn download(
        &self,
        path: &str,
        out: &mut tokio::fs::File,
    ) -> Result<Option<RawResponse>, ClientError> {
        let req = self.call("GET", path)?.timeout(TRANSFER_TIMEOUT);
        let mut resp = req.send().await.map_err(|e| ClientError::transport(&e))?;
        if !resp.status().is_success() {
            return read(resp).await.map(Some);
        }
        let failed = ClientError::Write;
        while let Some(chunk) = resp.chunk().await.map_err(|e| ClientError::transport(&e))? {
            out.write_all(&chunk).await.map_err(failed)?;
        }
        out.flush().await.map_err(failed)?;
        Ok(None)
    }

    /// Get an API path and read the answer as it comes, whatever its status; with `range`, only
    /// that part of it (a `Range` header), and with `if_range` only while it still has that
    /// `ETag`: otherwise all of it comes. Dropping the answer ends it.
    pub async fn open(
        &self,
        path: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<Answer, ClientError> {
        let mut req = self.call("GET", path)?.timeout(OPEN_TIMEOUT);
        if let Some(range) = range {
            req = req.header(reqwest::header::RANGE, range);
        }
        if let Some(tag) = if_range {
            req = req.header(reqwest::header::IF_RANGE, tag);
        }
        let resp = req.send().await.map_err(|e| ClientError::transport(&e))?;
        Ok(Answer(resp))
    }

    /// Send one message of the Model Context Protocol to the server's `/mcp`, with the headers
    /// that the protocol wants for it.
    pub async fn mcp(
        &self,
        space: Option<&str>,
        headers: &[(&str, &str)],
        message: Vec<u8>,
    ) -> Result<RawResponse, ClientError> {
        let url = self.url(&in_space(space, "/mcp")?)?;
        let mut req = self
            .authorized(reqwest::Method::POST, url)?
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .body(message);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        read(req.send().await.map_err(|e| ClientError::transport(&e))?).await
    }

    /// A request to an API path, with the token.
    fn call(&self, method: &str, path: &str) -> Result<reqwest::RequestBuilder, ClientError> {
        let url = self.api_url(path)?;
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|_| ClientError::Url(text!("bad method {method}", method)))?;
        self.authorized(method, url)
    }

    fn authorized(
        &self,
        method: reqwest::Method,
        url: Url,
    ) -> Result<reqwest::RequestBuilder, ClientError> {
        let mut req = self.http.request(method, url);
        if let Some(t) = &self.token {
            req = req.header(reqwest::header::AUTHORIZATION, t.header()?);
        }
        if let Some(l) = self.language() {
            req = req.header(reqwest::header::ACCEPT_LANGUAGE, l.tag());
        }
        Ok(req)
    }

    /// Open the sync WebSocket (`/api/v1/sync`).
    pub async fn sync(&self) -> Result<SyncSocket, ClientError> {
        self.sync_with(None, SyncOptions::default()).await
    }

    /// Open the sync WebSocket of `space` (`None`: the user's default space).
    pub async fn sync_with(
        &self,
        space: Option<&str>,
        options: SyncOptions,
    ) -> Result<SyncSocket, ClientError> {
        let mut url = self.api_url(&sync_path(space)?)?;
        let query = options.query();
        url.set_query((!query.is_empty()).then_some(query.as_str()));
        let ws_scheme = if url.scheme() == "https" { "wss" } else { "ws" };
        url.set_scheme(ws_scheme)
            .map_err(|()| ClientError::Url(text!("could not build the WebSocket URL")))?;
        let io = self.connect_io().await?;
        websocket_over(io, url.as_str(), self.token.as_ref(), self.language()).await
    }

    /// A TCP connection to the server, wrapped in TLS for `https`.
    async fn connect_io(&self) -> Result<Box<dyn Io>, ClientError> {
        let host = self
            .base
            .host_str()
            .ok_or_else(|| ClientError::Url(text!("no host")))?;
        // `host_str` keeps an IPv6 address's brackets; the resolver doesn't want them.
        let bare = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let uri = self
            .base
            .as_str()
            .parse::<Uri>()
            .map_err(|e| ClientError::Url(Text::raw(e)))?;
        let tcp = connect_tcp(HttpConnector::new(), uri, self.proxy.as_deref()).await?;
        if self.base.scheme() != "https" {
            return Ok(Box::new(tcp));
        }
        let name = ServerName::try_from(bare)
            .map_err(|e| ClientError::Url(text!("bad server name"; e)))?;
        let tls = tokio_rustls::TlsConnector::from(self.tls.clone())
            .connect(name, tcp)
            .await
            .map_err(|e| ClientError::transport(&e))?;
        Ok(Box::new(tls))
    }
}

/// A TCP connection to `uri`'s host, made the way reqwest makes its own: when the first
/// address family doesn't answer within 300 ms, the other one is tried alongside it. One
/// address after another would never get past a dead IPv6 route: the system can take longer
/// than [`CONNECT_TIMEOUT`] to give up on it. With a proxy, that holds for the way to the proxy.
async fn connect_tcp<R>(
    mut connector: HttpConnector<R>,
    uri: Uri,
    proxy: Option<&Proxy>,
) -> Result<tokio::net::TcpStream, ClientError>
where
    HttpConnector<R>: Service<Uri, Response = TokioIo<tokio::net::TcpStream>> + Send,
    <HttpConnector<R> as Service<Uri>>::Error: std::error::Error + Send + Sync + 'static,
    <HttpConnector<R> as Service<Uri>>::Future: Send + 'static,
{
    // The connector only makes the TCP connection; TLS comes after, so `https` is fine.
    connector.enforce_http(false);
    connector.set_nodelay(true);
    // Shared out over the addresses of a family, so each one gets a turn.
    connector.set_connect_timeout(Some(CONNECT_TIMEOUT));
    let connecting = async {
        match proxy {
            Some(p) => p.connect(connector, uri).await,
            None => via::call(connector, uri).await,
        }
    };
    // The connector's own timeout doesn't cover looking the name up.
    tokio::time::timeout(CONNECT_TIMEOUT, connecting)
        .await
        .map_err(|_| ClientError::Connect(text!("timed out connecting")))?
}

/// Run the WebSocket handshake for `url` over an existing connection. Exposed so an
/// embedded server can be reached over an in-memory pipe the same way.
pub async fn websocket_over(
    io: Box<dyn Io>,
    url: &str,
    token: Option<&Token>,
    language: Option<Language>,
) -> Result<SyncSocket, ClientError> {
    use tokio_tungstenite::tungstenite::Error as WsError;
    let mut request = url
        .into_client_request()
        .map_err(|e| ClientError::Url(Text::raw(e)))?;
    if let Some(t) = token {
        request.headers_mut().insert("authorization", t.header()?);
    }
    if let Some(l) = language {
        let tag = HeaderValue::from_static(l.tag());
        request.headers_mut().insert("accept-language", tag);
    }
    request
        .headers_mut()
        .insert("user-agent", HeaderValue::from_static(USER_AGENT));
    match tokio_tungstenite::client_async(request, io).await {
        Ok((socket, _)) => Ok(socket),
        Err(WsError::Http(resp)) => Err(ClientError::Status {
            status: resp.status().as_u16(),
            body: resp
                .body()
                .as_deref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default(),
        }),
        Err(e) => Err(ClientError::WebSocket(Text::of(&e))),
    }
}

/// What a server presented during a probe.
#[derive(Debug, Clone)]
pub struct Probe {
    /// The key in the server's certificate (absent for plain HTTP, or if the connection
    /// failed before a certificate arrived).
    pub presented: Option<SpkiHash>,
    /// `Ok` when the trust setting accepted the server.
    pub verdict: Result<(), Text>,
}

/// Connect to a server's TLS port and report the key it presents and whether `trust`
/// accepts it. Used while pairing: the user compares `presented` with the pairing code the
/// daemon shows. It sends no request and no credential.
pub async fn probe(base_url: &str, trust: &Trust) -> Result<Probe, ClientError> {
    probe_via(base_url, trust, &Via::Direct).await
}

/// [`probe`], for a server that is reached another way.
pub async fn probe_via(base_url: &str, trust: &Trust, via: &Via) -> Result<Probe, ClientError> {
    let base = parse_base_url(base_url)?;
    if base.scheme() != "https" {
        return Ok(Probe {
            presented: None,
            verdict: Ok(()),
        });
    }
    let recorder = Arc::new(Recorder {
        inner: trust::verifier(trust)?,
        seen: Mutex::new(None),
    });
    let tls = trust::config_with(recorder.clone())?;
    let remote = Remote::with_config(base, tls, None, via)?;
    let verdict = match remote.connect_io().await {
        Ok(_) => Ok(()),
        Err(ClientError::Connect(e)) if recorder.seen.lock().expect("not poisoned").is_none() => {
            return Err(ClientError::Connect(e));
        }
        Err(e) => Err(e.text()),
    };
    let presented = *recorder.seen.lock().expect("not poisoned");
    Ok(Probe { presented, verdict })
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::task::{Context, Poll};
    use std::time::Instant;

    use hyper_util::client::legacy::connect::dns::Name;

    use super::*;

    #[test]
    fn a_sync_asks_only_for_what_is_wanted() {
        let query = |chunks, downloads| SyncOptions { chunks, downloads }.query();
        assert_eq!(query(false, false), "");
        assert_eq!(query(true, false), "chunks=1");
        assert_eq!(query(true, true), "chunks=1&downloads=1");
    }

    #[test]
    fn base_urls() {
        let ok = |s: &str| parse_base_url(s).unwrap().to_string();
        assert_eq!(ok("https://seedbox.example"), "https://seedbox.example/");
        assert_eq!(
            ok("https://seedbox.example/torrents"),
            "https://seedbox.example/torrents/"
        );
        assert_eq!(ok("http://localhost:8742"), "http://localhost:8742/");
        assert_eq!(ok("http://127.0.0.1:8742/"), "http://127.0.0.1:8742/");
        assert_eq!(ok("http://[::1]:8742"), "http://[::1]:8742/");
        for bad in [
            "http://seedbox.example",
            "http://192.168.1.5:8742",
            "ftp://x",
            "https://user:pw@seedbox.example",
            "https://seedbox.example/?a=1",
            "not a url",
        ] {
            assert!(parse_base_url(bad).is_err(), "{bad}");
        }
    }

    /// Resolves every name to the same addresses.
    #[derive(Clone)]
    struct Fixed(Vec<SocketAddr>);

    impl Service<Name> for Fixed {
        type Response = std::vec::IntoIter<SocketAddr>;
        type Error = std::io::Error;
        type Future = std::future::Ready<Result<Self::Response, Self::Error>>;

        fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn call(&mut self, _: Name) -> Self::Future {
            std::future::ready(Ok(self.0.clone().into_iter()))
        }
    }

    /// A server with an IPv6 address this machine can't reach: IPv4 must connect promptly,
    /// not after the IPv6 attempt runs out.
    #[tokio::test]
    async fn a_dead_ipv6_address_does_not_hold_up_ipv4() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let v4 = listener.local_addr().unwrap();
        // 100::/64 is the discard prefix (RFC 6666): nothing there ever answers.
        let dead = SocketAddr::from(([0x100, 0, 0, 0, 0, 0, 0, 1], v4.port()));
        let uri = format!("https://seedbox.example:{}/", v4.port());
        let started = Instant::now();
        let tcp = connect_tcp(
            HttpConnector::new_with_resolver(Fixed(vec![dead, v4])),
            uri.parse().unwrap(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(tcp.peer_addr().unwrap(), v4);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn api_paths_stay_under_the_api() {
        let r = Remote::new("https://seedbox.example/apt", &Trust::Os, None).unwrap();
        assert_eq!(
            r.api_url("/api/v1/torrents?deleteFiles=true")
                .unwrap()
                .as_str(),
            "https://seedbox.example/apt/api/v1/torrents?deleteFiles=true"
        );
        assert_eq!(
            r.api_url("/s/tv-2/api/v1/import/deluge/jobs")
                .unwrap()
                .as_str(),
            "https://seedbox.example/apt/s/tv-2/api/v1/import/deluge/jobs"
        );
        for bad in [
            "api/v1/x",
            "/other",
            "/api/../secret",
            "/api/v1/./x",
            "//evil.example/api/v1",
            "/api\\v1",
            "/s/tv/other",
            "/s/tv",
            "/s/TV/api/v1/x",
            "/s/-tv/api/v1/x",
            "/s//api/v1/x",
            "/s/tv/api/../../secret",
            "/s/../api/v1/x",
        ] {
            assert!(r.api_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn tokens_are_never_printed() {
        let t = Token::new("apt_secret");
        assert!(!format!("{t:?}").contains("secret"));
        let r = Remote::new("https://x.example", &Trust::Os, Some(t)).unwrap();
        assert!(!format!("{r:?}").contains("secret"));
    }
}
