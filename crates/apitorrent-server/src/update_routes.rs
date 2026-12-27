//! `/api/v1/system/update`: the daemon's own updates. Admins only.
//!
//! - `GET /system/update`: the last check's result, the settings and whether this build
//!   can install.
//! - `POST /system/update/check`: check now.
//! - `POST /system/update/install`: download, verify and swap in the latest release, then
//!   restart. Answers `202 Accepted` once the new binary is in place. The daemon restarts when
//!   nobody is watching or downloading a file, so clients poll `/info` for the new version.
//! - `POST /system/update/restart`: restart into it now, whoever is watching.
//! - `PUT /system/update/settings`: the daily check and automatic installs.
//!
//! Installing is recorded in the security audit log. The service (the daemon's updater)
//! does the verifying: a signature by the compiled-in key, a newer version, a matching
//! SHA-256. A server without one (the desktop app's in-process server, whose updates come
//! with the app) answers `updates_unavailable`.
//!
//! `GET /health/restart` is for `apitorrentd ready-to-restart`, which asks for a script that
//! replaces the daemon. It works without an updater.

use apitorrent_text::{Text, text};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Extension, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_auth::Principal;
use apitorrent_core::in_use::NotYet;
use apitorrent_types::auth::Role;
use apitorrent_types::update::{MayRestart, UpdateSettings, UpdateStatus};

use crate::authn::RequestCtx;
use crate::routes::error;
use crate::{AppState, AuthMode};

pub type UpdateFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Why an update call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateFailure {
    /// A machine-readable code, such as `update_bad_signature`.
    pub code: String,
    pub message: Text,
    /// Busy (`409`), disabled (`403`), or something else (`502`, a failure upstream or
    /// on disk).
    pub kind: UpdateFailureKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateFailureKind {
    Busy,
    Disabled,
    Failed,
}

/// The daemon's updater, as the server sees it.
pub trait UpdateService: Send + Sync + 'static {
    fn status(&self) -> UpdateStatus;
    fn check(&self) -> UpdateFuture<Result<UpdateStatus, UpdateFailure>>;
    /// Install the latest release. Resolves once the new binary is in place; the service then
    /// restarts the daemon by itself, when nobody is watching or downloading a file.
    fn install(&self) -> UpdateFuture<Result<UpdateStatus, UpdateFailure>>;
    /// Restart into the installed update without waiting for that.
    fn restart_now(&self) -> Result<UpdateStatus, UpdateFailure>;
    fn set_settings(&self, settings: UpdateSettings) -> Result<UpdateStatus, UpdateFailure>;
}

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(status))
        .routes(routes!(check))
        .routes(routes!(install))
        .routes(routes!(restart))
        .routes(routes!(settings))
}

/// A refusal or failure. Boxed: a `Response` is large, and these travel through `Result`s.
struct Refusal(Box<Response>);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        *self.0
    }
}

impl From<UpdateFailure> for Refusal {
    fn from(f: UpdateFailure) -> Self {
        Self(Box::new(f.into_response()))
    }
}

fn refuse(status: StatusCode, code: &str, message: Text) -> Refusal {
    Refusal(Box::new(error(status, code, message).into_response()))
}

impl IntoResponse for UpdateFailure {
    fn into_response(self) -> Response {
        let status = match self.kind {
            UpdateFailureKind::Busy => StatusCode::CONFLICT,
            UpdateFailureKind::Disabled => StatusCode::FORBIDDEN,
            UpdateFailureKind::Failed => StatusCode::BAD_GATEWAY,
        };
        error(status, &self.code, self.message).into_response()
    }
}

fn admin(ctx: &RequestCtx) -> Result<&Principal, Refusal> {
    let p = ctx.principal.as_ref().ok_or_else(|| {
        refuse(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            text!("sign in first"),
        )
    })?;
    if p.user.role == Role::Admin {
        Ok(p)
    } else {
        Err(refuse(
            StatusCode::FORBIDDEN,
            "admin_only",
            text!("only an admin can manage updates"),
        ))
    }
}

fn service(s: &AppState) -> Result<&dyn UpdateService, Refusal> {
    s.updates.as_deref().ok_or_else(|| {
        refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "updates_unavailable",
            text!("this server doesn't update itself"),
        )
    })
}

fn audit(s: &AppState, ctx: &RequestCtx, p: &Principal, kind: &str, detail: &str) {
    if let AuthMode::Enabled(auth) = &s.auth {
        auth.audit(kind, p, &ctx.meta, detail);
    }
}

