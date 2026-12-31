//! The way to a server: straight there, or through a proxy.
//!
//! A proxy only carries the connection. The certificate is checked as it is without one, so what
//! goes through it stays between this machine and the server.

use std::fmt;

use apitorrent_text::{Text, text};
use hyper_util::client::legacy::connect::proxy::{SocksV4, SocksV5, Tunnel};
use hyper_util::client::proxy::matcher::{Intercept, Matcher};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::http::Uri;
use tower_service::Service;
use url::Url;

use crate::remote::{ClientError, is_loopback};

/// What [`Via::System`] is written as.
const SYSTEM: &str = "system";
/// Stands for a password that is there, where it isn't to be seen.
const HIDDEN: &str = "*****";
const SOCKS_PORT: u16 = 1080;

/// How to reach a server. A proxy is only ever used when it was asked for.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum Via {
    #[default]
    Direct,
    /// The proxy that this machine is set to use, if there is one: `HTTPS_PROXY`, `ALL_PROXY`, and
    /// `NO_PROXY`, and without those the settings of Windows or macOS.
    System,
    /// `socks5h://`, `socks5://` (which looks names up here), or `http://`, with a username and
    /// password if it wants them.
    Proxy(Url),
}

impl fmt::Debug for Via {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.shown().unwrap_or_else(|| "direct".to_owned()))
    }
}

impl Via {
    /// Read it as people write it. `None` and nothing: no proxy.
    pub fn parse(written: Option<&str>) -> Result<Self, ClientError> {
        let written = written.unwrap_or_default().trim();
        if written.is_empty() {
            return Ok(Self::Direct);
        }
        if written.eq_ignore_ascii_case(SYSTEM) {
            return Ok(Self::System);
        }
        let wrong = || {
            ClientError::Url(text!(
                "start the proxy address with socks5h://, socks5://, or http:// (with no path, ?, \
                 or #), or use \"system\""
            ))
        };
        let mut url = Url::parse(written).map_err(|_| wrong())?;
        let socks = matches!(url.scheme(), "socks5h" | "socks5");
        if !(socks || url.scheme() == "http")
            || url.host_str().is_none_or(str::is_empty)
            || !matches!(url.path(), "" | "/")
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(wrong());
        }
        if socks {
            url.set_path("");
            if url.port().is_none() {
                url.set_port(Some(SOCKS_PORT)).map_err(|()| wrong())?;
            }
        }
        // The part that makes the connections has to understand it too.
        found(&url).ok_or_else(wrong)?;
        Ok(Self::Proxy(url))
    }

    /// As [`Self::parse`] reads it, password included. `None`: no proxy.
    pub fn written(&self) -> Option<String> {
        match self {
            Self::Direct => None,
            Self::System => Some(SYSTEM.to_owned()),
            Self::Proxy(url) => Some(url.to_string()),
        }
    }

    /// The same without the password, for people.
    pub fn shown(&self) -> Option<String> {
        let Self::Proxy(url) = self else {
            return self.written();
        };
        let mut url = url.clone();
        if url.password().is_some() {
            url.set_password(Some(HIDDEN)).ok()?;
        }
        Some(url.to_string())
    }

    /// Whether it is what [`Self::shown`] gave, and so lacks its password.
    pub fn lacks_password(&self) -> bool {
        matches!(self, Self::Proxy(url) if url.password() == Some(HIDDEN))
    }

    /// The proxy for a server at `base`, or `None` to go straight there.
    pub(crate) fn proxy_for(&self, base: &Url) -> Result<Option<Proxy>, ClientError> {
        match self {
            Self::Direct => Ok(None),
            // What is on this machine is never behind the system's proxy, as in browsers.
            Self::System if is_loopback(base) => Ok(None),
            Self::System => Ok(system(base)),
            Self::Proxy(url) => {
                // `localhost` is the proxy's then. The way there is only safe if something on this
                // machine sees to that, such as `ssh -D`.
                if base.scheme() == "http" && !is_loopback(url) {
                    return Err(ClientError::Url(text!(
                        "use https:// for the server: plain http:// is allowed only through a \
                         proxy on this machine, such as an SSH tunnel"
                    )));
                }
                Ok(found(url))
            }
        }
    }
}

/// What the machine is set to use for a server at `base`.
fn system(base: &Url) -> Option<Proxy> {
    let to: Uri = base.as_str().parse().ok()?;
    if let Some(told) = Matcher::from_env().intercept(&to) {
        return Proxy::from(told);
    }
    let mut set = Proxy::from(Matcher::from_system().intercept(&to)?)?;
    // Windows says `https=` for the proxy that HTTPS goes through, and not for how to speak to it.
    if cfg!(windows) && set.scheme() == "https" {
        set.uri = with_scheme(&set.uri, "http")?;
    }
    Some(set)
}

fn found(url: &Url) -> Option<Proxy> {
    let any = Uri::from_static("https://any.example/");
    let told = Matcher::builder().all(url.as_str()).build();
    Proxy::from(told.intercept(&any)?)
}

fn with_scheme(uri: &Uri, scheme: &str) -> Option<Uri> {
    let mut parts = uri.clone().into_parts();
    parts.scheme = Some(scheme.parse().ok()?);
    Uri::from_parts(parts).ok()
}

/// A proxy to connect through.
#[derive(Clone)]
pub(crate) struct Proxy {
    /// With a port, and without a username and password.
    uri: Uri,
    told: Intercept,
}

