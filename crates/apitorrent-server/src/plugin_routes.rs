//! `/api/v1/plugins`: plugin management, and the plugins' own routes.
//!
//! Management sits under `/plugins` and `/plugins/{id}`, with actions under
//! `/plugins/{id}/-/…` (the `-` segment can't start a plugin route). Everything else under
//! `/plugins/{id}/` belongs to the plugin.
//!
//! Who may do what, on top of the general rules in `authn` (a credential for everything,
//! one that may write for anything but `GET`):
//!
//! - **Management is the server admins'.** Plugins run code inside the daemon. A space's
//!   admins may list the plugins (to find their space's), and read and change the
//!   settings and logs of a space-aware plugin's instance in their space; shared plugins
//!   are read-only to them, and so are the settings of one that they could open the server's
//!   own network with.
//! - **Installing, approving and uninstalling need a browser session with recent
//!   authentication**, as creating an API token does: approving grants privileges, and
//!   uninstalling deletes the plugin's data. Each is recorded in the security audit log.
//! - **Enabling, disabling and settings** take any admin credential that may write, so a
//!   script with a full-scope token can switch a misbehaving plugin off.
//! - **Plugin routes** are open to any signed-in user (viewers only for `GET`), and the
//!   plugin learns who called. It never sees the caller's cookies or `Authorization`
//!   header, and its responses can't set cookies or loosen the page's security policy:
//!   they are served sandboxed, so a plugin can't run script as this origin.
//! - **Routes a plugin authenticates itself** (`"auth": "plugin"`, `api-compat` plugins
//!   only) take requests without sign-in. The plugin sees the request's cookies other than
//!   apitorrent's session cookies, and may set cookies of its own, host-only and never
//!   named like apitorrent's. Everything else about them is as above.

use apitorrent_text::text;
use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, OriginalUri, Path, Query, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_auth::Principal;
use apitorrent_plugin_api::{
    ApprovePluginRequest, InstallPluginResponse, PluginBundle, PluginCaller, PluginError,
    PluginHttpRequest, PluginInfo, PluginLogEntry, PluginService, PluginSettings,
    PutPluginSettingsRequest,
};

use crate::authn::{RequestCtx, is_session_cookie};
use crate::routes::error;
use crate::{AppState, AuthMode};

/// Plugin responses get this policy whatever they ask for: an opaque origin with nothing
/// allowed to load, so HTML from a plugin can't act as this site.
const PLUGIN_CSP: &str = "sandbox; default-src 'none'; frame-ancestors 'none'";

/// The largest request body handed to a plugin route.
const MAX_PLUGIN_BODY: usize = 8 * 1024 * 1024;

// What each plugin serves is its own to describe.
#[allow(clippy::disallowed_methods, reason = "not in the OpenAPI document")]
pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(list, install))
        .routes(routes!(detail, uninstall))
        .routes(routes!(approve))
        .routes(routes!(enable))
        .routes(routes!(disable))
        .routes(routes!(logs))
        .routes(routes!(settings, put_settings))
        .route("/plugins/{id}/-/{*rest}", axum::routing::any(no_action))
        .route("/plugins/{id}/{*rest}", axum::routing::any(plugin_route))
}

/// A plugin error, or a refusal, as an HTTP response.
/// Boxed: a `Response` is large, and these travel through `Result`s.
pub(crate) struct Failure(Box<Response>);

impl From<PluginError> for Failure {
    fn from(e: PluginError) -> Self {
        let status = match &e {
            PluginError::NotFound | PluginError::NoRoute => StatusCode::NOT_FOUND,
            PluginError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            PluginError::Conflict(_) => StatusCode::CONFLICT,
            PluginError::NotRunning(_) => StatusCode::SERVICE_UNAVAILABLE,
            PluginError::Timeout => StatusCode::GATEWAY_TIMEOUT,
            PluginError::Unauthenticated => StatusCode::UNAUTHORIZED,
            PluginError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = if status == StatusCode::INTERNAL_SERVER_ERROR {
            tracing::error!(error = %e, "plugin request failed");
            text!("internal error")
        } else {
            e.text()
        };
        Self(Box::new(error(status, e.code(), message).into_response()))
    }
}

impl From<apitorrent_auth::AuthError> for Failure {
    fn from(e: apitorrent_auth::AuthError) -> Self {
        Self(Box::new(crate::auth_routes::Failure(e).into_response()))
    }
}

impl Failure {
    fn from_response(r: Response) -> Self {
        Self(Box::new(r))
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        *self.0
    }
}

type PluginResult<T> = Result<T, Failure>;

fn service(s: &AppState) -> PluginResult<&dyn PluginService> {
    s.plugins.as_deref().ok_or_else(|| {
        Failure::from_response(
            error(
                StatusCode::SERVICE_UNAVAILABLE,
                "plugins_disabled",
                text!("plugins are turned off on this server (--no-plugins)"),
            )
            .into_response(),
        )
    })
}

fn principal(ctx: &RequestCtx) -> PluginResult<&Principal> {
    ctx.principal.as_ref().ok_or_else(|| {
        Failure::from_response(
            error(
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                text!("sign in first"),
            )
            .into_response(),
        )
    })
}

fn admin(ctx: &RequestCtx) -> PluginResult<&Principal> {
    let p = principal(ctx)?;
    if p.server_admin() {
        Ok(p)
    } else {
        Err(Failure::from_response(
            error(
                StatusCode::FORBIDDEN,
                "admin_only",
                text!("only an admin can manage plugins"),
            )
            .into_response(),
        ))
    }
}

/// An admin's browser session that signed in recently (or the no-auth local admin).
fn recent_admin<'c>(s: &AppState, ctx: &'c RequestCtx) -> PluginResult<&'c Principal> {
    let p = admin(ctx)?;
    if let AuthMode::Enabled(auth) = &s.auth {
        auth.require_recent(p)?;
    }
    Ok(p)
}