/// Whether a newer version is out.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/system/update",
    operation_id = "getUpdate",
    tag = "Updates",
    responses((status = 200, body = UpdateStatus))
)]
async fn status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Result<Json<UpdateStatus>, Refusal> {
    admin(&ctx)?;
    Ok(Json(service(&s)?.status()))
}

/// Check for a newer version now.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/system/update/check",
    operation_id = "checkForUpdate",
    tag = "Updates",
    responses((status = 200, body = UpdateStatus))
)]
async fn check(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Result<Json<UpdateStatus>, Refusal> {
    admin(&ctx)?;
    let svc = service(&s)?;
    svc.check().await.map(Json).map_err(Refusal::from)
}

/// Install the newest version, and restart.
///
/// Server admins only. Its signature is checked first. The server restarts once nobody has
/// watched or downloaded a file from it for ten minutes, which can be a moment after the answer.
/// After a day, the next moment when nothing is being sent will do, and an urgent security fix
/// doesn't wait at all.
#[utoipa::path(
    post,
    path = "/system/update/install",
    operation_id = "installUpdate",
    tag = "Updates",
    responses((status = 202, body = UpdateStatus))
)]
async fn install(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Result<(StatusCode, Json<UpdateStatus>), Refusal> {
    let p = admin(&ctx)?;
    let svc = service(&s)?;
    let before = svc.status();
    let target = before
        .latest
        .as_ref()
        .map_or_else(|| "the latest release".to_owned(), |r| r.version.clone());
    match svc.install().await {
        Ok(status) => {
            audit(
                &s,
                &ctx,
                p,
                "update_installed",
                &format!("{} -> {target}", before.current_version),
            );
            Ok((StatusCode::ACCEPTED, Json(status)))
        }
        Err(e) => {
            audit(
                &s,
                &ctx,
                p,
                "update_failed",
                &format!("{} -> {target}: {}", before.current_version, e.message),
            );
            Err(e.into())
        }
    }
}

/// Restart into the installed update now.
///
/// Server admins only. Whoever is watching or downloading a file is interrupted. It is refused
/// with 409 `no_update_waiting` when no installed update is waiting.
#[utoipa::path(
    post,
    path = "/system/update/restart",
    operation_id = "restartForUpdate",
    tag = "Updates",
    responses((status = 202, body = UpdateStatus))
)]
async fn restart(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Result<(StatusCode, Json<UpdateStatus>), Refusal> {
    let p = admin(&ctx)?;
    let status = service(&s)?.restart_now().map_err(Refusal::from)?;
    let to = status.waiting.as_ref().map_or("", |w| &w.version);
    audit(
        &s,
        &ctx,
        p,
        "update_restart_now",
        &format!("{} -> {to}", status.current_version),
    );
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// Choose whether to check for new versions, and install them, on its own.
///
/// Server admins only.
#[utoipa::path(
    put,
    path = "/system/update/settings",
    operation_id = "setUpdateSettings",
    tag = "Updates",
    responses((status = 200, body = UpdateStatus))
)]
async fn settings(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<UpdateSettings>,
) -> Result<Json<UpdateStatus>, Refusal> {
    let p = admin(&ctx)?;
    let status = service(&s)?.set_settings(req).map_err(Refusal::from)?;
    audit(
        &s,
        &ctx,
        p,
        "update_settings",
        &format!(
            "checkDaily={} autoInstall={}",
            req.check_daily, req.auto_install
        ),
    );
    Ok(Json(status))
}

/// The header with the key from the data directory.
pub const LOCAL_KEY: &str = "x-apitorrent-local-key";

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MayRestartQuery {
    /// How long the restart has been waiting.
    waited_seconds: u64,
}

/// `GET /health/restart`: whether a restart would interrupt nobody. Only for programs on this
/// machine that can read the data directory, and it names nobody. A stop soon after a yes is taken
/// for that restart, so TVs aren't told that the server goes.
pub(crate) async fn may_restart(
    State(s): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<MayRestartQuery>, QueryRejection>,
) -> Response {
    let key = headers.get(LOCAL_KEY).and_then(|v| v.to_str().ok());
    if !key.is_some_and(|k| s.core.is_local_key(k)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(Query(q)) = query else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let answer = match s
        .core
        .sending()
        .may_restart(Duration::from_secs(q.waited_seconds))
    {
        Ok(()) => {
            s.core.sending().restart_allowed();
            MayRestart::Yes
        }
        Err(NotYet::InUse) => MayRestart::InUse,
        Err(NotYet::JustEnded(left)) => MayRestart::JustEnded {
            seconds_left: left.as_secs().max(1),
        },
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(answer)).into_response()
}
