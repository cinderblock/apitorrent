//! `fetch` for plugins, checked by the host.
//!
//! - **Grants.** Every URL, including every redirect hop, must match one of the plugin's
//!   network grants (see `apitorrent_plugin_api::network`). The host follows redirects
//!   itself so it can check each hop.
//! - **Addresses.** A granted host *name* must resolve to public addresses; loopback,
//!   private and link-local answers are dropped (DNS rebinding). A grant that names an IP
//!   address or `localhost` is how a plugin reaches local services, or a URL in a setting
//!   listed in `localNetworkFromSettings`, whose name may lead anywhere.
//! - **TLS** is the tracker crate's strict configuration: OS trust store, no exceptions.
//! - **The proxy** in the settings, when trackers use it: requests to public addresses go
//!   through it, and names are left for it to look up if it should. Local services are
//!   reached directly.
//! - No environment proxies, no `Referer`, no downgrade from HTTPS to HTTP on redirect, and
//!   `Authorization` is dropped when a redirect leaves the origin.
//! - Request and response bodies are capped.

use apitorrent_text::{Text, text};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use apitorrent_netif::Net;
use apitorrent_proxy::{Proxy, ProxyKind};
use apitorrent_tracker::guarded::{
    LocalOnly, PublicOnly, is_local_host, is_local_name, is_near_proxy, is_redirect, next_hop,
    read_capped,
};
use apitorrent_tracker::{Http, Rules, Strict, reqwest};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use apitorrent_plugin_api::network::NetworkGrants;

/// Why a granted name that leads to the network is refused.
fn local_needs_a_grant() -> Text {
    text!("a plugin reaches those only through a grant that names the IP address")
}

/// Says which proxy requests to public addresses go through, as the settings are now.
#[derive(Clone)]
pub struct CurrentProxy(Arc<dyn Fn() -> Option<Proxy> + Send + Sync>);

impl CurrentProxy {
    pub fn new(get: impl Fn() -> Option<Proxy> + Send + Sync + 'static) -> Self {
        Self(Arc::new(get))
    }

    pub(crate) fn get(&self) -> Option<Proxy> {
        (self.0)()
    }
}

impl Default for CurrentProxy {
    /// Never one.
    fn default() -> Self {
        Self::new(|| None)
    }
}

impl fmt::Debug for CurrentProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// Limits for plugin HTTP requests, and the way they take.
#[derive(Debug, Clone)]
pub struct FetchConfig {
    pub user_agent: String,
    /// The whole request, redirects included.
    pub timeout: Duration,
    pub connect_timeout: Duration,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    pub max_redirects: usize,
    /// Where requests go: through one network interface, if the user bound to one. A granted
    /// address on this machine or its network is reached directly all the same.
    pub net: Net,
    /// The proxy on that way. A granted local address is reached without it.
    pub proxy: CurrentProxy,
}

impl Default for FetchConfig {
    fn default() -> Self {
        Self {
            user_agent: format!("apitorrent/{} (plugin)", env!("CARGO_PKG_VERSION")),
            timeout: Duration::from_secs(120),
            connect_timeout: Duration::from_secs(15),
            max_request_bytes: 8 * 1024 * 1024,
            max_response_bytes: 32 * 1024 * 1024,
            max_redirects: 10,
            net: Net::unbound(),
            proxy: CurrentProxy::default(),
        }
    }
}

