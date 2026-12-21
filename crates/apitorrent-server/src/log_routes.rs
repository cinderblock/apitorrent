//! The server's own log, for server admins: it names files, addresses, and people of every
//! space. Secrets were taken out when it was recorded (`apitorrent-log`).

use axum::Json;
use axum::extract::{Extension, Query};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::authn::RequestCtx;
use crate::download::save_as;
use crate::space::server_admin;

#[derive(Debug, Deserialize)]
pub(crate) struct LinesQuery {
    after: Option<u64>,
}

/// `GET /log?after=…`: the newest lines, or those after one already seen.
pub(crate) async fn lines(
    Extension(ctx): Extension<RequestCtx>,
    Query(q): Query<LinesQuery>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(apitorrent_log::server_log().since(q.after)).into_response()
}

/// `GET /log/file`: the same lines as a text file.
pub(crate) async fn file(Extension(ctx): Extension<RequestCtx>) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let text = apitorrent_log::server_log().text();
    save_as("apitorrent-log.txt", "text/plain; charset=utf-8", text)
}
