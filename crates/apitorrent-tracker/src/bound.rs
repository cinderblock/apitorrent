//! HTTP over connections we open ourselves: over a bound [`Net`], or through a proxy. reqwest
//! opens its own sockets and closes them as it likes; the system then finishes them over any
//! interface (see [`apitorrent_netif::Connection`]). So here hyper gets its connections from
//! the [`Net`] or the [`Proxy`], and everything above a single request stays the same (see
//! [`crate::strict`]).

use apitorrent_text::text;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::str::FromStr as _;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use apitorrent_netif::Net;
use apitorrent_proxy::{Proxy, ProxyKind, Target};
use base64::Engine as _;
use http::uri::Scheme;
use http::{HeaderValue, Uri, header};
use http_body::{Body, Frame, SizeHint};
use hyper_util::client::legacy;
use hyper_util::client::legacy::connect::{Connected, Connection as Connects};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use reqwest::dns::{Name, Resolve};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Instant;
use tokio_rustls::TlsConnector;

use crate::error::{BoxError, RequestError};
use crate::guarded::is_redirect;
use crate::strict::{may_follow, too_many};

/// Sends single requests over a bound [`Net`], or through a proxy.
pub(crate) struct BoundClient {
    http: legacy::Client<Through, reqwest::Body>,
    user_agent: HeaderValue,
    /// For plain HTTP through an HTTP proxy, which reads it from the request itself.
    proxy_authorization: Option<HeaderValue>,
}

/// How connections are made.
pub(crate) struct Route {
    pub(crate) net: Net,
    pub(crate) names: Arc<dyn Resolve>,
    /// Only IPv6 addresses, or only IPv4 ones.
    pub(crate) v6: Option<bool>,
    pub(crate) proxy: Option<Proxy>,
    pub(crate) tls: rustls::ClientConfig,
    pub(crate) connect_timeout: Duration,
}

impl BoundClient {
    /// `keep_alive`: keep connections for the next request to the same server.
    pub(crate) fn new(
        mut route: Route,
        user_agent: &str,
        keep_alive: bool,
    ) -> Result<Self, BoxError> {
        let mut proxy_authorization = None;
        if let Some(proxy) = &mut route.proxy
            && proxy.kind == ProxyKind::Http
        {
            // An HTTP proxy is asked by name, and looks it up.
            proxy.remote_dns = true;
            if let Some(c) = &proxy.credentials {
                proxy_authorization = Some(basic(&c.username, &c.password)?);
            }
        }
        Ok(Self {
            http: legacy::Client::builder(TokioExecutor::new())
                .pool_timer(TokioTimer::new())
                .pool_max_idle_per_host(if keep_alive { usize::MAX } else { 0 })
                .build(Through {
                    tls: TlsConnector::from(Arc::new(route.tls.clone())),
                    route: Arc::new(route),
                }),
            user_agent: HeaderValue::from_str(user_agent)?,
            proxy_authorization,
        })
    }

    /// Send a GET or HEAD and follow at most `max` redirects. The answer's body, too, must be
    /// here by `deadline`.
    pub(crate) async fn follow(
        &self,
        request: reqwest::Request,
        deadline: Instant,
        max: usize,
    ) -> Result<reqwest::Response, RequestError> {
        let method = request.method().clone();
        let mut url = request.url().clone();
        let mut headers = request.headers().clone();
        let mut response = self.send(request, deadline).await?;
        let mut secure = url.scheme() == "https";
        let mut followed = 0;
        while is_redirect(response.status().as_u16())
            && let Some(location) = response.headers().get(header::LOCATION)
        {
            if followed == max {
                return Err(RequestError::failed(too_many()));
            }
            followed += 1;
            let location = location.to_str().map_err(RequestError::failed)?;
            let next = url.join(location).map_err(RequestError::failed)?;
            may_follow(secure, &next).map_err(RequestError::failed)?;
            if next.origin() != url.origin() {
                headers.remove(header::AUTHORIZATION);
                headers.remove(header::COOKIE);
            }
            secure |= next.scheme() == "https";
            url = next;
            let mut request = reqwest::Request::new(method.clone(), url.clone());
            *request.headers_mut() = headers.clone();
            response = self.send(request, deadline).await?;
        }
        Ok(response)
    }