/// Request headers a plugin may not set: the host manages them, or they would let a
/// plugin smuggle a second request or pose as a proxy.
const FORBIDDEN_HEADERS: &[&str] = &[
    "connection",
    "content-length",
    "host",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RedirectMode {
    #[default]
    Follow,
    Error,
    Manual,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FetchArgs {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub redirect: RedirectMode,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FetchMeta {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub url: String,
    pub redirected: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub(crate) enum FetchError {
    /// The plugin wasn't granted this URL.
    NotCapable(Text),
    /// What `fetch` reports as a `TypeError`: bad input, network failures, limits.
    Failed(Text),
}

impl FetchError {
    /// What to tell a person.
    pub(crate) fn text(&self) -> Text {
        match self {
            Self::NotCapable(why) => why.clone(),
            Self::Failed(why) => why.clone(),
        }
    }
}

apitorrent_text::told!(FetchError);

#[derive(Debug)]
pub(crate) struct Fetcher {
    /// For public addresses, without a proxy.
    http: Http,
    /// The same through the proxy last used.
    proxied: Mutex<Option<(Proxy, Http)>>,
    /// For local ones, which a network interface the user bound to doesn't lead to.
    local: Http,
    /// For names that lead to local ones, which only some grants may.
    near: Http,
    config: FetchConfig,
}

/// Which way a granted URL is asked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Way {
    Public(Option<Proxy>),
    Local,
    Near,
}

/// How a `GET` whose redirects may leave the grants ended (see [`Fetcher::follow`]).
#[derive(Debug)]
pub(crate) enum Followed {
    Answer(FetchMeta, Vec<u8>),
    /// It leads to this URL, which the grants don't cover.
    Elsewhere(Url),
}

/// Whether a URL names an address on this machine or its network. Grants decide whether a
/// plugin may use it.
fn is_local(u: &Url) -> bool {
    u.host().is_some_and(|h| is_local_host(&h))
}

pub(crate) fn origin(u: &Url) -> String {
    u.origin().ascii_serialization()
}

/// A client whose names are looked up by `names`.
fn client(
    config: &FetchConfig,
    net: &Net,
    names: Arc<dyn reqwest::dns::Resolve>,
    proxy: Option<Proxy>,
) -> Result<Http, Text> {
    let strict = Strict {
        user_agent: &config.user_agent,
        timeout: config.timeout,
        connect_timeout: config.connect_timeout,
    };
    let rules = Rules {
        proxy,
        redirects: None,
        names: Some(names),
        ..Rules::default()
    };
    Http::with_rules(net.clone(), strict, rules).map_err(Text::from)
}

/// A client that only reaches public addresses.
fn public_client(config: &FetchConfig, net: &Net, proxy: Option<Proxy>) -> Result<Http, Text> {
    let names = PublicOnly::new(net.clone(), Some(local_needs_a_grant()));
    client(config, net, Arc::new(names), proxy)
}

/// Whether this proxy is asked for names, so that they are not looked up here.
fn looks_names_up(proxy: &Proxy) -> bool {
    // An HTTP proxy always is.
    proxy.remote_dns || proxy.kind == ProxyKind::Http
}

impl Fetcher {
    pub fn new(config: FetchConfig) -> Result<Self, Text> {
        let unbound = Net::unbound();
        let local_names = Arc::new(LocalOnly::new(unbound.clone()));
        Ok(Self {
            http: public_client(&config, &config.net, None)?,
            proxied: Mutex::new(None),
            local: public_client(&config, &unbound, None)?,
            near: client(&config, &unbound, local_names, None)?,
            config,
        })
    }

    /// Which way a granted URL is asked.
    async fn way(&self, grants: &NetworkGrants, url: &Url) -> Result<Way, Text> {
        if is_local(url) {
            return Ok(Way::Local);
        }
        let proxy = self.config.proxy.get();
        let Some(Host::Domain(name)) = url.host() else {
            return Ok(Way::Public(proxy));
        };
        if grants.allows_local(url) {
            // A public name is looked up, and asked, over the interface everything uses. One
            // that is for the proxy to look up is judged by its form.
            let public = !is_local_name(name)
                && (proxy.as_ref().is_some_and(looks_names_up)
                    || self.config.net.resolve(name, 0).await.is_ok_and(|found| {
                        found.iter().any(|a| apitorrent_netif::is_public(a.ip()))
                    }));
            if !public {
                return Ok(Way::Near);
            }
        }
        // Where the proxy would look, such a name may be on its network or this one.
        if let Some(proxy) = &proxy
            && is_near_proxy(name, &proxy.host)
        {
            return Err(text!(
                "{name} is a name on a local network; {advice}",
                name,
                advice = local_needs_a_grant()
            ));
        }
        Ok(Way::Public(proxy))
    }

    fn client_for(&self, way: Way) -> Result<Http, Text> {
        let proxy = match way {
            Way::Local => return Ok(self.local.clone()),
            Way::Near => return Ok(self.near.clone()),
            Way::Public(None) => return Ok(self.http.clone()),
            Way::Public(Some(proxy)) => proxy,
        };
        let mut proxied = self.proxied.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((made_for, http)) = &*proxied
            && *made_for == proxy
        {
            return Ok(http.clone());
        }
        let http = public_client(&self.config, &self.config.net, Some(proxy.clone()))?;
        *proxied = Some((proxy, http.clone()));
        Ok(http)
    }

    /// `GET` a URL, following redirects as far as the grants go.
    pub async fn follow(&self, grants: &NetworkGrants, url: Url) -> Result<Followed, FetchError> {
        let mut url = url;
        for _ in 0..=self.config.max_redirects {
            if !grants.allows(&url) {
                return Ok(Followed::Elsewhere(url));
            }
            let args = FetchArgs {
                url: url.to_string(),
                method: "GET".to_owned(),
                headers: Vec::new(),
                redirect: RedirectMode::Manual,
            };
            let (meta, body) = self.fetch(grants, args, None).await?;
            let to = meta
                .headers
                .iter()
                .find(|(k, _)| k == "location")
                .filter(|_| is_redirect(meta.status));
            match to {
                Some((_, to)) => url = next_hop(&url, to).map_err(FetchError::Failed)?,
                None => return Ok(Followed::Answer(meta, body)),
            }
        }
        Err(FetchError::Failed(text!("too many redirects")))
    }

    /// Run one `fetch`. The body arrives whole; responses over the size limit fail.
    pub async fn fetch(
        &self,
        grants: &NetworkGrants,
        args: FetchArgs,
        body: Option<Vec<u8>>,
    ) -> Result<(FetchMeta, Vec<u8>), FetchError> {
        let deadline = tokio::time::Instant::now() + self.config.timeout;
        tokio::time::timeout_at(deadline, self.fetch_inner(grants, args, body))
            .await
            .map_err(|_| {
                FetchError::Failed(text!(
                    "the request took longer than {seconds} s",
                    seconds = self.config.timeout.as_secs()
                ))
            })?
    }

    async fn fetch_inner(
        &self,
        grants: &NetworkGrants,
        args: FetchArgs,
        mut body: Option<Vec<u8>>,
    ) -> Result<(FetchMeta, Vec<u8>), FetchError> {
        let mut url = Url::parse(&args.url)
            // Without the URL, as in every error here: it may hold a key.
            .map_err(|e| FetchError::Failed(text!("invalid URL"; e)))?;
        let mut method = reqwest::Method::from_bytes(args.method.to_ascii_uppercase().as_bytes())
            .map_err(|_| {
            FetchError::Failed(text!("invalid method {method}", method = args.method))
        })?;
        if matches!(method.as_str(), "CONNECT" | "TRACE" | "TRACK") {
            return Err(FetchError::Failed(text!(
                "method {method} is not allowed",
                method = method.as_str()
            )));
        }
        if body
            .as_ref()
            .is_some_and(|b| b.len() > self.config.max_request_bytes)
        {
            return Err(FetchError::Failed(text!(
                "the request body is over {limit} bytes",
                limit = self.config.max_request_bytes
            )));
        }
        let mut headers = reqwest::header::HeaderMap::new();
        for (k, v) in &args.headers {
            if FORBIDDEN_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
                continue;
            }
            let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|_| {
                FetchError::Failed(text!("invalid header name \"{name}\"", name = k))
            })?;
            let value = reqwest::header::HeaderValue::from_str(v).map_err(|_| {
                FetchError::Failed(text!("invalid value for header {name}", name = k))
            })?;
            headers.append(name, value);
        }
        let mut redirected = false;
        let mut hops = 0;
        loop {
            if !matches!(url.scheme(), "http" | "https") {
                return Err(FetchError::Failed(text!(
                    "only http and https URLs can be fetched, not {scheme}",
                    scheme = url.scheme()
                )));
            }
            if !grants.allows(&url) {
                return Err(FetchError::NotCapable(text!(
                    "fetch to {origin} is not allowed: the plugin has no network grant for it",
                    origin = origin(&url)
                )));
            }
            let http = self
                .way(grants, &url)
                .await
                .and_then(|way| self.client_for(way))
                .map_err(FetchError::Failed)?;
            let (generation, client) = http
                .client()
                .map_err(|e| FetchError::Failed(Text::of(&e)))?;
            let mut req = reqwest::Request::new(method.clone(), url.clone());
            *req.headers_mut() = headers.clone();
            *req.body_mut() = body.clone().map(Into::into);
            let resp = http
                .net()
                .hold_from(generation, client.send(req))
                .await
                .map_err(|e| FetchError::Failed(Text::of(&e)))?
                .map_err(|e| FetchError::Failed(Text::of(&e)))?;
            let status = resp.status().as_u16();
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            if is_redirect(status)
                && let Some(location) = location
                && args.redirect != RedirectMode::Manual
            {
                if args.redirect == RedirectMode::Error {
                    return Err(FetchError::Failed(text!(
                        "{origin} redirected, and the request said redirect: \"error\"",
                        origin = origin(&url)
                    )));
                }
                hops += 1;
                if hops > self.config.max_redirects {
                    return Err(FetchError::Failed(text!("too many redirects")));
                }
                let next = next_hop(&url, &location).map_err(FetchError::Failed)?;
                // The method change browsers make (fetch spec, "HTTP-redirect fetch").
                let to_get = status == 303 && method != reqwest::Method::HEAD
                    || matches!(status, 301 | 302) && method == reqwest::Method::POST;
                if to_get {
                    method = reqwest::Method::GET;
                    body = None;
                    for h in [
                        "content-type",
                        "content-encoding",
                        "content-language",
                        "content-location",
                    ] {
                        headers.remove(h);
                    }
                }
                if origin(&next) != origin(&url) {
                    headers.remove(reqwest::header::AUTHORIZATION);
                    headers.remove(reqwest::header::COOKIE);
                }
                url = next;
                redirected = true;
                continue;
            }
            let meta = FetchMeta {
                status,
                status_text: resp
                    .status()
                    .canonical_reason()
                    .unwrap_or_default()
                    .to_owned(),
                headers: resp
                    .headers()
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.as_str().to_owned(),
                            String::from_utf8_lossy(v.as_bytes()).into_owned(),
                        )
                    })
                    .collect(),
                url: url.to_string(),
                redirected,
            };
            let body = read_capped(resp, self.config.max_response_bytes);
            let body = http
                .net()
                .hold_from(generation, body)
                .await
                .map_err(|e| FetchError::Failed(Text::of(&e)))?
                .map_err(FetchError::Failed)?;
            return Ok((meta, body));
        }
    }
}

