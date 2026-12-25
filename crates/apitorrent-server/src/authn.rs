//! Authentication for `/api/v1`: who is calling, from where, and whether they may.
//!
//! Every API request gets a [`RequestCtx`]. The caller is identified, in order, by:
//!
//! 1. `Authorization: Bearer <token>`: an API token. A bad token is a 401; there is no
//!    fallback to the cookie. (The guard skips CSRF checks for these requests: browsers
//!    never attach an `Authorization` header to a cross-site request on their own.)
//! 2. With `--insecure-no-auth-loopback`: a direct loopback request is the local admin.
//! 3. The session cookie.
//!
//! Requests from an app in the same process (see `embed`) are the machine's owner, before
//! any of that: they carry a marker no network request can. So do the requests an assistant's
//! tools make (see `mcp`), which are the assistant's own caller's.
//!
//! Everything except [`PUBLIC`] needs a caller. Writes (anything but `GET`/`HEAD`) need one
//! that may write: not a `read` token and not a viewer. A `POST` to `/mcp` isn't one: each tool
//! it uses is checked here again, by the request it makes. Under `/auth/`, the auth crate makes
//! its own, finer decisions.
//!
//! An API token may be for one part of the server only ([`purpose_allows`]). Everywhere else
//! it is refused, plugins' routes included, except on the [`PUBLIC`] endpoints.
//!
//! Then the request's space (see `space`): every signed-in request outside `/auth/` and
//! [`PUBLIC`] gets one, or a 404. Writes need the `user` role there or better, except to what
//! a person keeps for themselves ([`personal`]).
//!
//! The exception is a plugin route declared with `"auth": "plugin"` (a compatibility layer
//! whose clients sign in their own way): requests pass without a caller, and the plugin
//! checks credentials itself, with apitorrent API tokens. When the request did
//! authenticate, the plugin is still told who called. A malformed `Authorization` header
//! is ignored there rather than refused, since such clients may send their own.

use apitorrent_text::{Text, text};
use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use apitorrent_auth::{ClientMeta, Principal};
use apitorrent_plugin_api::PluginRouteAuth;
use apitorrent_types::auth::TokenPurpose;

use crate::routes::error;
use crate::{AppState, AuthMode, TrustedProxies};

/// The session cookie over HTTPS. `__Host-` makes browsers insist on `Secure`, `Path=/` and
/// no `Domain`, so no other host or plain-HTTP page can set or shadow it.
pub(crate) const SECURE_COOKIE: &str = "__Host-apitorrent-session";
/// The session cookie over plain HTTP (loopback, or a LAN with `--allow-insecure-lan`).
/// Browsers only accept `__Host-` cookies with `Secure`, and Safari refuses `Secure` cookies
/// on `http://localhost`, so plain HTTP uses an unprefixed, non-`Secure` name instead. Each
/// transport reads only its own name, so neither can stand in for the other.
pub(crate) const PLAIN_COOKIE: &str = "apitorrent-session";

/// The session cookie over HTTPS below a path (see `base_path`). A `__Host-` cookie goes to
/// everything on the host. This one goes only to where the server is, so the other things on
/// the host aren't sent it.
pub(crate) const PATH_COOKIE: &str = "__Secure-apitorrent-session";

/// Whether a cookie is a session of ours, whichever way it was set.
pub(crate) fn is_session_cookie(name: &str) -> bool {
    [SECURE_COOKIE, PATH_COOKIE, PLAIN_COOKIE]
        .iter()
        .any(|ours| name.eq_ignore_ascii_case(ours))
}

/// Endpoints that work without signing in.
const PUBLIC: &[&str] = &[
    "/info",
    "/auth/status",
    "/auth/setup/start",
    "/auth/setup/finish",
    "/auth/setup/password",
    "/auth/login/passkey/start",
    "/auth/login/passkey/finish",
    "/auth/login/password",
    "/auth/logout",
    "/auth/enroll/info",
    "/auth/enroll/start",
    "/auth/enroll/finish",
    "/auth/enroll/password",
    "/auth/devices/requests",
    "/auth/devices/poll",
    // The link that confirms a change of network interfaces: its token is the permission, and
    // it is opened where nobody is signed in yet.
    "/network/web/confirm",
];

