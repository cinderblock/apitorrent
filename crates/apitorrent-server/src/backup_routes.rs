//! Backups of the server: making, downloading, and restoring them. Server admins only: a backup
//! holds every space's tracker passkeys, and everyone's password hashes and sessions.

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt as _;

use apitorrent_auth::Auth;
use apitorrent_auth::backup::SavedUser;
use apitorrent_auth::saved_access::Ids;
use apitorrent_core::CoreError;
use apitorrent_core::backup::{BackupSources, BackupUsers, IdsHere};
use apitorrent_types::backup::{
    MakeBackupRequest, PreviewRestoreRequest, RestoreMore, RestoreRequest, RestoreUser,
    UnlockBackupRequest,
};
use apitorrent_types::spaces::SpaceId;
use serde_json::Value;

use crate::authn::RequestCtx;
use crate::download::{file_body, save_as};
use crate::openapi::Binary;
use crate::routes::{Failure, error};
use crate::space::server_admin;
use crate::{AppState, AuthMode, ServerConfig};

/// Written to the disk at a time.
const CHUNK: usize = 1024 * 1024;

struct Users(Auth);

/// A user as the backup has them. `Err` for one this version can't read.
fn saved(user: &Value) -> Result<SavedUser, String> {
    serde_json::from_value(user.clone()).map_err(|e| format!("this version can't read them: {e}"))
}

fn ids_of(here: &IdsHere) -> Ids<'_> {
    Ids {
        users: &here.users,
        spaces: &here.spaces,
    }
}

impl BackupUsers for Users {
    fn export(&self) -> Result<Vec<Value>, String> {
        let users = self.0.users_to_save().map_err(|e| e.to_string())?;
        Ok(users
            .into_iter()
            .map(|u| serde_json::to_value(u).expect("a user serializes"))
            .collect())
    }

    fn preview(&self, users: &[Value]) -> Result<Vec<RestoreUser>, String> {
        users
            .iter()
            .map(|u| match saved(u) {
                Ok(u) => self.0.preview_saved_user(&u).map_err(|e| e.to_string()),
                Err(problem) => {
                    let text = |k: &str| u[k].as_str().unwrap_or_default().to_owned();
                    Ok(RestoreUser {
                        name: text("name"),
                        display_name: text("displayName"),
                        server_admin: u["role"] == "admin",
                        disabled: u["disabled"] == true,
                        here: false,
                        problem: Some(problem),
                    })
                }
            })
            .collect()
    }

    fn add(&self, user: &Value, spaces: &HashMap<SpaceId, SpaceId>) -> Result<bool, String> {
        self.0
            .add_saved_user(&saved(user)?, spaces)
            .map_err(|e| e.to_string())
    }

    fn ids(&self, users: &[Value]) -> Result<HashMap<String, String>, String> {
        let text = |u: &Value, k: &str| u[k].as_str().map(ToOwned::to_owned);
        let users = users
            .iter()
            .filter_map(|u| Some((text(u, "id")?, text(u, "name")?)));
        self.0.ids_of_saved_users(users).map_err(|e| e.to_string())
    }

    fn export_access(&self) -> Result<Value, String> {
        self.0.access_to_save().map_err(|e| e.to_string())
    }

    fn add_access(
        &self,
        access: &Value,
        ids: &IdsHere,
        dry: bool,
    ) -> Result<Vec<RestoreMore>, String> {
        self.0
            .add_saved_access(access, ids_of(ids), dry)
            .map_err(|e| e.to_string())
    }

    fn export_log(&self) -> Result<Value, String> {
        self.0.log_to_save().map_err(|e| e.to_string())
    }

    fn add_log(&self, log: &Value, ids: &IdsHere, dry: bool) -> Result<RestoreMore, String> {
        self.0
            .add_saved_log(log, ids_of(ids), dry)
            .map_err(|e| e.to_string())
    }
}

/// Where backups of this server get its users and plugins.
pub(crate) fn sources(config: &ServerConfig) -> BackupSources {
    BackupSources {
        users: match &config.auth {
            AuthMode::Enabled(auth) => Some(Arc::new(Users(auth.clone()))),
            AuthMode::DisabledOnLoopback => None,
        },
        plugins: config.plugins.as_ref().map(Arc::downgrade),
    }
}

/// The backups on the server, and how far a restore is.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/backups",
    operation_id = "listBackups",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::backup::Backups))
)]
pub(crate) async fn list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.backups().await).into_response()
}

