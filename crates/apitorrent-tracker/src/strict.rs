//! HTTP clients for everything but tracker announces: web seeds, lists, plugins' requests.
//! Trackers use the same parts, with their own limits.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use apitorrent_netif::{Link, Net};
use apitorrent_proxy::Proxy;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect;

use crate::error::TrackerError;
use crate::tls;

/// The redirect policy: at most `max` hops, only to `http`/`https`, and never back to
/// plain HTTP once the chain has used HTTPS.
pub(crate) fn redirect_policy(max: usize) -> redirect::Policy {
    redirect::Policy::custom(move |attempt| {
        // `previous` starts with the original URL, so it holds one entry per hop so far.
        if attempt.previous().len() > max {
            return attempt.error("too many redirects");
        }
        let next = attempt.url().scheme();
        if next != "http" && next != "https" {
            return attempt.error("redirect to a non-HTTP URL");
        }
        if next == "http" && attempt.previous().iter().any(|u| u.scheme() == "https") {
            return attempt.error("refusing redirect from HTTPS to plain HTTP");
        }
        attempt.follow()
    })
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
    /// `bound`: the client will keep to one network interface.
    fn builder(&self, bound: bool) -> Result<reqwest::ClientBuilder, TrackerError> {
        Ok(reqwest::Client::builder()
            .tls_backend_preconfigured(tls::client_config(bound)?)
            .redirect(redirect_policy(5))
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
    strict
        .builder(false)?
        .build()
        .map_err(TrackerError::network)
}

type Tighten = dyn Fn(reqwest::ClientBuilder, Option<&Link>) -> Result<reqwest::ClientBuilder, TrackerError>
    + Send
    + Sync;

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
    tighten: Box<Tighten>,
    /// The client, and the network generation it was made for.
    made: Mutex<Option<(u64, reqwest::Client)>>,
}

impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Http").finish_non_exhaustive()
    }
}

impl Http {
    /// A client that goes through `proxy`, if there is one. It is the only one used: there
    /// is no fallback to a direct connection.
    pub fn new(net: Net, strict: Strict<'_>, proxy: Option<Proxy>) -> Result<Self, TrackerError> {
        Self::tightened(net, strict, move |b, _| with_proxy(b, proxy.as_ref()))
    }

    /// A client with stricter rules of the caller's: another redirect policy, a DNS
    /// resolver that refuses some addresses. `tighten` gets the interface too, when there
    /// is one, and runs again whenever that changes.
    ///
    /// Only tighten. The TLS configuration is preconfigured, so reqwest's own TLS switches
    /// (`danger_accept_invalid_certs` and friends) have no effect on it; don't call them. A
    /// DNS resolver must ask through the same [`Net`].
    pub fn tightened(
        net: Net,
        strict: Strict<'_>,
        tighten: impl Fn(
            reqwest::ClientBuilder,
            Option<&Link>,
        ) -> Result<reqwest::ClientBuilder, TrackerError>
        + Send
        + Sync
        + 'static,
    ) -> Result<Self, TrackerError> {
        let http = Self {
            inner: Arc::new(Inner {
                net,
                user_agent: strict.user_agent.to_owned(),
                timeout: strict.timeout,
                connect_timeout: strict.connect_timeout,
                tighten: Box::new(tighten),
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
    pub fn client(&self) -> Result<(u64, reqwest::Client), TrackerError> {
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
        let mut builder = strict.builder(link.is_some())?;
        if let Some(link) = link {
            builder = bind(builder, &self.inner.net, link);
        }
        let client = (self.inner.tighten)(builder, link)?
            .build()
            .map_err(TrackerError::network)?;
        *made = Some((state.generation, client.clone()));
        Ok((state.generation, client))
    }

    /// Run `work` with the client. It is dropped if the network changes before it is done.
    pub async fn run<T, F: Future<Output = T>>(
        &self,
        work: impl FnOnce(reqwest::Client) -> F,
    ) -> Result<T, TrackerError> {
        let (generation, client) = self.client()?;
        self.inner
            .net
            .hold_from(generation, work(client))
            .await
            .map_err(TrackerError::network)
    }
}

/// Keep a client's connections, and its name lookups, to one interface.
fn bind(builder: reqwest::ClientBuilder, net: &Net, link: &Link) -> reqwest::ClientBuilder {
    let builder = builder.dns_resolver(Arc::new(ThroughNet(net.clone())));
    // Pinned to the device, whatever address a connection comes from.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let builder = builder.interface(&link.device);
    // reqwest can't pin on Windows. A socket bound to an address sends only through the
    // interface that has it there (the strong host model), and addresses of the other
    // family are then never tried, so one family is used: IPv4 if the interface has it.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let builder = builder.local_address(link.source(false).or_else(|| link.source(true)));
    builder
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
pub(crate) fn with_proxy(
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
