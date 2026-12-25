//! The server under a path of a host it shares, such as `https://example.com/torrents`.
//!
//! The path comes from the public URL (`--public-url`), and holds for requests to that URL's
//! host: at any other address, such as `http://localhost:8742`, everything stays at the root.
//!
//! [`BasePaths::strip`] takes the path off before routing, so nothing behind it knows of it. A
//! proxy may take it off itself: both ways work. What a browser is given needs it back on: the
//! web UI's page ([`web_ui`]), cookies, and links ([`crate::authn::RequestCtx::base`]).

use apitorrent_text::{Text, text};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use url::Url;

use crate::tls::request_host;

/// What the server has at its root. Below a path that begins like one of these, a request that
/// a proxy already took the path off couldn't be told from one with the path still on.
const TAKEN: [&str; 6] = ["api", "assets", "health", "mcp", "metrics", "s"];

/// The page is small; anything larger isn't it.
const MAX_PAGE: usize = 1024 * 1024;

/// The path below which each public host has the server, for those that have one.
#[derive(Debug, Clone, Default)]
pub struct BasePaths(Arc<Vec<(String, Base)>>);

/// `/torrents`: without a slash at the end.
#[derive(Debug, Clone)]
pub(crate) struct Base(pub(crate) Arc<str>);

impl BasePaths {
    /// The paths in public URLs. One without a path is served at the root.
    pub fn new(public_urls: &[Url]) -> Result<Self, Text> {
        let mut out = Vec::new();
        for url in public_urls {
            let path = base_of(url);
            if path.is_empty() {
                continue;
            }
            // It goes into the page, cookies, and links as it is.
            let plain = |s: &str| {
                !s.is_empty()
                    && s != "."
                    && s != ".."
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
            };
            let mut segments = path[1..].split('/');
            if !segments.clone().all(plain) {
                return Err(text!(
                    "{url}: the path may have only letters, digits, and - . _ ~ between its slashes",
                    url = url.to_string()
                ));
            }
            if let Some(first) = segments.next().filter(|s| TAKEN.contains(s)) {
                return Err(text!(
                    "{url}: the path can't begin with /{first}, which the server uses itself",
                    url = url.to_string(),
                    first
                ));
            }
            out.push((authority(url), Base(path.into())));
        }
        Ok(Self(Arc::new(out)))
    }

    fn of(&self, host: &str) -> Option<&Base> {
        let host = host.trim().to_ascii_lowercase();
        self.0.iter().find(|(h, _)| *h == host).map(|(_, b)| b)
    }

    /// Take the path off a request to a host that has one, and remember it as a [`Base`].
    pub(crate) fn strip(&self, mut req: Request) -> Request {
        let Some(base) = request_host(&req).and_then(|h| self.of(h)).cloned() else {
            return req;
        };
        if let Some(uri) = without(req.uri(), &base.0) {
            *req.uri_mut() = uri;
        }
        req.extensions_mut().insert(base);
        req
    }
}

/// The path of a public URL, without a slash at the end: empty at the root.
pub(crate) fn base_of(url: &Url) -> &str {
    url.path().trim_end_matches('/')
}