#[cfg(test)]
mod tests {
    use apitorrent_proxy::testing::TestProxy;

    use super::*;

    #[tokio::test]
    async fn only_named_servers_may_be_near() {
        let f = Fetcher::new(FetchConfig::default()).unwrap();
        let u = |s: &str| Url::parse(s).unwrap();
        let near = NetworkGrants::default().with_local(&[
            "http://nas.lan:9696/1/api".into(),
            "http://10.0.0.5/".into(),
        ]);
        assert_eq!(
            f.way(&near, &u("http://nas.lan:9696/x")).await,
            Ok(Way::Near)
        );
        assert_eq!(f.way(&near, &u("http://10.0.0.5/")).await, Ok(Way::Local));
        // An ordinary grant for a name doesn't reach the network, wherever the name leads.
        let far = NetworkGrants::combine(&["http://nas.lan:9696".into()], &[]);
        assert_eq!(
            f.way(&far, &u("http://nas.lan:9696/x")).await,
            Ok(Way::Public(None))
        );
        // Leaving the granted server is for the caller to decide about.
        match f.follow(&near, u("http://nas.lan/")).await.unwrap() {
            Followed::Elsewhere(url) => assert_eq!(url.as_str(), "http://nas.lan/"),
            Followed::Answer(..) => panic!("nobody granted that"),
        }
    }

