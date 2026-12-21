//! The server's own log, for server admins: it names files, addresses, and people of every
//! space. Secrets were taken out when it was recorded (`apitorrent-log`).

use axum::Json;
use axum::extract::{Extension, Query};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::authn::RequestCtx;
use crate::download::save_as;
use crate::space::server_admin;

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct LinesQuery {
    /// Only lines after this one, by its `seq`.
    after: Option<u64>,
}

/// The server's own log.
///
/// Server admins only. Secrets were taken out of it.
#[utoipa::path(
    get,
    path = "/log",
    operation_id = "getLog",
    tag = "Server",
    params(LinesQuery),
    responses((status = 200, body = apitorrent_types::log::ServerLogPage))
)]
pub(crate) async fn lines(
    Extension(ctx): Extension<RequestCtx>,
    Query(q): Query<LinesQuery>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(apitorrent_log::server_log().since(q.after)).into_response()
}

/// The server's own log, as a text file.
///
/// Server admins only. Secrets were taken out of it.
#[utoipa::path(
    get,
    path = "/log/file",
    operation_id = "getLogFile",
    tag = "Server",
    responses((status = 200, body = String, content_type = "text/plain; charset=utf-8"))
)]
pub(crate) async fn file(Extension(ctx): Extension<RequestCtx>) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let text = apitorrent_log::server_log().text();
    save_as("apitorrent-log.txt", "text/plain; charset=utf-8", text)
}