/// Whether a path (relative to `/api/v1`) works without signing in.
pub(crate) fn is_public(path: &str) -> bool {
    PUBLIC.contains(&path) || crate::link_routes::is_link(path)
}

/// Routes that name what they act on (a space by slug, an invitation, a user) and check the
/// caller's rights there themselves: the request's own space is optional, and the caller's
/// role in it doesn't matter. A space's admin may manage its members from a page in another
/// space where they only read.
fn space_independent(path: &str) -> bool {
    ["/spaces", "/invitations", "/users", "/torrents/inspect"]
        .iter()
        .any(|p| {
            path == *p
                || path
                    .strip_prefix(p)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// Paths where a person keeps things of their own, which change nothing for anyone else: they
/// may write there in a space they may only read. A `read` token still may not.
fn personal(path: &str) -> bool {
    ["/filters", "/links"].iter().any(|p| {
        path.strip_prefix(p)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// Whether a token for `purpose` works at a path (relative to `/api/v1`). A purpose lists what
/// it allows, so a new route is refused to it until it is named here.
fn purpose_allows(purpose: TokenPurpose, method: &Method, path: &str) -> bool {
    match purpose {
        TokenPurpose::Api => true,
        TokenPurpose::Assistant => path == crate::mcp::PATH,
        TokenPurpose::Media => {
            matches!(*method, Method::GET | Method::HEAD)
                && path
                    .strip_prefix("/media/shared")
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        }
    }
}

/// Whether a request only reads. Opening the sync socket does, whether by GET (HTTP/1.1) or
/// CONNECT (h2).
fn reads(method: &Method, path: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::CONNECT) || path == crate::mcp::PATH
}

/// Endpoints a session waiting for its second factor may use.
const PENDING_OK: &[&str] = &["/auth/status", "/auth/login/password", "/auth/logout"];

#[derive(Debug, Clone)]
pub(crate) struct RequestCtx {
    pub meta: ClientMeta,
    /// The `Host` header (already checked by the guard).
    pub host: String,
    /// The path the server is under at that host (`/torrents`), or empty for its root.
    pub base: std::sync::Arc<str>,
    /// Reached us over HTTPS: built-in TLS, or a trusted proxy that says so.
    pub secure: bool,
    pub principal: Option<Principal>,
    /// The request is for a plugin route the plugin authenticates itself.
    pub plugin_auth: bool,
    /// The space the request is in, when it has one (see `space`).
    pub space: Option<crate::space::SpaceCtx>,
}

impl RequestCtx {
    pub(crate) fn cookie_name(&self) -> &'static str {
        match (self.secure, &*self.base) {
            (true, "") => SECURE_COOKIE,
            (true, _) => PATH_COOKIE,
            (false, _) => PLAIN_COOKIE,
        }
    }

    fn cookie_path(&self) -> &str {
        if self.base.is_empty() {
            "/"
        } else {
            &self.base
        }
    }

    /// The address this request came to, up to and with the path the server is under.
    pub(crate) fn here(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        format!("{scheme}://{}{}", self.host, self.base)
    }

    /// A `Set-Cookie` value for a new session.
    pub(crate) fn session_cookie(&self, secret: &str, max_age_secs: u64) -> HeaderValue {
        let secure = if self.secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{}={secret}; Path={}; HttpOnly; SameSite=Strict; Max-Age={max_age_secs}{secure}",
            self.cookie_name(),
            self.cookie_path()
        ))
        .expect("cookie values are ASCII")
    }

    pub(crate) fn clear_cookie(&self) -> HeaderValue {
        let secure = if self.secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{}=; Path={}; HttpOnly; SameSite=Strict; Max-Age=0{secure}",
            self.cookie_name(),
            self.cookie_path()
        ))
        .expect("cookie values are ASCII")
    }
}

