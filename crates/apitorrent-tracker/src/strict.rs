//! HTTP clients for everything but tracker announces: web seeds, lists, plugins' requests.
//! Trackers use the same parts, with their own limits.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use apitorrent_netif::{Link, Net, ONLY_OVER_I2P, is_i2p_host};
use apitorrent_proxy::Proxy;
use percent_encoding::percent_decode_str;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Method, Request, Response, header, redirect};
use tokio::time::Instant;
use url::Url;

use crate::bound::{BoundClient, Route, basic};
use crate::error::{BoxError, RequestError, TrackerError};
use crate::tls;

/// How many redirects are followed, unless a client has its own limit.
const REDIRECTS: usize = 5;

/// The redirect policy: at most `max` hops, each as [`may_follow`] allows.
fn redirect_policy(max: usize) -> redirect::Policy {
    redirect::Policy::custom(move |attempt| {
        // `previous` starts with the original URL, so it holds one entry per hop so far.
        if attempt.previous().len() > max {
            return attempt.error(TOO_MANY);
        }
        let secure = attempt.previous().iter().any(|u| u.scheme() == "https");
        match may_follow(secure, attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(e) => attempt.error(e),
        }
    })
}

pub(crate) const TOO_MANY: &str = "too many redirects";

/// Redirects lead only to `http`/`https`, and never back to plain HTTP once the chain has
/// used HTTPS (`secure`), nor to I2P.
pub(crate) fn may_follow(secure: bool, next: &Url) -> Result<(), &'static str> {
    if next.host_str().is_some_and(is_i2p_host) {
        return Err(ONLY_OVER_I2P);
    }
    match next.scheme() {
        "https" => Ok(()),
        "http" if secure => Err("refusing redirect from HTTPS to plain HTTP"),
        "http" => Ok(()),
        _ => Err("redirect to a non-HTTP URL"),
    }
}

/// How a client asks. The safety rules aren't here because they aren't settings:
/// certificates are verified against the OS trust store (never skippable), no proxies come
/// from the environment, no `Referer` is sent, and redirects only go between HTTP(S) URLs
/// and never down from HTTPS.
#[derive(Debug, Clone, Copy)]
pub struct Strict<'a> {
    pub user_agent: &'a str,
    /// The whole request, from connecting to the last byte of the body.
    pub timeout: Duration,
    pub connect_timeout: Duration,
}

impl Strict<'_> {
    fn builder(&self) -> Result<reqwest::ClientBuilder, TrackerError> {
        Ok(reqwest::Client::builder()
            .tls_backend_preconfigured(tls::client_config(false)?)
            .redirect(redirect_policy(REDIRECTS))
            // A URL can hold a passkey; don't hand it to wherever a redirect points.
            .referer(false)
            // The proxy is an explicit setting, never picked up from the environment.
            .no_proxy()
            .user_agent(self.user_agent)
            .timeout(self.timeout)
            .connect_timeout(self.connect_timeout))
    }
}

/// A client with the [`Strict`] rules that goes wherever the system routes it, also when
/// torrent traffic is bound to a network interface. Only for what isn't torrent traffic.
pub fn unbound_http_client(strict: Strict<'_>) -> Result<reqwest::Client, TrackerError> {
    strict.builder()?.build().map_err(TrackerError::network)
}

/// What else sets a client apart.
#[derive(Clone)]
pub struct Rules {
    /// The proxy to go through. It is the only way used: there is no fallback to a direct
    /// connection.
    pub proxy: Option<Proxy>,
    /// How many redirects to follow. `None` hands them to the caller instead.
    pub redirects: Option<usize>,
    /// Keep connections open for the next request to the same server.
    pub keep_alive: bool,
    /// Looks names up, to refuse some addresses. It must ask through the same [`Net`].
    pub names: Option<Arc<dyn Resolve>>,
    /// Use only IPv6, or only IPv4.
    pub v6: Option<bool>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            proxy: None,
            redirects: Some(REDIRECTS),
            keep_alive: true,
            names: None,
            v6: None,
        }
    }
}

/// Sends requests with the rules of the [`Http`] it came from.
#[derive(Clone)]
pub struct Client {
    way: Way,
    redirects: Option<usize>,
    timeout: Duration,
}

