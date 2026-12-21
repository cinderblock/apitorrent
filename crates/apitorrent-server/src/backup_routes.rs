//! Backups of the server's torrents, spaces, and settings: making, downloading, and restoring
//! them. Server admins only: a backup holds every space's tracker passkeys.

use std::io::Write as _;

use axum::Json;
use axum::body::Body;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt as _;

use apitorrent_core::CoreError;
use apitorrent_types::backup::{PreviewRestoreRequest, RestoreRequest};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::download::{file_body, save_as};
use crate::routes::{Failure, error};
use crate::space::server_admin;

/// Written to the disk at a time.
const CHUNK: usize = 1024 * 1024;

/// `GET /backups`: the backups on the server, and how far a restore is.
pub(crate) async fn list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.backups().await).into_response()
}

/// `POST /backups`: make one, in the background (202).
pub(crate) async fn make(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    s.core.start_backup();
    StatusCode::ACCEPTED.into_response()
}

/// `GET /backups/{name}`: the file. Not for a credential that may only read: what is in it
/// can do more.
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
        Ok(file) => save_as(&name, "application/zip", file_body(file)),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// `DELETE /backups/{name}`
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

/// `POST /backups/{name}/open`: read a backup that is on the server, and say what restoring it
/// would do. Nothing changes yet.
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
        Ok(preview) => Json(preview).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// `POST /backups/upload`: the same for one in the request's body.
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
        Ok(preview) => Json(preview).into_response(),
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

/// `POST /backups/preview`: what restoring the backup that was opened would do, with folders
/// at other places.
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

/// `POST /backups/restore`: restore it, in the background (202).
pub(crate) async fn restore(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<RestoreRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.restore_backup(req) {
        Ok(()) => StatusCode::ACCEPTED.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