/// `localhost`, `127.0.0.1`, `[::1]` and the like, with or without a port.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    let h = apitorrent_auth::host_without_port(host);
    let h = h.trim_start_matches('[').trim_end_matches(']');
    h == "localhost"
        || h.ends_with(".localhost")
        || h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn peer(req: &Request) -> Option<IpAddr> {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
}

/// The client's address: the peer, or for a trusted proxy the right-most untrusted address
/// in `X-Forwarded-For` (the left-most entries are whatever the client claimed).
fn client_ip(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    proxies: &TrustedProxies,
) -> Option<IpAddr> {
    let peer = peer?;
    if !proxies.contains(peer) {
        return Some(peer);
    }
    let mut chain: Vec<IpAddr> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    while let Some(ip) = chain.pop() {
        if !proxies.contains(ip) {
            return Some(ip);
        }
    }
    Some(peer)
}

fn forwarded_https(peer: Option<IpAddr>, headers: &HeaderMap, proxies: &TrustedProxies) -> bool {
    peer.is_some_and(|p| proxies.contains(p))
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"))
}

fn looks_proxied(headers: &HeaderMap) -> bool {
    ["x-forwarded-for", "forwarded", "x-real-ip"]
        .iter()
        .any(|h| headers.contains_key(*h))
}

/// The value of cookie `name`, if present. Only the first occurrence counts.
pub(crate) fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim())
}

fn bearer(headers: &HeaderMap) -> Option<Result<&str, ()>> {
    let v = headers.get(header::AUTHORIZATION)?;
    let Ok(v) = v.to_str() else {
        return Some(Err(()));
    };
    let (scheme, token) = v.split_once(' ').unwrap_or((v, ""));
    if scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty() {
        Some(Ok(token.trim()))
    } else {
        Some(Err(()))
    }
}

/// Whoever runs the app that embeds the server: the desktop app's own UI in Local mode.
fn owner() -> Principal {
    Principal {
        user: apitorrent_auth::UserInfo {
            id: "local".to_owned(),
            name: "local".to_owned(),
            display_name: "This computer".to_owned(),
            role: apitorrent_auth::Role::Admin,
            has_password: false,
        },
        credential: apitorrent_auth::Credential::Local,
    }
}

fn unauthorized(code: &str, message: Text) -> Response {
    let mut r = error(StatusCode::UNAUTHORIZED, code, message).into_response();
    r.headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    r
}

/// A WebSocket handshake: HTTP/1.1 `Upgrade: websocket`, or an HTTP/2 extended CONNECT
/// (RFC 8441), which carries no `Upgrade` header. The API serves CONNECT only for the sync
/// socket, so any CONNECT is treated as one.
pub(crate) fn is_websocket(method: &Method, headers: &HeaderMap) -> bool {
    *method == Method::CONNECT
        || headers
            .get(header::UPGRADE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
}

/// A path (relative to `/api/v1`) that belongs to a plugin's own routes, as the plugin id
/// and the path relative to the plugin's prefix (`/plugins/rss/status` is `("rss",
/// "/status")`). Management paths (`/plugins/<id>/-/…`) aren't plugin routes.
pub(crate) fn plugin_route_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("/plugins/")?;
    let slash = rest.find('/')?;
    let (id, route) = rest.split_at(slash);
    if id.is_empty() || route == "/-" || route.starts_with("/-/") {
        return None;
    }
    Some((id, route))
}

