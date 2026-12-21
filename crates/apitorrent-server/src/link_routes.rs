//! Links to one file, for programs that can't sign in: made, listed, and revoked by whoever they
//! belong to, and opened by anyone who has one (see `apitorrent_auth::links`).
//!
//! A link's secret is in its path, so its path stays out of the log ([`shown_path`]).

use std::borrow::Cow;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_auth::{LinkedFile, Principal};
use apitorrent_core::Key;
use apitorrent_types::links::{CreateLinkRequest, CreatedLink, FileLink};

use crate::AppState;
use crate::auth_routes::{AuthResult, enabled, principal};
use crate::authn::RequestCtx;
use crate::content_routes::{Access, refusal, send_file};
use crate::download::encoded;
use crate::openapi::Binary;
use crate::routes::error;
use crate::space::Here;

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(list, create))
        .routes(routes!(revoke))
        .routes(routes!(open))
}

/// Whether a path (relative to `/api/v1`) is a link itself: its secret is the permission.
pub(crate) fn is_link(path: &str) -> bool {
    path.strip_prefix("/links/")
        .is_some_and(|rest| rest.contains('/'))
}

/// A request's path for the log: without a link's secret.
pub(crate) fn shown_path(path: &str) -> Cow<'_, str> {
    const LINKS: &str = "/api/v1/links/";
    match path.find(LINKS) {
        Some(at) => Cow::Owned(format!("{}<hidden>", &path[..at + LINKS.len()])),
        None => Cow::Borrowed(path),
    }
}

/// Your links that still work, in every space.
///
/// The links themselves are only shown when they are made.
#[utoipa::path(
    get,
    path = "/links",
    operation_id = "listLinks",
    tag = "Torrents",
    responses((status = 200, body = Vec<FileLink>))
)]
async fn list(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<Vec<FileLink>>> {
    Ok(Json(enabled(&s)?.links(principal(&ctx)?)?))
}

/// Make a link to one file of a torrent.
///
/// It opens in programs that can't sign in, such as video players, and works for that file
/// only, until it expires or is revoked. Everyone who has it can download the file.
#[utoipa::path(
    post,
    path = "/links",
    operation_id = "createLink",
    tag = "Torrents",
    responses((status = 201, body = CreatedLink))
)]
async fn create(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<CreateLinkRequest>,
) -> Response {
    let key = here.key(req.torrent);
    let index = usize::try_from(req.file).unwrap_or(usize::MAX);
    // Only to a file they can have themselves.
    let name = match s.core.open_file(&key, index).await {
        Ok(file) => file.name,
        Err(e) => return refusal(&e),
    };
    let to = LinkedFile {
        space: key.space,
        torrent: &key.id,
        file: req.file,
        name: &name,
    };
    let make = |p: &Principal| Ok(enabled(&s)?.create_link(p, &to, req.hours, &ctx.meta)?);
    let made: AuthResult<_> = principal(&ctx).and_then(make);
    match made {
        Ok((secret, link)) => {
            let path = format!("/api/v1/links/{secret}/{}", encoded(&name));
            let url = format!("{}{path}", ctx.here());
            (StatusCode::CREATED, Json(CreatedLink { url, path, link })).into_response()
        }
        Err(e) => e.into_response(),
    }
}

/// Revoke one of your links.
///
/// Downloads through it end at once.
#[utoipa::path(
    delete,
    path = "/links/{id}",
    operation_id = "revokeLink",
    tag = "Torrents",
    responses((status = 204))
)]
async fn revoke(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.revoke_link(principal(&ctx)?, &id, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The file a link is for.
///
/// It answers as `getFileContent` does, and needs nothing but the link. The name at the end is
/// for the program that opens it, and can be anything.
#[utoipa::path(
    get,
    path = "/links/{secret}/{name}",
    operation_id = "openLink",
    tag = "Torrents",
    responses(
        (status = 200, description = "The whole file.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
        )),
        (status = 206, description = "The part asked for.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
        )),
        (status = 304, description = "The file is the one named in `If-None-Match`."),
    )
)]
async fn open(
    State(s): State<AppState>,
    Path((secret, _name)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let found = enabled(&s).and_then(|auth| Ok((auth, auth.open_link(&secret)?)));
    let (auth, link) = match found {
        Ok((auth, Some(link))) => (auth, link),
        Ok((_, None)) => {
            let (code, message) = ("link_gone", "this link has expired or was revoked");
            return error(StatusCode::NOT_FOUND, code, message).into_response();
        }
        Err(e) => return e.into_response(),
    };
    let access = Access::link(auth, link.id.clone());
    let who = format!("link {}", link.id);
    let key = Key::new(link.space, link.torrent);
    let index = usize::try_from(link.file).unwrap_or(usize::MAX);
    send_file(&s, &key, index, &method, &headers, &who, access).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_stay_out_of_shown_paths() {
        for (path, shown) in [
            ("/api/v1/links/abc/film.mkv", "/api/v1/links/<hidden>"),
            ("/s/tv/api/v1/links/abc/x", "/s/tv/api/v1/links/<hidden>"),
            ("/api/v1/links", "/api/v1/links"),
            ("/api/v1/torrents", "/api/v1/torrents"),
        ] {
            assert_eq!(shown_path(path), shown);
        }
    }

    #[test]
    fn what_is_a_link() {
        assert!(is_link("/links/abc/film.mkv"));
        assert!(is_link("/links/{secret}/{name}"));
        for path in ["/links", "/links/", "/links/abc", "/torrents/a/b"] {
            assert!(!is_link(path), "{path}");
        }
    }
}
