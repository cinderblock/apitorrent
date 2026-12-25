//! HTTP to a client's remote control, over a [`Line`]. Straight to it, without following it
//! elsewhere. Each request has a connection of its own: there are few of them.

use apitorrent_text::text;
use std::sync::Arc;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{CONNECTION, CONTENT_TYPE, HOST, HeaderMap, HeaderValue};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use url::Url;

use crate::line::Line;
use crate::machine::{Listener, Stream};
use crate::pin::PinnedCert;
use crate::remote::{ANSWER_TIMEOUT, AskError, CONNECT_TIMEOUT, setup};

/// More than any answer needs.
const MOST: usize = 256 << 20;

/// How to talk to one server.
pub(crate) struct Http {
    line: Line,
    to: Listener,
    /// The user gave its address.
    given: bool,
    tls: Option<(TlsConnector, ServerName<'static>)>,
    host: HeaderValue,
    /// For messages.
    address: String,
}

/// What is asked for.
pub(crate) struct Ask<'a> {
    pub method: Method,
    pub url: &'a Url,
    pub headers: HeaderMap,
    /// What it sends, and of which type.
    pub body: Option<(&'static str, String)>,
}

/// All of an answer.
pub(crate) struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Http {
    /// Talk to the server at `base`, called `address` in messages. Over HTTPS only `pin` is
    /// accepted, or without one, what this machine trusts.
    pub(crate) fn new(
        line: &Line,
        base: &Url,
        address: &str,
        given: bool,
        pin: Option<&PinnedCert>,
    ) -> Result<Self, AskError> {
        let wrong = || AskError::Other(text!("{address} can't be used", address));
        let host = base.host_str().ok_or_else(wrong)?;
        let port = base.port_or_known_default().ok_or_else(wrong)?;
        let named = match base.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_owned(),
        };
        // An IPv6 address is in brackets only in a URL.
        let host = host.trim_matches(['[', ']']).to_owned();
        let tls = if base.scheme() == "https" {
            let name = ServerName::try_from(host.clone()).map_err(|e| setup(&e))?;
            Some((TlsConnector::from(Arc::new(tls_config(pin)?)), name))
        } else {
            None
        };
        Ok(Self {
            line: line.clone(),
            to: Listener::Tcp { host, port },
            given,
            tls,
            host: HeaderValue::from_str(&named).map_err(|_| wrong())?,
            address: address.to_owned(),
        })
    }

    /// The same, at a socket instead.
    pub(crate) fn at_socket(mut self, path: String) -> Self {
        self.to = Listener::Unix { path };
        self
    }

    /// Ask, and wait for the whole answer.
    pub(crate) async fn send(&self, ask: Ask<'_>) -> Result<Answer, AskError> {
        let request = self.request(ask)?;
        let plain = self.line.open(&self.to, &self.address, self.given).await?;
        let stream: Box<dyn Stream> = match &self.tls {
            None => plain,
            Some((tls, name)) => {
                let greeted = timeout(CONNECT_TIMEOUT, tls.connect(name.clone(), plain)).await;
                let greeted = greeted.map_err(|_| self.late())?;
                Box::new(greeted.map_err(|e| self.failed(&e))?)
            }
        };
        timeout(ANSWER_TIMEOUT, self.exchange(stream, request))
            .await
            .map_err(|_| self.late())?
    }

    async fn exchange(
        &self,
        stream: Box<dyn Stream>,
        request: Request<Full<Bytes>>,
    ) -> Result<Answer, AskError> {
        let (mut to, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| self.failed(&e))?;
        let asking = async {
            let answer = to.send_request(request).await;
            let (head, body) = answer.map_err(|e| self.failed(&e))?.into_parts();
            let body = Limited::new(body, MOST).collect().await;
            Ok(Answer {
                status: head.status,
                headers: head.headers,
                body: body.map_err(|e| self.failed(&*e))?.to_bytes().to_vec(),
            })
        };
        tokio::pin!(connection, asking);
        // The connection moves the bytes. Why it ended comes out of the request too.
        tokio::select! {
            answer = &mut asking => answer,
            _ = &mut connection => asking.await,
        }
    }

    fn late(&self) -> AskError {
        AskError::Other(text!(
            "at {address}, it didn't answer in time",
            address = self.address
        ))
    }

    fn failed(&self, e: &(dyn std::error::Error + 'static)) -> AskError {
        AskError::Other(
            text!("at {address}, the connection failed", address = self.address; chain(e)),
        )
    }

    fn request(&self, ask: Ask<'_>) -> Result<Request<Full<Bytes>>, AskError> {
        let target = match ask.url.query() {
            Some(q) => format!("{}?{q}", ask.url.path()),
            None => ask.url.path().to_owned(),
        };
        let (kind, body) = ask.body.unzip();
        let mut request = Request::builder()
            .method(ask.method)
            .uri(target)
            .body(Full::from(body.unwrap_or_default()))
            .map_err(|e| setup(&e))?;
        let headers = request.headers_mut();
        *headers = ask.headers;
        headers.insert(HOST, self.host.clone());
        headers.insert(CONNECTION, HeaderValue::from_static("close"));
        if let Some(kind) = kind {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
        }
        Ok(request)
    }
}

fn tls_config(pin: Option<&PinnedCert>) -> Result<rustls::ClientConfig, AskError> {
    use rustls_platform_verifier::BuilderVerifierExt as _;
    if let Some(pin) = pin {
        return Ok(crate::pin::client_config(pin));
    }
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    Ok(
        rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| setup(&e))?
            .with_platform_verifier()
            .map_err(|e| setup(&e))?
            .with_no_client_auth(),
    )
}

/// The value of an `Authorization` header with a username and password.
pub(crate) fn basic(username: &str, password: &str) -> Result<HeaderValue, AskError> {
    let both = data_encoding::BASE64.encode(format!("{username}:{password}").as_bytes());
    let mut v = HeaderValue::from_str(&format!("Basic {both}")).map_err(|e| setup(&e))?;
    v.set_sensitive(true);
    Ok(v)
}

/// An error with what caused it.
fn chain(e: &(dyn std::error::Error + 'static)) -> String {
    let causes = std::iter::successors(Some(e), |e| e.source());
    causes
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}