pub(crate) async fn layer(State(s): State<AppState>, mut req: Request, next: Next) -> Response {
    let full = req.uri().path();
    let path = full.strip_prefix("/api/v1").unwrap_or(full);
    let plugin_auth = s.plugins.as_deref().is_some_and(|plugins| {
        plugin_route_path(path).is_some_and(|(id, route)| {
            plugins.route_auth(id, req.method().as_str(), route) == Some(PluginRouteAuth::Plugin)
        })
    });
    let headers = req.headers();
    let peer = peer(&req);
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| {
            req.uri()
                .authority()
                .map(axum::http::uri::Authority::as_str)
        })
        .unwrap_or_default()
        .to_owned();
    let as_caller = req.extensions().get::<crate::mcp::AsCaller>().cloned();
    let for_tool = as_caller.is_some();
    let mut ctx = match as_caller {
        Some(crate::mcp::AsCaller(caller)) => RequestCtx {
            plugin_auth,
            space: None,
            ..caller
        },
        None => RequestCtx {
            meta: ClientMeta {
                ip: client_ip(peer, headers, &s.proxies),
                user_agent: headers
                    .get(header::USER_AGENT)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned),
            },
            // Built-in TLS, or a trusted proxy that terminated it.
            secure: s.tls.is_some() || forwarded_https(peer, headers, &s.proxies),
            host,
            base: req
                .extensions()
                .get::<crate::base_path::Base>()
                .map_or_else(|| "".into(), |b| b.0.clone()),
            principal: None,
            plugin_auth,
            space: None,
        },
    };
    let mut stale_cookie = false;
    let mut via_cookie = false;

    let in_process = req.extensions().get::<crate::embed::InProcess>().is_some();
    let bearer = match bearer(headers) {
        Some(Err(())) if plugin_auth => None,
        b => b,
    };
    match (&s.auth, bearer) {
        _ if for_tool => {}
        _ if in_process => ctx.principal = Some(owner()),
        (_, Some(Err(()))) => {
            return unauthorized(
                "invalid_token",
                text!("use `Authorization: Bearer <token>`"),
            );
        }
        (AuthMode::Enabled(auth), Some(Ok(token)))
            if token.starts_with(apitorrent_auth::DEVICE_PREFIX) =>
        {
            let served = s.tls.as_ref().and_then(crate::tls::TlsCtx::served_key);
            match auth.authenticate_device(token, served, &ctx.meta) {
                Ok(Some(p)) => ctx.principal = Some(p),
                Ok(None) => {
                    return unauthorized(
                        "invalid_token",
                        text!(
                            "unknown or removed device, or paired with another key of this server: \
                             pair this device again"
                        ),
                    );
                }
                Err(e) => return crate::auth_routes::Failure(e).into_response(),
            }
        }
        (AuthMode::Enabled(auth), Some(Ok(token))) => match auth.authenticate_token(token) {
            Ok(Some(p)) => ctx.principal = Some(p),
            Ok(None) => {
                return unauthorized("invalid_token", text!("unknown, expired or revoked token"));
            }
            Err(e) => return crate::auth_routes::Failure(e).into_response(),
        },
        (AuthMode::DisabledOnLoopback, _) => {
            // A local reverse proxy would make remote clients look like loopback peers, so
            // proxied requests never get the free pass.
            let direct = peer.is_some_and(|p| p.is_loopback())
                && is_loopback_host(&ctx.host)
                && !looks_proxied(headers);
            if direct {
                ctx.principal = Some(Principal::local());
            }
        }
        (AuthMode::Enabled(auth), None) => {
            if let Some(secret) = cookie(headers, ctx.cookie_name()) {
                match auth.authenticate_session(secret) {
                    Ok(Some(p)) => {
                        ctx.principal = Some(p);
                        via_cookie = true;
                    }
                    Ok(None) => stale_cookie = true,
                    Err(e) => return crate::auth_routes::Failure(e).into_response(),
                }
            }
        }
    }

    let full = req.uri().path();
    let path = full.strip_prefix("/api/v1").unwrap_or(full);
    let public = is_public(path);
    if plugin_auth
        && ctx
            .principal
            .as_ref()
            .is_some_and(Principal::pending_second_factor)
    {
        // Half signed in is not signed in; the plugin decides.
        ctx.principal = None;
    }
    let decision = match &ctx.principal {
        Some(p) if !public && !for_tool && !purpose_allows(p.purpose(), req.method(), path) => {
            Err(error(
                StatusCode::FORBIDDEN,
                "token_purpose",
                text!("this API token works only in another part of the server"),
            )
            .into_response())
        }
        _ if plugin_auth => Ok(()),
        None if public => Ok(()),
        None => Err(unauthorized("unauthenticated", text!("sign in first"))),
        Some(p) if p.pending_second_factor() && !PENDING_OK.contains(&path) && !public => {
            Err(error(
                StatusCode::FORBIDDEN,
                "second_factor_required",
                text!("enter your password to finish signing in"),
            )
            .into_response())
        }
        Some(p) => {
            let reads = reads(req.method(), path);
            let own = personal(path) && p.may_read() && !p.read_only_credential();
            if path.starts_with("/auth/")
                || (reads && p.may_read())
                || (!reads && (p.may_write() || own))
            {
                Ok(())
            } else {
                Err(error(
                    StatusCode::FORBIDDEN,
                    "read_only",
                    text!("this credential may only read"),
                )
                .into_response())
            }
        }
    };
    // A browser always sends `Origin` on a WebSocket handshake; one riding on a cookie
    // without it isn't a page of ours.
    if via_cookie && is_websocket(req.method(), headers) && !headers.contains_key(header::ORIGIN) {
        return error(
            StatusCode::FORBIDDEN,
            "cross_origin",
            text!("WebSocket requests need an Origin header"),
        )
        .into_response();
    }
    // The space, for everything but signing in and the public endpoints.
    let prefix = req
        .extensions()
        .get::<crate::space::SpacePrefix>()
        .map(|p| p.0.clone());
    let under_auth = path.starts_with("/auth/");
    #[allow(clippy::result_large_err)]
    let decision = decision.and_then(|()| {
        if public && !under_auth {
            return Ok(());
        }
        match ctx.principal.clone() {
            // Under `/auth/` a space is optional (it binds new API tokens).
            Some(p) if under_auth || space_independent(path) => {
                ctx.space = crate::space::resolve(&s, &p, prefix.as_deref(), &ctx.host).ok();
                Ok(())
            }
            Some(p) => {
                let here = crate::space::resolve(&s, &p, prefix.as_deref(), &ctx.host)?;
                let reads = reads(req.method(), path);
                // A plugin-authenticated route decides for itself (it is told `mayWrite`).
                if !reads
                    && !plugin_auth
                    && !personal(path)
                    && here.role < apitorrent_types::spaces::SpaceRole::User
                {
                    return Err(error(
                        StatusCode::FORBIDDEN,
                        "read_only",
                        text!("your role in this space may only read"),
                    )
                    .into_response());
                }
                ctx.space = Some(here);
                Ok(())
            }
            // A route the plugin authenticates: the space comes from the URL or the host,
            // and the plugin checks the credential (and its space) itself.
            None if plugin_auth && !under_auth => {
                let slug = prefix
                    .clone()
                    .or_else(|| s.space_hosts.slug_for_host(&ctx.host).map(str::to_owned));
                let space = match slug {
                    Some(slug) => s.core.space_by_slug(&slug),
                    None => s.core.space(apitorrent_types::spaces::DEFAULT_SPACE).ok(),
                };
                let Some(space) = space else {
                    return Err(error(
                        StatusCode::NOT_FOUND,
                        "no_such_space",
                        text!("no such space"),
                    )
                    .into_response());
                };
                ctx.space = Some(crate::space::SpaceCtx {
                    id: space.id,
                    slug: space.slug,
                    role: apitorrent_types::spaces::SpaceRole::Viewer,
                });
                Ok(())
            }
            None => Ok(()),
        }
    });
    let clear = stale_cookie.then(|| ctx.clear_cookie());
    let mut resp = match decision {
        Ok(()) => {
            req.extensions_mut().insert(ctx);
            next.run(req).await
        }
        Err(r) => r,
    };
    if let Some(clear) = clear
        && !resp.headers().contains_key(header::SET_COOKIE)
    {
        resp.headers_mut().insert(header::SET_COOKIE, clear);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ip_through_proxies() {
        let proxies = TrustedProxies::parse(&["10.0.0.0/8".into()]).unwrap();
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 203.0.113.9, 10.0.0.2"),
        );
        let proxy: IpAddr = "10.0.0.1".parse().unwrap();
        assert_eq!(
            client_ip(Some(proxy), &h, &proxies),
            Some("203.0.113.9".parse().unwrap())
        );
        // An untrusted peer's header is ignored.
        let other: IpAddr = "192.0.2.5".parse().unwrap();
        assert_eq!(client_ip(Some(other), &h, &proxies), Some(other));
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert!(forwarded_https(Some(proxy), &h, &proxies));
        assert!(!forwarded_https(Some(other), &h, &proxies));
    }

    #[test]
    fn cookies_and_bearer() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; apitorrent-session=xyz; b=2"),
        );
        assert_eq!(cookie(&h, PLAIN_COOKIE), Some("xyz"));
        assert_eq!(cookie(&h, SECURE_COOKIE), None);
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer apt_x"),
        );
        assert_eq!(bearer(&h), Some(Ok("apt_x")));
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic Zm9v"),
        );
        assert_eq!(bearer(&h), Some(Err(())));
    }

    #[test]
    fn purposes() {
        let get = |purpose, path| purpose_allows(purpose, &Method::GET, path);
        for path in ["/torrents", "/sync", "/metrics", "/plugins/qb/x", "/mcp"] {
            assert!(get(TokenPurpose::Api, path), "{path}");
        }
        assert!(get(TokenPurpose::Assistant, "/mcp"));
        for path in ["/torrents", "/sync", "/metrics", "/plugins/qb/x", "/mcp/x"] {
            assert!(!get(TokenPurpose::Assistant, path), "{path}");
        }
        for path in ["/media/shared", "/media/shared/a.b/content"] {
            assert!(get(TokenPurpose::Media, path), "{path}");
            assert!(!purpose_allows(TokenPurpose::Media, &Method::POST, path));
        }
        for path in ["/media/status", "/media/sharedx", "/torrents", "/mcp"] {
            assert!(!get(TokenPurpose::Media, path), "{path}");
        }
    }

    #[test]
    fn plugin_route_paths() {
        assert_eq!(
            plugin_route_path("/plugins/rss/status"),
            Some(("rss", "/status"))
        );
        assert_eq!(
            plugin_route_path("/plugins/qb/api/v2/auth/login"),
            Some(("qb", "/api/v2/auth/login"))
        );
        assert_eq!(plugin_route_path("/plugins/rss/"), Some(("rss", "/")));
        for not in [
            "/plugins/rss",
            "/plugins",
            "/plugins/rss/-/logs",
            "/plugins/rss/-",
            "/plugins//x",
            "/torrents/x",
        ] {
            assert_eq!(plugin_route_path(not), None, "{not}");
        }
    }

    #[test]
    fn space_independent_paths() {
        for p in [
            "/spaces",
            "/spaces/tv/members",
            "/invitations/x",
            "/users",
            "/users/a/recovery",
        ] {
            assert!(space_independent(p), "{p}");
        }
        for p in ["/space", "/spacesx", "/torrents", "/usersx", "/"] {
            assert!(!space_independent(p), "{p}");
        }
    }

    #[test]
    fn loopback_hosts() {
        for h in [
            "localhost",
            "localhost:8742",
            "127.0.0.1:1",
            "[::1]:8742",
            "app.localhost",
        ] {
            assert!(is_loopback_host(h), "{h}");
        }
        for h in ["example.com", "192.168.1.2", "localhost.evil.com"] {
            assert!(!is_loopback_host(h), "{h}");
        }
    }
}
