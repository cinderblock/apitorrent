//! What is in the server's trash, putting it back, and emptying it; and finding files that no
//! torrent uses, to move there. Server admins only: these are every space's files. Who may
//! remove a torrent may move its files to the trash.

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use apitorrent_types::leftovers::TrashLeftoversRequest;
use apitorrent_types::trash::EmptyTrashRequest;

use crate::AppState;
use crate::authn::RequestCtx;
use crate::routes::Failure;
use crate::space::server_admin;

/// What is in the trash.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/trash",
    operation_id = "getTrash",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::trash::TrashStatus))
)]
pub(crate) async fn status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.trash_status().await {
        Ok(st) => Json(st).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Delete items in the trash for good.
///
/// Server admins only. Only the items it names.
#[utoipa::path(
    post,
    path = "/trash/empty",
    operation_id = "emptyTrash",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::trash::TrashReport))
)]
pub(crate) async fn empty(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<EmptyTrashRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.empty_trash(&req.ids).await {
        Ok(report) => Json(report).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Move an item's files back to where they were.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/trash/{id}/put-back",
    operation_id = "putBack",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::trash::TrashReport))
)]
pub(crate) async fn put_back(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<i64>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.put_back(id).await {
        Ok(report) => Json(report).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Files that no torrent uses, from the last search.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/leftovers",
    operation_id = "getLeftovers",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::leftovers::Leftovers))
)]
pub(crate) async fn leftovers(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.leftovers()).into_response()
}

/// Search for files that no torrent uses, in the background.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/leftovers",
    operation_id = "findLeftovers",
    tag = "Trash and backups",
    responses((status = 202, body = apitorrent_types::leftovers::Leftovers))
)]
pub(crate) async fn find_leftovers(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    s.core.find_leftovers();
    (StatusCode::ACCEPTED, Json(s.core.leftovers())).into_response()
}

/// Move files that no torrent uses to the trash.
///
/// Server admins only. Only files the last search found.
#[utoipa::path(
    post,
    path = "/leftovers/trash",
    operation_id = "trashLeftovers",
    tag = "Trash and backups",
    responses((status = 200, body = apitorrent_types::trash::TrashReport))
)]
pub(crate) async fn trash_leftovers(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<TrashLeftoversRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.trash_leftovers(&req.paths).await {
        Ok(report) => Json(report).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