#[derive(Clone)]
enum Way {
    /// Wherever the system routes it.
    Open(reqwest::Client),
    /// Over one network interface.
    Bound(Arc<BoundClient>),
}

impl Client {
    /// GET `url`.
    pub async fn get(&self, url: impl AsRef<str>) -> Result<Response, RequestError> {
        let url = Url::parse(url.as_ref()).map_err(RequestError::failed)?;
        self.send(Request::new(Method::GET, url)).await
    }

    /// Send `request`. Only a GET or HEAD follows redirects.
    pub async fn send(&self, mut request: Request) -> Result<Response, RequestError> {
        // The system's resolver, or the proxy, would be asked for the name.
        if request.url().host_str().is_some_and(is_i2p_host) {
            return Err(RequestError::Failed(ONLY_OVER_I2P.into()));
        }
        authorize(&mut request).map_err(RequestError::Failed)?;
        match &self.way {
            Way::Open(client) => Ok(client.execute(request).await?),
            Way::Bound(client) => {
                let deadline = Instant::now() + self.timeout;
                match self.redirects {
                    Some(max) if matches!(*request.method(), Method::GET | Method::HEAD) => {
                        client.follow(request, deadline, max).await
                    }
                    _ => client.send(request, deadline).await,
                }
            }
        }
    }
}

/// Send the username and password in a URL as a header, where they belong.
fn authorize(request: &mut Request) -> Result<(), BoxError> {
    let url = request.url_mut();
    if url.username().is_empty() && url.password().is_none() {
        return Ok(());
    }
    let plain = |s: &str| percent_decode_str(s).decode_utf8().map(Cow::into_owned);
    let value = basic(
        &plain(url.username())?,
        &plain(url.password().unwrap_or(""))?,
    )?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    request
        .headers_mut()
        .entry(header::AUTHORIZATION)
        .or_insert(value);
    Ok(())
}

/// An HTTP client for torrent traffic, with the [`Strict`] rules. It follows a [`Net`]:
/// bound to a network interface, its connections and name lookups use that interface or
/// fail. Clones share one connection pool.
#[derive(Clone)]
pub struct Http {
    inner: Arc<Inner>,
}

struct Inner {
    net: Net,
    user_agent: String,
    timeout: Duration,
    connect_timeout: Duration,
    rules: Rules,
    /// The client, and the network generation it was made for.
    made: Mutex<Option<(u64, Client)>>,
}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Http").finish_non_exhaustive()
    }
}

impl Http {
    /// A client that goes through `proxy`, if there is one.
    pub fn new(net: Net, strict: Strict<'_>, proxy: Option<Proxy>) -> Result<Self, TrackerError> {
        let rules = Rules {
            proxy,
            ..Rules::default()
        };
        Self::with_rules(net, strict, rules)
    }

    pub fn with_rules(net: Net, strict: Strict<'_>, rules: Rules) -> Result<Self, TrackerError> {
        let http = Self {
            inner: Arc::new(Inner {
                net,
                user_agent: strict.user_agent.to_owned(),
                timeout: strict.timeout,
                connect_timeout: strict.connect_timeout,
                rules,
                made: Mutex::new(None),
            }),
        };
        // Built now, so a bad proxy address fails here rather than at the first request. An
        // interface that is down isn't a reason to fail: it may come up.
        if http.inner.net.state().link().is_ok() {
            http.client()?;
        }
        Ok(http)
    }

    pub fn net(&self) -> &Net {
        &self.inner.net
    }

    /// The client for the network as it is now, and that network's generation. Work with it
    /// belongs in [`Net::hold_from`] with the generation, as [`run`](Self::run) does.
    /// Fails while the interface is down.
    pub fn client(&self) -> Result<(u64, Client), TrackerError> {
        let state = self.inner.net.state();
        let link = state.link().map_err(TrackerError::network)?;
        let mut made = self
            .inner
            .made
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((generation, client)) = &*made
            && *generation == state.generation
        {
            return Ok((*generation, client.clone()));
        }
        let strict = Strict {
            user_agent: &self.inner.user_agent,
            timeout: self.inner.timeout,
            connect_timeout: self.inner.connect_timeout,
        };
        let rules = &self.inner.rules;
        let way = match link {
            Some(link) => Way::Bound(Arc::new(through(&self.inner.net, link, &strict, rules)?)),
            None => Way::Open(open(&strict, rules)?),
        };
        let client = Client {
            way,
            redirects: rules.redirects,
            timeout: self.inner.timeout,
        };
        *made = Some((state.generation, client.clone()));
        Ok((state.generation, client))
    }

