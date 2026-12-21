//! The content library's server-wide side: dedupe status and "deduplicate now", and library
//! folders. Server admins only: folder paths are the instance's, and dedupe works across
//! spaces (its numbers are aggregates, never other spaces' file names).

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use apitorrent_types::library::AddLibraryFolderRequest;

use crate::AppState;
use crate::authn::RequestCtx;
use crate::routes::Failure;
use crate::space::server_admin;

/// How the search for identical files is going, and the library folders.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/library",
    operation_id = "getLibrary",
    tag = "Library",
    responses((status = 200, body = apitorrent_types::library::LibraryStatus))
)]
pub(crate) async fn status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.library_status().await {
        Ok(st) => Json(st).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Merge identical files now.
///
/// Server admins only. It merges what it finds, also in report-only mode, and is refused
/// while merging is off.
#[utoipa::path(
    post,
    path = "/library/dedupe",
    operation_id = "startDedupe",
    tag = "Library",
    responses((status = 202, body = apitorrent_types::library::DedupeStatus))
)]
pub(crate) async fn dedupe(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.start_dedupe() {
        Ok(()) => (StatusCode::ACCEPTED, Json(s.core.dedupe_status())).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Add a library folder.
///
/// Server admins only. It is searched at once.
#[utoipa::path(
    post,
    path = "/library/folders",
    operation_id = "addLibraryFolder",
    tag = "Library",
    responses((status = 201, body = apitorrent_types::library::LibraryFolder))
)]
pub(crate) async fn add_folder(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<AddLibraryFolderRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.add_library_folder(&req.path).await {
        Ok(f) => (StatusCode::CREATED, Json(f)).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Forget a library folder.
///
/// Server admins only. Its files are never touched.
#[utoipa::path(
    delete,
    path = "/library/folders/{id}",
    operation_id = "removeLibraryFolder",
    tag = "Library",
    responses((status = 204))
)]
pub(crate) async fn remove_folder(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<i64>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.remove_library_folder(id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Search a library folder again.
///
/// Server admins only. `GET /library` shows the progress.
#[utoipa::path(
    post,
    path = "/library/folders/{id}/scan",
    operation_id = "scanLibraryFolder",
    tag = "Library",
    responses((status = 204))
)]
pub(crate) async fn rescan_folder(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<i64>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.library_status().await {
        Ok(st) if st.folders.iter().any(|f| f.id == id) => {
            s.core.rescan_library_folder(id);
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(_) => Failure::from(apitorrent_core::CoreError::NotFound).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
