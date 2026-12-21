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

/// `GET /trash`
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

/// `POST /trash/empty`: delete the items it names for good.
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

/// `POST /trash/{id}/put-back`: move an item's files back to where they were.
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

/// `GET /leftovers`: the files the last look found, or how far the one under way is.
pub(crate) async fn leftovers(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.leftovers()).into_response()
}

/// `POST /leftovers`: look for files no torrent uses, in the background (202).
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

/// `POST /leftovers/trash`: move some of the files it found to the trash.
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