    /// Run `work` with the client. It is dropped if the network changes before it is done.
    pub async fn run<T, F: Future<Output = T>>(
        &self,
        work: impl FnOnce(Client) -> F,
    ) -> Result<T, TrackerError> {
        let (generation, client) = self.client()?;
        self.inner
            .net
            .hold_from(generation, work(client))
            .await
            .map_err(TrackerError::network)
    }
}

/// A client that goes wherever the system routes it.
fn open(strict: &Strict<'_>, rules: &Rules) -> Result<reqwest::Client, TrackerError> {
    let mut builder = strict.builder()?.redirect(match rules.redirects {
        Some(max) => redirect_policy(max),
        None => redirect::Policy::none(),
    });
    if !rules.keep_alive {
        builder = builder.pool_max_idle_per_host(0);
    }
    if let Some(names) = &rules.names {
        builder = builder.dns_resolver(names.clone());
    }
    if let Some(v6) = rules.v6 {
        builder = builder.local_address(if v6 {
            IpAddr::from(Ipv6Addr::UNSPECIFIED)
        } else {
            Ipv4Addr::UNSPECIFIED.into()
        });
    }
    with_proxy(builder, rules.proxy.as_ref())?
        .build()
        .map_err(TrackerError::network)
}

/// A client that keeps its connections and name lookups to the interface of `link`.
fn through(
    net: &Net,
    link: &Link,
    strict: &Strict<'_>,
    rules: &Rules,
) -> Result<BoundClient, TrackerError> {
    if rules.v6.is_some_and(|v6| link.source(v6).is_none()) {
        return Err(TrackerError::InvalidRequest("no address in this family"));
    }
    let names = rules.names.clone();
    let route = Route {
        net: net.clone(),
        names: names.unwrap_or_else(|| Arc::new(ThroughNet(net.clone()))),
        v6: rules.v6,
        proxy: rules.proxy.clone(),
        tls: tls::client_config(true)?,
        connect_timeout: strict.connect_timeout,
    };
    BoundClient::new(route, strict.user_agent, rules.keep_alive).map_err(TrackerError::Network)
}

/// Looks names up through the interface.
struct ThroughNet(Net);

impl Resolve for ThroughNet {
    fn resolve(&self, name: Name) -> Resolving {
        let net = self.0.clone();
        Box::pin(async move {
            let found = net.resolve(name.as_str(), 0).await?;
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// Route a client's requests through `proxy`. The builder must already have had
/// `no_proxy()`, so nothing from the environment is mixed in.
fn with_proxy(
    builder: reqwest::ClientBuilder,
    proxy: Option<&Proxy>,
) -> Result<reqwest::ClientBuilder, TrackerError> {
    let Some(proxy) = proxy else {
        return Ok(builder);
    };
    // The URL holds the password: errors about it must not quote it.
    let mut url = proxy
        .url()
        .map_err(|e| TrackerError::network(format!("bad proxy address: {e}")))?;
    // An HTTP proxy's credentials go in as Basic authentication; left in the URL, they
    // would reach the proxy still percent-encoded.
    let http_auth = match (&proxy.credentials, proxy.kind) {
        (Some(c), apitorrent_proxy::ProxyKind::Http) => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            Some(c)
        }
        _ => None,
    };
    let mut reqwest_proxy = reqwest::Proxy::all(url.as_str())
        .map_err(|_| TrackerError::network("bad proxy address"))?;
    if let Some(c) = http_auth {
        reqwest_proxy = reqwest_proxy.basic_auth(&c.username, &c.password);
    }
    Ok(builder.proxy(reqwest_proxy))
}
