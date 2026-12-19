//! `fetch` for plugins, checked by the host.
//!
//! - **Grants.** Every URL, including every redirect hop, must match one of the plugin's
//!   network grants (see `apitorrent_plugin_api::network`). The host follows redirects
//!   itself so it can check each hop.
//! - **Addresses.** A granted host *name* must resolve to public addresses; loopback,
//!   private and link-local answers are dropped (DNS rebinding). A grant that names an IP
//!   address or `localhost` is how a plugin reaches local services.
//! - **TLS** is the tracker crate's strict configuration: OS trust store, no exceptions.
//! - No environment proxies, no `Referer`, no downgrade from HTTPS to HTTP on redirect, and
//!   `Authorization` is dropped when a redirect leaves the origin.
//! - Request and response bodies are capped.

use std::sync::Arc;
use std::time::Duration;

use apitorrent_netif::Net;
use apitorrent_tracker::guarded::{
    PublicOnly, describe, is_local_host, is_redirect, next_hop, read_capped,
};
use apitorrent_tracker::{Http, Strict, reqwest};
use serde::{Deserialize, Serialize};
use url::Url;

use apitorrent_plugin_api::network::NetworkGrants;

/// Why a granted name that leads to the network is refused.
const LOCAL_NEEDS_A_GRANT: &str =
    "; a plugin reaches those only through a grant that names the IP address";

/// Limits for plugin HTTP requests.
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
pub(crate) enum FetchError {
    /// The plugin wasn't granted this URL.
    #[error("{0}")]
    NotCapable(String),
    /// What `fetch` reports as a `TypeError`: bad input, network failures, limits.
    #[error("{0}")]
    Failed(String),
}

#[derive(Debug)]
pub(crate) struct Fetcher {
    /// For public addresses.
    http: Http,
    /// For local ones, which a network interface the user bound to doesn't lead to.
    local: Http,
    config: FetchConfig,
}

/// Whether a URL names an address on this machine or its network. Grants decide whether a
/// plugin may use it.
fn is_local(u: &Url) -> bool {
    u.host().is_some_and(|h| is_local_host(&h))
}

fn origin(u: &Url) -> String {
    u.origin().ascii_serialization()
}

impl Fetcher {
    pub fn new(config: FetchConfig) -> Result<Self, String> {
        let client = |net: Net| {
            let strict = Strict {
                user_agent: &config.user_agent,
                timeout: config.timeout,
                connect_timeout: config.connect_timeout,
            };
            Http::tightened(net.clone(), strict, move |builder, _| {
                Ok(builder
                    .redirect(reqwest::redirect::Policy::none())
                    .dns_resolver(Arc::new(PublicOnly::new(net.clone(), LOCAL_NEEDS_A_GRANT))))
            })
            .map_err(|e| e.to_string())
        };
        Ok(Self {
            http: client(config.net.clone())?,
            local: client(Net::unbound())?,
            config,
        })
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
                FetchError::Failed(format!(
                    "the request took longer than {} s",
                    self.config.timeout.as_secs()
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
            .map_err(|e| FetchError::Failed(format!("invalid URL {}: {e}", args.url)))?;
        let mut method =
            reqwest::Method::from_bytes(args.method.to_ascii_uppercase().as_bytes())
                .map_err(|_| FetchError::Failed(format!("invalid method {}", args.method)))?;
        if matches!(method.as_str(), "CONNECT" | "TRACE" | "TRACK") {
            return Err(FetchError::Failed(format!(
                "method {method} is not allowed"
            )));
        }
        if body
            .as_ref()
            .is_some_and(|b| b.len() > self.config.max_request_bytes)
        {
            return Err(FetchError::Failed(format!(
                "the request body is over {} bytes",
                self.config.max_request_bytes
            )));
        }
        let mut headers = reqwest::header::HeaderMap::new();
        for (k, v) in &args.headers {
            if FORBIDDEN_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
                continue;
            }
            let name = reqwest::header::HeaderName::from_bytes(k.as_bytes())
                .map_err(|_| FetchError::Failed(format!("invalid header name {k:?}")))?;
            let value = reqwest::header::HeaderValue::from_str(v)
                .map_err(|_| FetchError::Failed(format!("invalid value for header {k}")))?;
            headers.append(name, value);
        }
        let mut redirected = false;
        let mut hops = 0;
        loop {
            if !matches!(url.scheme(), "http" | "https") {
                return Err(FetchError::Failed(format!(
                    "only http and https URLs can be fetched, not {}",
                    url.scheme()
                )));
            }
            if !grants.allows(&url) {
                return Err(FetchError::NotCapable(format!(
                    "fetch to {} is not allowed: the plugin has no network grant for it",
                    origin(&url)
                )));
            }
            let http = if is_local(&url) {
                &self.local
            } else {
                &self.http
            };
            let (generation, client) = http
                .client()
                .map_err(|e| FetchError::Failed(e.to_string()))?;
            let mut req = client
                .request(method.clone(), url.clone())
                .headers(headers.clone());
            if let Some(b) = &body {
                req = req.body(b.clone());
            }
            let resp = http
                .net()
                .hold_from(generation, req.send())
                .await
                .map_err(|e| FetchError::Failed(e.to_string()))?
                .map_err(|e| FetchError::Failed(describe(&e)))?;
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
                    return Err(FetchError::Failed(format!(
                        "{url} redirected, and the request said redirect: \"error\""
                    )));
                }
                hops += 1;
                if hops > self.config.max_redirects {
                    return Err(FetchError::Failed("too many redirects".to_owned()));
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
                .map_err(|e| FetchError::Failed(e.to_string()))?
                .map_err(FetchError::Failed)?;
            return Ok((meta, body));
        }
    }
}