fn audit(s: &AppState, ctx: &RequestCtx, p: &Principal, kind: &str, detail: &str) {
    if let AuthMode::Enabled(auth) = &s.auth {
        auth.audit(kind, p, &ctx.meta, detail);
    }
}

/// A server admin, or an admin of the request's space (who may look at the plugins).
fn admin_here(ctx: &RequestCtx) -> PluginResult<&Principal> {
    match &ctx.space {
        Some(here) if here.role == apitorrent_types::spaces::SpaceRole::Admin => principal(ctx),
        _ => admin(ctx),
    }
}

/// The installed plugins.
///
/// Server admins, and admins of the space.
#[utoipa::path(
    get,
    path = "/plugins",
    operation_id = "listPlugins",
    tag = "Plugins",
    responses((status = 200, body = Vec<PluginInfo>))
)]
async fn list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> PluginResult<Json<Vec<PluginInfo>>> {
    admin_here(&ctx)?;
    let plugins = service(&s)?.list().into_iter();
    Ok(Json(plugins.map(PluginInfo::localized).collect()))
}

/// One plugin.
///
/// Server admins, and admins of the space.
#[utoipa::path(
    get,
    path = "/plugins/{id}",
    operation_id = "getPlugin",
    tag = "Plugins",
    responses((status = 200, body = PluginInfo))
)]
async fn detail(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> PluginResult<Json<PluginInfo>> {
    admin_here(&ctx)?;
    Ok(Json(service(&s)?.get(&id)?.localized()))
}

/// Install a plugin.
///
/// Server admins only, in a browser session with a recent sign-in. It doesn't run until it is
/// approved.
#[utoipa::path(
    post,
    path = "/plugins",
    operation_id = "installPlugin",
    tag = "Plugins",
    responses((status = 201, body = InstallPluginResponse))
)]
async fn install(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(bundle): Json<PluginBundle>,
) -> PluginResult<(StatusCode, Json<InstallPluginResponse>)> {
    let p = recent_admin(&s, &ctx)?;
    let what = format!("{} {}", bundle.manifest.id, bundle.manifest.version);
    let mut r = service(&s)?.install(bundle).await?;
    r.plugin = r.plugin.localized();
    audit(&s, &ctx, p, "plugin_installed", &what);
    Ok((StatusCode::CREATED, Json(r)))
}

/// Approve what a plugin asks for.
///
/// Server admins only, in a browser session with a recent sign-in.
#[utoipa::path(
    post,
    path = "/plugins/{id}/-/approve",
    operation_id = "approvePlugin",
    tag = "Plugins",
    responses((status = 200, body = PluginInfo))
)]
async fn approve(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Json(req): Json<ApprovePluginRequest>,
) -> PluginResult<Json<PluginInfo>> {
    let p = recent_admin(&s, &ctx)?;
    let info = service(&s)?
        .approve(id.clone(), req.version.clone())
        .await?;
    let granted = serde_json::to_string(&info.granted).unwrap_or_default();
    audit(
        &s,
        &ctx,
        p,
        "plugin_approved",
        &format!("{id} {}: {granted}", req.version),
    );
    Ok(Json(info.localized()))
}

async fn set_enabled(
    s: &AppState,
    ctx: &RequestCtx,
    id: String,
    enabled: bool,
) -> PluginResult<Json<PluginInfo>> {
    let p = admin(ctx)?;
    let info = service(s)?.set_enabled(id.clone(), enabled).await?;
    let kind = if enabled {
        "plugin_enabled"
    } else {
        "plugin_disabled"
    };
    audit(s, ctx, p, kind, &id);
    Ok(Json(info.localized()))
}