/// As a browser's `Host` header names it: without the scheme's own port.
fn authority(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

/// `uri` below `base`; `None` when it isn't there.
fn without(uri: &Uri, base: &str) -> Option<Uri> {
    let rest = uri.path().strip_prefix(base)?;
    let path = match rest {
        "" => "/",
        rest if rest.starts_with('/') => rest,
        // `/torrents2`
        _ => return None,
    };
    let path_and_query = match uri.query() {
        Some(q) => format!("{path}?{q}"),
        None => path.to_owned(),
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(path_and_query.parse().ok()?);
    Uri::from_parts(parts).ok()
}

/// Give the web UI's page the path it is under. The page is built for the root: its scripts and
/// styles are addressed from there, and the scripts find the path in a `<meta>`.
pub(crate) async fn web_ui(mut req: Request, next: Next) -> Response {
    let Some(Base(base)) = req.extensions().get::<Base>().cloned() else {
        return next.run(req).await;
    };
    if req.uri().path().starts_with("/assets/") {
        return next.run(req).await;
    }
    // The whole page, as text: it is changed below.
    for h in [
        header::ACCEPT_ENCODING,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
        header::RANGE,
    ] {
        req.headers_mut().remove(h);
    }
    let head = req.method() == axum::http::Method::HEAD;
    let resp = next.run(req).await;
    let is_page = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/html"));
    if !is_page {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    for h in [header::ETAG, header::LAST_MODIFIED, header::CONTENT_LENGTH] {
        parts.headers.remove(h);
    }
    parts
        .headers
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if head {
        return Response::from_parts(parts, Body::empty());
    }
    let Ok(page) = axum::body::to_bytes(body, MAX_PAGE).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let page = under(&String::from_utf8_lossy(&page), &base);
    Response::from_parts(parts, Body::from(page))
}

/// The page below `base`. A base has no character that HTML gives a meaning.
fn under(page: &str, base: &str) -> String {
    page.replace("=\"/", &format!("=\"{base}/")).replacen(
        "<head>",
        &format!("<head>\n    <meta name=\"apitorrent-base\" content=\"{base}\" />"),
        1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(urls: &[&str]) -> Result<BasePaths, Text> {
        let urls: Vec<Url> = urls.iter().map(|u| u.parse().unwrap()).collect();
        BasePaths::new(&urls)
    }

    #[test]
    fn a_path_belongs_to_its_host() {
        let p = paths(&[
            "https://example.com/torrents/",
            "https://other.example:8443/a/b",
            "https://torrents.example.com/",
        ])
        .unwrap();
        let of = |h| p.of(h).map(|b| b.0.to_string());
        assert_eq!(of("Example.com").as_deref(), Some("/torrents"));
        assert_eq!(of("other.example:8443").as_deref(), Some("/a/b"));
        for h in [
            "torrents.example.com",
            "example.com:8742",
            "other.example",
            "localhost:8742",
        ] {
            assert_eq!(of(h), None, "{h}");
        }
    }

    #[test]
    fn paths_that_cannot_work_are_refused() {
        for bad in [
            "https://example.com/s",
            "https://example.com/api/torrents",
            "https://example.com/metrics",
            "https://example.com/a//b",
            "https://example.com/a%22b",
            "https://example.com/a;b",
        ] {
            assert!(paths(&[bad]).is_err(), "{bad}");
        }
        assert!(paths(&["https://example.com/apis/s"]).is_ok());
    }

    #[test]
    fn the_path_comes_off_once_and_only_whole() {
        let p = paths(&["https://example.com/torrents"]).unwrap();
        let strip = |host: &str, uri: &str| {
            let req = Request::builder().uri(uri).header("host", host);
            let req = p.strip(req.body(Body::empty()).unwrap());
            let based = req.extensions().get::<Base>().is_some();
            (req.uri().to_string(), based)
        };
        for (sent, routed) in [
            ("/torrents", "/"),
            ("/torrents?x=1", "/?x=1"),
            ("/torrents/", "/"),
            ("/torrents/s/tv/api/v1/info?x=/", "/s/tv/api/v1/info?x=/"),
            // The proxy took it off.
            ("/api/v1/info", "/api/v1/info"),
            ("/torrents2/x", "/torrents2/x"),
        ] {
            assert_eq!(strip("example.com", sent), (routed.to_owned(), true));
        }
        let same = ("/torrents/x".to_owned(), false);
        assert_eq!(strip("localhost:8742", "/torrents/x"), same);
    }

    #[test]
    fn the_page_finds_its_files_and_its_path() {
        let page = r#"<html><head><script src="/assets/a.js"></script><link href="/b.css"></head>"#;
        let page = under(page, "/torrents");
        assert!(page.contains(r#"src="/torrents/assets/a.js""#));
        assert!(page.contains(r#"href="/torrents/b.css""#));
        assert!(page.contains(r#"<meta name="apitorrent-base" content="/torrents" />"#));
    }
}
