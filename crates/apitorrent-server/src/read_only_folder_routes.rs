//! How the read-only folder for other programs is doing. It is turned on and off in the
//! settings.

use axum::Json;
use axum::extract::{Extension, State};
use axum::response::{IntoResponse, Response};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::space::server_admin;

/// How the read-only folder for other programs is doing.
///
/// Server admins only. `Settings.readOnlyFolder` turns it on and off.
#[utoipa::path(
    get,
    path = "/read-only-folder",
    operation_id = "getReadOnlyFolder",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::read_only_folder::ReadOnlyFolderStatus))
)]
pub(crate) async fn status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.read_only_folder_status()).into_response()
}
