//! Serving the API to an app in the same process, without a socket.
//!
//! The desktop app runs the core in-process (Local mode) and its UI talks to this server
//! through [`Embedded`]: single requests go straight through the router, and the sync
//! WebSocket runs over an in-memory HTTP connection from [`Embedded::connect`]. Nothing
//! listens on a port, so no other program or user on the machine can reach it.
//!
//! Requests that come through here carry an [`InProcess`] marker, a Rust type that no
//! network request can carry, and authenticate as the machine's owner (see
//! `authn::layer`). A LAN listener started next to it with [`crate::serve`] keeps the
//! normal authentication rules.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use apitorrent_text::{Text, text};
use axum::Router;
use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::{ConnectInfo, Request};
use axum::http::{HeaderMap, HeaderValue, Method, header};
use futures_util::StreamExt as _;
use tokio::io::DuplexStream;
use tokio::sync::{mpsc, oneshot};
use tower::ServiceExt as _;

use apitorrent_core::Core;

use crate::{AuthMode, ServerConfig, TrustedProxies, WebUi, router};

/// Set on requests that came through [`Embedded`]. Only this module creates it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InProcess;

/// The `Host` in-process requests use. It is a loopback name, so the guard accepts it.
pub const EMBEDDED_HOST: &str = "localhost";

/// Bytes buffered in each direction of an in-memory connection.
const PIPE_BUFFER: usize = 256 * 1024;

/// A response from the embedded server.
#[derive(Debug, Clone)]
pub struct EmbeddedResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// A response from the embedded server, read a piece at a time, however long it is. Dropping
/// it ends it.
#[derive(Debug)]
pub struct EmbeddedStream {
    status: u16,
    headers: HeaderMap,
    body: BodyDataStream,
}

impl EmbeddedStream {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// The next piece of the body; `None` at its end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, EmbeddedError> {
        self.body
            .next()
            .await
            .transpose()
            .map_err(|e| EmbeddedError::Broken(Text::raw(e)))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum EmbeddedError {
    Broken(Text),
    BadRequest(Text),
    Stopped,
}

impl EmbeddedError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Broken(why) => text!("the answer broke off"; why),
            Self::BadRequest(why) => text!("bad request"; why),
            Self::Stopped => text!("the embedded server has stopped"),
        }
    }
}

apitorrent_text::told!(EmbeddedError);

/// The API, served in-process. Cheap to clone; the server stops when the last clone drops.
#[derive(Clone, Debug)]
pub struct Embedded {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    app: Router,
    connections: mpsc::UnboundedSender<DuplexStream>,
    _stop: oneshot::Sender<()>,
}

/// Hands in-memory connections to `axum::serve`.
struct ChannelListener(mpsc::UnboundedReceiver<DuplexStream>);

impl axum::serve::Listener for ChannelListener {
    type Io = DuplexStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.0.recv().await {
            Some(io) => (io, loopback()),
            // No more connections can arrive; graceful shutdown ends the server.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(loopback())
    }
}

fn loopback() -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 0))
}

/// Mark a request as in-process. The peer address is loopback, for the audit log. Whoever asks
/// reads the language of this process.
async fn mark(mut req: Request) -> Request {
    if let Some(l) = apitorrent_text::current() {
        let tag = HeaderValue::from_static(l.tag());
        let headers = req.headers_mut();
        headers.entry(header::ACCEPT_LANGUAGE).or_insert(tag);
    }
    req.extensions_mut().insert(InProcess);
    req.extensions_mut().insert(ConnectInfo(loopback()));
    req
}

impl Embedded {
    /// Serve the API for `core` in-process. `auth` is the same authentication a LAN
    /// listener uses (if any); in-process callers are the owner either way.
    pub fn new(core: Core, auth: AuthMode) -> Self {
        let config = ServerConfig {
            listen: Vec::new(),
            interfaces_in_settings: false,
            public_hosts: Vec::new(),
            base_paths: crate::BasePaths::default(),
            web_ui: WebUi::None,
            auth,
            trusted_proxies: TrustedProxies::default(),
            allow_insecure_lan: false,
            plugins: None,
            updates: None,
            space_hosts: crate::SpaceHosts::default(),
        };
        let app = router(core, &config).layer(axum::middleware::map_request(mark));
        let (connections, rx) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel::<()>();
        let served = app.clone();
        tokio::spawn(async move {
            let shutdown = async move {
                let _ = stopped.await;
            };
            if let Err(e) = axum::serve(ChannelListener(rx), served)
                .with_graceful_shutdown(shutdown)
                .await
            {
                tracing::warn!(error = %e, "embedded server stopped");
            }
        });
        Self {
            inner: Arc::new(Inner {
                app,
                connections,
                _stop: stop,
            }),
        }
    }

    /// Run one request (`path` like `/api/v1/torrents?x=1`) and return its response.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
    ) -> Result<EmbeddedResponse, EmbeddedError> {
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| EmbeddedError::BadRequest(text!("bad method {method}", method)))?;
        if !path.starts_with('/') {
            return Err(EmbeddedError::BadRequest(text!("not a path: {path}", path)));
        }
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, EMBEDDED_HOST);
        if let Some(ct) = content_type {
            let ct = HeaderValue::from_str(ct)
                .map_err(|_| EmbeddedError::BadRequest(text!("bad content type")))?;
            req = req.header(header::CONTENT_TYPE, ct);
        }
        let req = req
            .body(body.map_or_else(Body::empty, Body::from))
            .map_err(|e| EmbeddedError::BadRequest(Text::raw(e)))?;
        let resp = self
            .inner
            .app
            .clone()
            .oneshot(req)
            .await
            .map_err(|_| EmbeddedError::Stopped)?;
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .map_err(|e| EmbeddedError::BadRequest(Text::raw(e)))?
            .to_vec();
        Ok(EmbeddedResponse {
            status,
            content_type,
            body,
        })
    }

    /// Get `path` and read the response as it comes; with `range`, only that part of it (a
    /// `Range` header), and with `if_range` only while it still has that `ETag`.
    pub async fn open(
        &self,
        path: &str,
        range: Option<&str>,
        if_range: Option<&str>,
    ) -> Result<EmbeddedStream, EmbeddedError> {
        if !path.starts_with('/') {
            return Err(EmbeddedError::BadRequest(text!("not a path: {path}", path)));
        }
        let mut req = Request::builder()
            .uri(path)
            .header(header::HOST, EMBEDDED_HOST);
        if let Some(range) = range {
            req = req.header(header::RANGE, range);
        }
        if let Some(tag) = if_range {
            req = req.header(header::IF_RANGE, tag);
        }
        let req = req
            .body(Body::empty())
            .map_err(|e| EmbeddedError::BadRequest(Text::raw(e)))?;
        let app = self.inner.app.clone();
        let resp = app.oneshot(req).await.map_err(|_| EmbeddedError::Stopped)?;
        let (parts, body) = resp.into_parts();
        Ok(EmbeddedStream {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body: body.into_data_stream(),
        })
    }

    /// An in-memory HTTP/1.1 connection to the server, for the sync WebSocket. Speak HTTP
    /// to `http://localhost` over it (with a WebSocket client, say).
    pub fn connect(&self) -> Result<DuplexStream, EmbeddedError> {
        let (client, server) = tokio::io::duplex(PIPE_BUFFER);
        self.inner
            .connections
            .send(server)
            .map_err(|_| EmbeddedError::Stopped)?;
        Ok(client)
    }
}