/// Turn a plugin on.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/plugins/{id}/-/enable",
    operation_id = "enablePlugin",
    tag = "Plugins",
    responses((status = 200, body = PluginInfo))
)]
async fn enable(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> PluginResult<Json<PluginInfo>> {
    set_enabled(&s, &ctx, id, true).await
}

/// Turn a plugin off.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/plugins/{id}/-/disable",
    operation_id = "disablePlugin",
    tag = "Plugins",
    responses((status = 200, body = PluginInfo))
)]
async fn disable(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> PluginResult<Json<PluginInfo>> {
    set_enabled(&s, &ctx, id, false).await
}

/// Uninstall a plugin, and delete its data.
///
/// Server admins only, in a browser session with a recent sign-in.
#[utoipa::path(
    delete,
    path = "/plugins/{id}",
    operation_id = "uninstallPlugin",
    tag = "Plugins",
    responses((status = 204))
)]
async fn uninstall(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> PluginResult<StatusCode> {
    let p = recent_admin(&s, &ctx)?;
    service(&s)?.uninstall(id.clone()).await?;
    audit(&s, &ctx, p, "plugin_uninstalled", &id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct LogsQuery {
    /// Only lines after this one, by its `seq`.
    after: Option<u64>,
}

/// A space-aware plugin's instance in the request's space is its admins'; anything else
/// about a plugin is the server admins'.
fn instance_admin<'c>(s: &AppState, ctx: &'c RequestCtx, id: &str) -> PluginResult<&'c Principal> {
    let aware = s.plugins.as_deref().is_some_and(|p| p.space_aware(id));
    match &ctx.space {
        Some(here) if aware && here.role == apitorrent_types::spaces::SpaceRole::Admin => {
            principal(ctx)
        }
        _ => admin(ctx),
    }
}

fn space_of(ctx: &RequestCtx) -> apitorrent_types::spaces::SpaceId {
    ctx.space
        .as_ref()
        .map_or(apitorrent_types::spaces::DEFAULT_SPACE, |h| h.id)
}

/// A plugin's log.
///
/// Server admins; for a plugin that runs in each space, the space's admins too.
#[utoipa::path(
    get,
    path = "/plugins/{id}/-/logs",
    operation_id = "getPluginLogs",
    tag = "Plugins",
    params(LogsQuery),
    responses((status = 200, body = Vec<PluginLogEntry>))
)]
async fn logs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Query(q): Query<LogsQuery>,
) -> PluginResult<Json<Vec<PluginLogEntry>>> {
    instance_admin(&s, &ctx, &id)?;
    Ok(Json(service(&s)?.logs(&id, space_of(&ctx), q.after)?))
}

/// A plugin's settings.
///
/// Secrets are left out. Server admins; for a plugin that runs in each space, the space's
/// admins too.
#[utoipa::path(
    get,
    path = "/plugins/{id}/-/settings",
    operation_id = "getPluginSettings",
    tag = "Plugins",
    responses((status = 200, body = PluginSettings))
)]
async fn settings(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> PluginResult<Json<PluginSettings>> {
    instance_admin(&s, &ctx, &id)?;
    Ok(Json(service(&s)?.settings(&id, space_of(&ctx))?))
}

/// Change a plugin's settings.
///
/// Server admins; for a plugin that runs in each space, the space's admins too, unless its
/// settings can open the server's own network to it. A secret in a list comes as an object
/// that stands for it: send that back to keep the secret, or null to remove it.
#[utoipa::path(
    put,
    path = "/plugins/{id}/-/settings",
    operation_id = "setPluginSettings",
    tag = "Plugins",
    responses((status = 200, body = PluginSettings))
)]
async fn put_settings(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Json(req): Json<PutPluginSettingsRequest>,
) -> PluginResult<Json<PluginSettings>> {
    let service = service(&s)?;
    let p = if service.reaches_local_network(&id) {
        admin(&ctx)?
    } else {
        instance_admin(&s, &ctx, &id)?
    };
    let r = service
        .set_settings(id.clone(), space_of(&ctx), req.values)
        .await?;
    audit(&s, &ctx, p, "plugin_settings_changed", &id);
    Ok(Json(r))
}

async fn no_action() -> Response {
    error(
        StatusCode::NOT_FOUND,
        "not_found",
        text!("no such plugin action"),
    )
    .into_response()
}

/// Request headers a plugin never sees.
const HIDDEN_REQUEST_HEADERS: &[&str] = &[
    "cookie",
    "authorization",
    "proxy-authorization",
    "x-forwarded-for",
    "x-forwarded-proto",
    "x-real-ip",
    "forwarded",
];

/// The `Cookie` header a plugin-authenticated route sees: the request's cookies without
/// apitorrent's own session cookies. `None` when nothing is left.
fn plugin_cookies(headers: &axum::http::HeaderMap) -> Option<String> {
    let kept: Vec<&str> = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .map(str::trim)
        .filter(|pair| {
            let name = pair.split_once('=').map_or(*pair, |(k, _)| k).trim();
            !pair.is_empty() && !is_session_cookie(name)
        })
        .collect();
    (!kept.is_empty()).then(|| kept.join("; "))
}