/// Make a backup, in the background.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/backups",
    operation_id = "makeBackup",
    tag = "Trash and backups",
    request_body(content = Option<MakeBackupRequest>),
    responses((status = 202))
)]
pub(crate) async fn make(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    req: Option<Json<MakeBackupRequest>>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.start_backup(req.unwrap_or_default().0) {
        Ok(()) => StatusCode::ACCEPTED.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// A backup's file.
///
/// Server admins only, and not with a credential that may only read: a backup holds secrets.
/// An encrypted one, `.zip.age`, is a file of the `age` program.
#[utoipa::path(
    get,
    path = "/backups/{name}",
    operation_id = "downloadBackup",
    tag = "Trash and backups",
    responses((status = 200, content(
        (Binary = "application/zip"),
        (Binary = "application/octet-stream"),
    )))
)]
pub(crate) async fn download(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(name): Path<String>,
) -> Response {
    match server_admin(&ctx) {
        Ok(p) if p.may_write() => {}
        Ok(_) => {
            return error(
                StatusCode::FORBIDDEN,
                "read_only",
                "this credential may only read, and a backup holds secrets",
            )
            .into_response();
        }
        Err(e) => return e.into_response(),
    }
    match s.core.open_backup(&name).await {
        Ok(file) => {
            let zip = std::path::Path::new(&name)
                .extension()
                .is_some_and(|e| e == "zip");
            let kind = if zip {
                "application/zip"
            } else {
                "application/octet-stream"
            };
            save_as(&name, kind, file_body(file))
        }
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Delete a backup.
///
/// Server admins only.
#[utoipa::path(
    delete,
    path = "/backups/{name}",
    operation_id = "deleteBackup",
    tag = "Trash and backups",
    responses((status = 204))
)]
pub(crate) async fn delete(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(name): Path<String>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.delete_backup(&name).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Open a backup on the server, and see what restoring it would do.
///
/// Server admins only. Nothing changes yet. An encrypted one that the saved passphrase doesn't
/// open has to be unlocked first.
#[utoipa::path(
    post,
    path = "/backups/{name}/open",
    operation_id = "openBackup",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::backup::OpenedBackup))
)]
pub(crate) async fn open(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(name): Path<String>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let read = async { s.core.read_backup(s.core.open_backup(&name).await?).await };
    match read.await {
        Ok(opened) => Json(opened).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Send a backup, and see what restoring it would do.
///
/// Server admins only. Nothing changes yet. An encrypted one that the saved passphrase doesn't
/// open has to be unlocked first.
#[utoipa::path(
    post,
    path = "/backups/upload",
    operation_id = "uploadBackup",
    tag = "Trash and backups",
    request_body(content = Binary, content_type = "application/zip"),
    responses((status = 200, body = apitorrent_types::backup::OpenedBackup))
)]
pub(crate) async fn upload(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    body: Body,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let file = match receive(&s, body).await {
        Ok(f) => f,
        Err(e) => return Failure::from(e).into_response(),
    };
    match s.core.read_backup(file).await {
        Ok(opened) => Json(opened).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Decrypt the opened backup, and see what restoring it would do.
///
/// Server admins only. Nothing changes yet.
#[utoipa::path(
    post,
    path = "/backups/unlock",
    operation_id = "unlockBackup",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::backup::OpenedBackup))
)]
pub(crate) async fn unlock(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<UnlockBackupRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.unlock_backup(req).await {
        Ok(opened) => Json(opened).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Write a request's body to a temporary file, a piece at a time.
async fn receive(s: &AppState, body: Body) -> Result<std::fs::File, CoreError> {
    let upload = s.core.backup_upload().await?;
    // Its name goes when `upload` does; this handle keeps the file until it was read.
    let mut file = upload.reopen()?;
    let mut pending = Vec::new();
    let mut body = body.into_data_stream();
    loop {
        let more = match body.next().await {
            Some(Ok(bytes)) => {
                pending.extend_from_slice(&bytes);
                true
            }
            Some(Err(_)) => {
                return Err(CoreError::InvalidRequest(
                    "the backup didn't arrive whole".into(),
                ));
            }
            None => false,
        };
        if pending.len() >= CHUNK || !more {
            let bytes = std::mem::take(&mut pending);
            file = tokio::task::spawn_blocking(move || file.write_all(&bytes).map(|()| file))
                .await
                .expect("writing an upload panicked")?;
        }
        if !more {
            break;
        }
    }
    Ok(upload.reopen()?)
}

/// What restoring the opened backup would do, with folders in other places.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/backups/preview",
    operation_id = "previewRestore",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::backup::RestorePreview))
)]
pub(crate) async fn preview(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<PreviewRestoreRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.preview_restore(req).await {
        Ok(preview) => Json(preview).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Restore the opened backup, in the background.
///
/// Server admins only. With `users`, `access`, or `signInLog`, only from a browser or the
/// desktop app, and soon after signing in: it lets people in, or changes what is known of who
/// came in.
#[utoipa::path(
    post,
    path = "/backups/restore",
    operation_id = "restoreBackup",
    tag = "Trash and backups",
    responses((status = 202))
)]
pub(crate) async fn restore(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<RestoreRequest>,
) -> Response {
    let p = match server_admin(&ctx) {
        Ok(p) => p,
        Err(e) => return e.into_response(),
    };
    let with: Vec<&str> = [
        (req.users, "users"),
        (req.access, "access"),
        (req.sign_in_log, "the sign-in log"),
    ]
    .into_iter()
    .filter_map(|(asked, what)| asked.then_some(what))
    .collect();
    if !with.is_empty()
        && let AuthMode::Enabled(auth) = &s.auth
        && let Err(e) = auth.require_recent(p)
    {
        return crate::auth_routes::Failure(e).into_response();
    }
    match s.core.restore_backup(req) {
        Ok(()) => {
            if let AuthMode::Enabled(auth) = &s.auth {
                let detail = if with.is_empty() {
                    String::new()
                } else {
                    format!("with {}", with.join(", "))
                };
                auth.audit("backup_restored", p, &ctx.meta, &detail);
            }
            StatusCode::ACCEPTED.into_response()
        }
        Err(e) => Failure::from(e).into_response(),
    }
}