impl Proxy {
    fn from(told: Intercept) -> Option<Self> {
        let mut uri = told.uri().clone();
        if uri.port().is_none() {
            let port = match uri.scheme_str()? {
                "http" => 80,
                "https" => 443,
                _ => SOCKS_PORT,
            };
            let mut parts = uri.clone().into_parts();
            parts.authority = Some(format!("{}:{port}", uri.host()?).parse().ok()?);
            uri = Uri::from_parts(parts).ok()?;
        }
        Some(Self { uri, told })
    }

    fn scheme(&self) -> &str {
        self.uri.scheme_str().unwrap_or_default()
    }

    /// Its address, without a username and password.
    pub fn address(&self) -> String {
        self.uri.to_string().trim_end_matches('/').to_owned()
    }

    /// The same for the requests that reqwest makes.
    pub fn for_requests(&self) -> Result<reqwest::Proxy, reqwest::Error> {
        let proxy = reqwest::Proxy::all(self.uri.to_string())?;
        Ok(if let Some(auth) = self.told.basic_auth() {
            proxy.custom_http_auth(auth.clone())
        } else if let Some((user, password)) = self.told.raw_auth() {
            proxy.basic_auth(user, password)
        } else {
            proxy
        })
    }

    /// Connect to `to` through it. `connector` makes the connection to the proxy itself.
    pub async fn connect<C>(&self, connector: C, to: Uri) -> Result<TcpStream, ClientError>
    where
        C: Service<Uri, Response = TokioIo<TcpStream>> + Send,
        C::Future: Send + 'static,
        C::Error: std::error::Error + Send + Sync + 'static,
    {
        let proxy = self.uri.clone();
        match self.scheme() {
            "http" => {
                let mut tunnel = Tunnel::new(proxy, connector);
                if let Some(auth) = self.told.basic_auth() {
                    tunnel = tunnel.with_auth(auth.clone());
                }
                call(tunnel, to).await
            }
            scheme @ ("socks5" | "socks5h") => {
                let mut socks = SocksV5::new(proxy, connector).local_dns(scheme == "socks5");
                if let Some((user, password)) = self.told.raw_auth() {
                    socks = socks.with_auth(user.to_owned(), password.to_owned());
                }
                call(socks, to).await
            }
            scheme @ ("socks4" | "socks4a") => {
                let socks = SocksV4::new(proxy, connector).local_dns(scheme == "socks4");
                call(socks, to).await
            }
            _ => Err(ClientError::Connect(text!(
                "https:// proxies aren't supported; use http://, socks5h://, or socks5://"
            ))),
        }
    }
}

/// Make one connection.
pub(crate) async fn call<C>(mut connector: C, to: Uri) -> Result<TcpStream, ClientError>
where
    C: Service<Uri, Response = TokioIo<TcpStream>>,
    C::Error: std::error::Error + 'static,
{
    let connecting = async {
        std::future::poll_fn(|cx| connector.poll_ready(cx)).await?;
        connector.call(to).await
    };
    connecting
        .await
        .map(TokioIo::into_inner)
        .map_err(|e| ClientError::Connect(Text::of(&e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Via {
        Via::parse(Some(s)).unwrap()
    }

    fn base(s: &str) -> Url {
        crate::remote::parse_base_url(s).unwrap()
    }

    #[test]
    fn how_a_proxy_is_written() {
        assert_eq!(Via::parse(None).unwrap(), Via::Direct);
        assert_eq!(parse(" "), Via::Direct);
        assert_eq!(parse(" System "), Via::System);
        for (typed, kept) in [
            ("socks5h://127.0.0.1", "socks5h://127.0.0.1:1080"),
            ("socks5://[::1]:9050/", "socks5://[::1]:9050"),
            ("http://proxy.example:3128", "http://proxy.example:3128/"),
            (
                "socks5h://me:p%40ss@p.example:1",
                "socks5h://me:p%40ss@p.example:1",
            ),
        ] {
            let via = parse(typed);
            assert_eq!(via.written().as_deref(), Some(kept));
            assert_eq!(parse(kept), via);
        }
        for bad in [
            "127.0.0.1:1080",
            "localhost:1080",
            "proxy.example",
            "https://proxy.example",
            "socks4://127.0.0.1:1080",
            "ssh://seedbox.example",
            "socks5h://",
            "http://proxy.example/path",
            "http://proxy.example/?a=1",
        ] {
            assert!(Via::parse(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_password_is_not_shown() {
        let via = parse("socks5h://me:secret@p.example:1");
        let shown = via.shown().unwrap();
        assert_eq!(shown, "socks5h://me:*****@p.example:1");
        assert!(!format!("{via:?}").contains("secret"));
        assert!(!via.lacks_password() && parse(&shown).lacks_password());
        let proxy = via.proxy_for(&base("https://a.example")).unwrap().unwrap();
        assert_eq!(proxy.address(), "socks5h://p.example:1");
        assert_eq!(proxy.told.raw_auth(), Some(("me", "secret")));
        assert_eq!(parse("system").shown().as_deref(), Some("system"));
    }

    #[test]
    fn plain_http_only_goes_through_a_proxy_on_this_machine() {
        let there = base("http://localhost:8742");
        assert!(parse("http://proxy.example").proxy_for(&there).is_err());
        for here in [
            "socks5h://127.0.0.1",
            "socks5h://localhost:1",
            "http://[::1]:1",
        ] {
            let proxy = parse(here).proxy_for(&there).unwrap();
            assert!(proxy.is_some(), "{here}");
        }
        assert!(Via::System.proxy_for(&there).unwrap().is_none());
    }

    #[test]
    fn the_scheme_of_a_proxy_can_change() {
        let uri = "https://proxy.example:3128/".parse().unwrap();
        let changed = with_scheme(&uri, "http").unwrap();
        assert_eq!(changed, "http://proxy.example:3128/");
    }
}