    #[tokio::test]
    async fn public_requests_go_through_the_proxy_and_local_ones_do_not() {
        let service = TestProxy::http(None).await.unwrap();
        let server = TestProxy::http(None).await.unwrap();
        let settings = Arc::new(Mutex::new(Some(server.proxy())));
        let now = settings.clone();
        let f = Fetcher::new(FetchConfig {
            proxy: CurrentProxy::new(move || now.lock().unwrap().clone()),
            timeout: Duration::from_secs(10),
            ..FetchConfig::default()
        })
        .unwrap();
        let local = format!("http://{}/", service.addr());
        let grants = NetworkGrants::combine(
            &[
                "http://feeds.invalid".into(),
                "http://nas.lan".into(),
                local.clone(),
            ],
            &[],
        );
        let get = async |url: &str| {
            let args = FetchArgs {
                url: url.to_owned(),
                method: "GET".to_owned(),
                headers: Vec::new(),
                redirect: RedirectMode::Follow,
            };
            f.fetch(&grants, args, None).await
        };
        // It has no address, so whatever comes of it, only the proxy was asked.
        let _ = get("http://feeds.invalid/a").await;
        assert_eq!(server.requests(), ["GET http://feeds.invalid/a"]);

        let _ = get(&local).await;
        assert_eq!(
            server.requests().len(),
            1,
            "a local service is asked itself"
        );

        // The proxy might find something under this name that nobody granted.
        let e = get("http://nas.lan/").await.unwrap_err().to_string();
        assert!(e.contains("local network"), "{e}");
        assert_eq!(server.requests().len(), 1);

        // The next request goes as the settings say by then.
        let other = TestProxy::http(None).await.unwrap();
        *settings.lock().unwrap() = Some(other.proxy());
        let _ = get("http://feeds.invalid/b").await;
        assert_eq!(other.requests(), ["GET http://feeds.invalid/b"]);
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn a_name_for_the_proxy_to_look_up_is_not_looked_up_here() {
        let mut proxy = Proxy::new(ProxyKind::Socks5, "192.0.2.1", 1080);
        let of = |proxy: &Proxy| {
            let proxy = proxy.clone();
            Fetcher::new(FetchConfig {
                proxy: CurrentProxy::new(move || Some(proxy.clone())),
                ..FetchConfig::default()
            })
            .unwrap()
        };
        // Its address could be a local one, which only a lookup would tell.
        let url = Url::parse("http://index.invalid/api").unwrap();
        let near = NetworkGrants::default().with_local(&[url.to_string()]);
        assert_eq!(
            of(&proxy).way(&near, &url).await,
            Ok(Way::Public(Some(proxy.clone())))
        );
        proxy.remote_dns = false;
        assert_eq!(of(&proxy).way(&near, &url).await, Ok(Way::Near));
    }
}