    /// Send one request. The answer's body, too, must be here by `deadline`.
    pub(crate) async fn send(
        &self,
        request: reqwest::Request,
        deadline: Instant,
    ) -> Result<reqwest::Response, RequestError> {
        let mut request = http::Request::<reqwest::Body>::try_from(request)?;
        let plain = request.uri().scheme() == Some(&Scheme::HTTP);
        let headers = request.headers_mut();
        headers
            .entry(header::ACCEPT)
            .or_insert(HeaderValue::from_static("*/*"));
        headers
            .entry(header::USER_AGENT)
            .or_insert_with(|| self.user_agent.clone());
        if plain && let Some(authorization) = &self.proxy_authorization {
            headers.insert(header::PROXY_AUTHORIZATION, authorization.clone());
        }
        let response = tokio::time::timeout_at(deadline, self.http.request(request))
            .await
            .map_err(|_| RequestError::Timeout)?
            .map_err(RequestError::failed)?;
        Ok(response
            .map(|body| {
                reqwest::Body::wrap(Until {
                    body,
                    end: Box::pin(tokio::time::sleep_until(deadline)),
                })
            })
            .into())
    }
}

/// A username and password as HTTP's Basic scheme sends them.
pub(crate) fn basic(username: &str, password: &str) -> Result<HeaderValue, BoxError> {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    let mut value = HeaderValue::from_str(&format!("Basic {token}"))?;
    value.set_sensitive(true);
    Ok(value)
}

/// Gives hyper its connections.
#[derive(Clone)]
struct Through {
    route: Arc<Route>,
    tls: TlsConnector,
}

impl tower_service::Service<Uri> for Through {
    type Response = TokioIo<Wire>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Self::Response>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, to: Uri) -> Self::Future {
        let this = self.clone();
        Box::pin(async move {
            tokio::time::timeout(this.route.connect_timeout, this.open(&to))
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, text!("connecting took too long"))
                })?
                .map(TokioIo::new)
        })
    }
}

impl Through {
    async fn open(&self, to: &Uri) -> io::Result<Wire> {
        let route = &*self.route;
        let secure = to.scheme() == Some(&Scheme::HTTPS);
        let host = to.host().ok_or_else(|| invalid("the URL has no host"))?;
        let host = host.trim_matches(['[', ']']);
        let port = to.port_u16().unwrap_or(if secure { 443 } else { 80 });
        let mut proxied = false;
        let tcp = match &route.proxy {
            Some(proxy) if proxy.kind == ProxyKind::Http && !secure => {
                proxied = true;
                proxy.reach(&route.net).await?
            }
            Some(proxy) => {
                let target = if proxy.remote_dns && host.parse::<IpAddr>().is_err() {
                    Target::Name(host.to_owned(), port)
                } else {
                    Target::Addr(route.addresses(host, port).await?[0])
                };
                proxy.connect(&route.net, &target).await?
            }
            None => {
                let addrs = route.addresses(host, port).await?;
                let within = route.connect_timeout;
                route.net.connect_any(&addrs, within).await?
            }
        };
        let _ = tcp.set_nodelay(true);
        let io: Box<dyn Io> = if secure {
            let name = ServerName::try_from(host.to_owned()).map_err(invalid)?;
            Box::new(self.tls.connect(name, tcp).await?)
        } else {
            Box::new(tcp)
        };
        Ok(Wire { io, proxied })
    }
}

impl Route {
    /// Where `host` is: at least one address.
    async fn addresses(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        let mut found: Vec<SocketAddr> = if let Ok(ip) = host.parse() {
            vec![SocketAddr::new(ip, port)]
        } else {
            let name = Name::from_str(host).map_err(invalid)?;
            let found = self.names.resolve(name).await.map_err(io::Error::other)?;
            found.map(|a| SocketAddr::new(a.ip(), port)).collect()
        };
        found.retain(|a| self.v6.is_none_or(|v6| a.is_ipv6() == v6));
        if found.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                text!("{host} has no address that can be reached", host),
            ));
        }
        Ok(found)
    }
}

fn invalid(e: impl Into<BoxError>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, e)
}

trait Io: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Io for T {}

/// A connection, encrypted or not.
struct Wire {
    io: Box<dyn Io>,
    /// To an HTTP proxy that is asked for whole URLs.
    proxied: bool,
}

impl Connects for Wire {
    fn connected(&self) -> Connected {
        Connected::new().proxy(self.proxied)
    }
}

impl AsyncRead for Wire {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for Wire {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// A body that fails once its time is up.
struct Until<B> {
    body: B,
    end: Pin<Box<tokio::time::Sleep>>,
}

impl<B> Body for Until<B>
where
    B: Body + Unpin,
    B::Error: Into<BoxError>,
{
    type Data = B::Data;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<B::Data>, BoxError>>> {
        if self.end.as_mut().poll(cx).is_ready() {
            let late = io::Error::from(io::ErrorKind::TimedOut);
            return Poll::Ready(Some(Err(late.into())));
        }
        Pin::new(&mut self.body).poll_frame(cx).map_err(Into::into)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}