/// Whether a plugin-authenticated route may send this `Set-Cookie`: never one named like
/// apitorrent's session cookies, and never with a `Domain` (cookies stay with this host).
fn plugin_cookie_allowed(value: &str) -> bool {
    let mut parts = value.split(';');
    let name = parts
        .next()
        .and_then(|p| p.split_once('='))
        .map(|(k, _)| k.trim());
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return false;
    };
    let domain = parts.any(|a| {
        a.split_once('=')
            .map_or(a, |(k, _)| k)
            .trim()
            .eq_ignore_ascii_case("domain")
    });
    !is_session_cookie(name) && !domain
}

/// A plugin's `Set-Cookie` where the server is under a path. The plugin knows nothing of that,
/// so the path goes in front of its cookie's.
fn cookie_below(base: &str, value: &str) -> String {
    let parts: Vec<String> = value
        .split(';')
        .map(|part| match part.split_once('=') {
            Some((k, path)) if k.trim().eq_ignore_ascii_case("path") && path.starts_with('/') => {
                format!("{k}={base}{}", path.trim_end().trim_end_matches('/'))
            }
            _ => part.to_owned(),
        })
        .collect();
    parts.join(";")
}

/// Response headers a plugin can't set: cookies, hop-by-hop headers, and the security
/// headers the server sets itself.
fn allowed_response_header(name: &str) -> bool {
    !matches!(
        name,
        "set-cookie"
            | "connection"
            | "keep-alive"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "content-security-policy"
            | "content-security-policy-report-only"
            | "x-frame-options"
            | "strict-transport-security"
            | "cross-origin-opener-policy"
            | "access-control-allow-origin"
            | "access-control-allow-credentials"
    )
}

async fn plugin_route(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path((id, rest)): Path<(String, String)>,
    OriginalUri(original): OriginalUri,
    req: Request,
) -> PluginResult<Response> {
    let who = if ctx.plugin_auth {
        ctx.principal.as_ref()
    } else {
        Some(principal(&ctx)?)
    };
    let writer = ctx
        .space
        .as_ref()
        .is_some_and(|h| h.role >= apitorrent_types::spaces::SpaceRole::User);
    let caller = who.map(|who| PluginCaller {
        user_id: who.user.id.clone(),
        user_name: who.user.name.clone(),
        role: who.user.role,
        may_write: who.may_write() && (writer || ctx.space.is_none()),
    });
    let method = req.method().as_str().to_owned();
    let query = req.uri().query().map(str::to_owned);
    let asked = original
        .path_and_query()
        .map_or("/", axum::http::uri::PathAndQuery::as_str);
    // The proxy may have taken the path off already.
    let below = asked.strip_prefix(&*ctx.base);
    let asked = below.filter(|p| p.starts_with('/')).unwrap_or(asked);
    let url = format!("{}{asked}", ctx.here());
    let mut headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .filter(|(k, _)| !HIDDEN_REQUEST_HEADERS.contains(&k.as_str()))
        .filter_map(|(k, v)| Some((k.as_str().to_owned(), v.to_str().ok()?.to_owned())))
        .collect();
    if ctx.plugin_auth
        && let Some(cookies) = plugin_cookies(req.headers())
    {
        headers.push(("cookie".to_owned(), cookies));
    }
    let body: Bytes = axum::body::to_bytes(req.into_body(), MAX_PLUGIN_BODY)
        .await
        .map_err(|_| {
            Failure::from_response(
                error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_large",
                    text!("plugin request bodies are limited to 8 MiB"),
                )
                .into_response(),
            )
        })?;
    let r = service(&s)?
        .http(
            id,
            PluginHttpRequest {
                method,
                path: format!("/{rest}"),
                query,
                url,
                headers,
                body: body.to_vec(),
                caller,
                space: space_of(&ctx),
            },
        )
        .await?;
    let mut resp = Response::new(Body::from(r.body));
    *resp.status_mut() = StatusCode::from_u16(r.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let out = resp.headers_mut();
    for (k, v) in r.headers {
        let k = k.to_ascii_lowercase();
        let cookie = ctx.plugin_auth && k == "set-cookie" && plugin_cookie_allowed(&v);
        if !allowed_response_header(&k) && !cookie {
            continue;
        }
        let v = if cookie && !ctx.base.is_empty() {
            cookie_below(&ctx.base, &v)
        } else {
            v
        };
        if let (Ok(name), Ok(value)) = (HeaderName::try_from(k), HeaderValue::try_from(v)) {
            out.append(name, value);
        }
    }
    out.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PLUGIN_CSP),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}
