//! The shared media of this server, for another apitorrent server that shows it to TVs; and,
//! for server admins, the other servers whose media is shown here.
//!
//! `/media/shared` is for tokens for playing media and for nobody else, so that nothing with
//! more rights ends up on another machine. Such a token sees what its space shares, here on
//! this server: never what comes from a third one.

use apitorrent_text::text;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_auth::{Auth, Credential, Transfer};
use apitorrent_core::content::ContentError;
use apitorrent_core::media::{MOST_ENTRIES, MediaError, OpenMedia, ROOT, View};
use apitorrent_dlna::media_type;
use apitorrent_types::auth::TokenPurpose;
use apitorrent_types::media::{
    AddMediaServerRequest, ChangeMediaServerRequest, MediaEntry, MediaPage, MediaRemote,
    MediaServer, MediaStatus, MediaUdpOffer,
};

use crate::auth_routes::blocking;
use crate::authn::RequestCtx;
use crate::content_routes::{Access, guarded, refusal};
use crate::openapi::Binary;
use crate::routes::{Failure, error};
use crate::space::{Here, server_admin};
use crate::{AppState, AuthMode};
use apitorrent_http::{Contents, Outgoing};

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(status))
        .routes(routes!(remotes))
        .routes(routes!(add_server))
        .routes(routes!(change_server, remove_server))
        .routes(routes!(shared))
        .routes(routes!(shared_udp))
        .routes(routes!(shared_entry))
        .routes(routes!(shared_content))
        .routes(routes!(shared_cover))
}

/// The media server for TVs, and the other servers whose media it shows.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/media/status",
    operation_id = "getMediaStatus",
    tag = "Shared media",
    responses((status = 200, body = MediaStatus))
)]
pub(crate) async fn status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.media_status().await {
        Ok(status) => Json(status).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// The computers and servers that this server's shared media goes to.
///
/// One for each API token for playing media that works, also those of other users: how much goes
/// to it now, and how much went to it before. Revoking its token (`revokeToken`) ends its access,
/// and what is being sent to it. Server admins only.
#[utoipa::path(
    get,
    path = "/media/remotes",
    operation_id = "listMediaRemotes",
    tag = "Shared media",
    responses((status = 200, body = Vec<MediaRemote>))
)]
pub(crate) async fn remotes(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    let asks = match server_admin(&ctx) {
        Ok(p) => p.clone(),
        Err(e) => return e.into_response(),
    };
    let AuthMode::Enabled(auth) = &s.auth else {
        return Json(Vec::<MediaRemote>::new()).into_response();
    };
    let auth = auth.clone();
    match blocking(move || auth.media_remotes(&asks)).await {
        Ok(all) => Json(all).into_response(),
        Err(e) => e.into_response(),
    }
}

/// Show the shared media of another server.
///
/// It is asked first, so an address or a token that doesn't work is refused. Its certificate is
/// always checked. The token is kept, and never shown again. Server admins only.
#[utoipa::path(
    post,
    path = "/media/servers",
    operation_id = "addMediaServer",
    tag = "Shared media",
    responses((status = 201, body = MediaServer))
)]
pub(crate) async fn add_server(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<AddMediaServerRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.add_media_server(req).await {
        Ok(server) => (StatusCode::CREATED, Json(server)).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Change the addresses of another server, such as to add a relay near this one, or its token.
///
/// Those with the lowest `priority` are used while one of them works. Among equals, copies come
/// from the fastest. New addresses are asked first, with the server's token, so one that doesn't
/// work is refused, and so is a new token. Server admins only.
#[utoipa::path(
    patch,
    path = "/media/servers/{id}",
    operation_id = "changeMediaServer",
    tag = "Shared media",
    responses((status = 200, body = MediaServer))
)]
pub(crate) async fn change_server(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Json(req): Json<ChangeMediaServerRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.change_media_server(&id, req).await {
        Ok(server) => Json(server).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Show another server's media no longer, and forget its token.
///
/// The token still works there until it is revoked on that server. Server admins only.
#[utoipa::path(
    delete,
    path = "/media/servers/{id}",
    operation_id = "removeMediaServer",
    tag = "Shared media",
    responses((status = 204))
)]
pub(crate) async fn remove_server(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.remove_media_server(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Refuse everything but a token for playing media.
#[allow(clippy::result_large_err, reason = "a whole answer, once per refusal")]
fn for_media(s: &AppState, ctx: &RequestCtx) -> Result<(), Response> {
    let purpose = ctx
        .principal
        .as_ref()
        .map(apitorrent_auth::Principal::purpose);
    if let Some((auth, token)) = media_token(s, ctx) {
        auth.asked(token, ctx.meta.ip);
    }
    if purpose == Some(TokenPurpose::Media) || matches!(s.auth, AuthMode::DisabledOnLoopback) {
        return Ok(());
    }
    Err(error(
        StatusCode::FORBIDDEN,
        "token_purpose",
        text!("this needs an API token for playing media"),
    )
    .into_response())
}

/// The API token for playing media that a request came with.
fn media_token<'a>(s: &'a AppState, ctx: &'a RequestCtx) -> Option<(&'a Auth, &'a str)> {
    let AuthMode::Enabled(auth) = &s.auth else {
        return None;
    };
    match &ctx.principal.as_ref()?.credential {
        Credential::Token {
            id,
            purpose: TokenPurpose::Media,
            ..
        } => Some((auth, id)),
        _ => None,
    }
}

/// A shared file on its way to another computer, which is counted.
struct Counted {
    file: OpenMedia,
    to: Option<Transfer>,
}

impl Contents for Counted {
    type Error = ContentError;

    fn length(&self) -> u64 {
        self.file.length()
    }

    async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, ContentError> {
        let bytes = self.file.read(from, len).await?;
        if let Some(to) = &self.to {
            to.sent(bytes.len() as u64);
        }
        Ok(bytes)
    }

    fn refusal(e: &ContentError) -> Response {
        refusal(e)
    }
}

fn failed(e: &MediaError) -> Response {
    let status = match e {
        MediaError::NotFound => StatusCode::NOT_FOUND,
        MediaError::BadSearch => StatusCode::BAD_REQUEST,
        MediaError::Unreachable(_) => StatusCode::BAD_GATEWAY,
    };
    error(status, e.code(), e.text()).into_response()
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct SharedQuery {
    /// The folder's id; the top when it is left out.
    #[serde(rename = "in")]
    folder: Option<String>,
    /// Skip this many entries.
    #[serde(default)]
    from: usize,
    /// The most entries to list: 1000, which is also the limit, when it is left out.
    limit: Option<usize>,
    /// List what fits, anywhere in the folder: a search as UPnP writes it, such as
    /// `dc:title contains "alps"`.
    search: Option<String>,
}

/// The shared media in a folder.
///
/// For tokens for playing media only. It is what the server's settings share of the token's
/// space.
#[utoipa::path(
    get,
    path = "/media/shared",
    operation_id = "listSharedMedia",
    tag = "Shared media",
    params(SharedQuery),
    responses((status = 200, body = MediaPage))
)]
pub(crate) async fn shared(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Query(q): Query<SharedQuery>,
) -> Response {
    if let Err(r) = for_media(&s, &ctx) {
        return r;
    }
    let view = View::Space(here.id());
    let folder = q.folder.as_deref().unwrap_or(ROOT);
    let most = q.limit.unwrap_or(MOST_ENTRIES);
    let page = match &q.search {
        Some(criteria) => {
            s.core
                .media_search(view, folder, criteria, q.from, most)
                .await
        }
        None => s.core.media_children(view, folder, q.from, most).await,
    };
    match page {
        Ok(p) => Json(p).into_response(),
        Err(e) => failed(&e),
    }
}

/// Where this server sends the content of shared files over UDP.
///
/// For tokens for playing media only. 404 while it doesn't.
#[utoipa::path(
    get,
    path = "/media/shared/udp",
    operation_id = "getSharedMediaUdp",
    tag = "Shared media",
    responses((status = 200, body = MediaUdpOffer))
)]
pub(crate) async fn shared_udp(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(r) = for_media(&s, &ctx) {
        return r;
    }
    match s.core.media_udp_offer() {
        Some(offer) => Json(offer).into_response(),
        None => error(
            StatusCode::NOT_FOUND,
            "not_found",
            text!("this server doesn't send over UDP"),
        )
        .into_response(),
    }
}

/// One folder or file of the shared media.
///
/// For tokens for playing media only.
#[utoipa::path(
    get,
    path = "/media/shared/{id}",
    operation_id = "getSharedMedia",
    tag = "Shared media",
    responses((status = 200, body = MediaEntry))
)]
pub(crate) async fn shared_entry(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = for_media(&s, &ctx) {
        return r;
    }
    match s.core.media_entry(View::Space(here.id()), &id).await {
        Ok(e) => Json(e).into_response(),
        Err(e) => failed(&e),
    }
}

/// A file of the shared media, or a part of it.
///
/// It answers as `getFileContent` does, for tokens for playing media only. It ends when the
/// file is no longer shared.
#[utoipa::path(
    get,
    path = "/media/shared/{id}/content",
    operation_id = "getSharedMediaContent",
    tag = "Shared media",
    responses(
        (status = 200, description = "The whole file.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
            (Binary = "image/*"),
            (Binary = "text/*"),
        )),
        (status = 206, description = "The part asked for.", content(
            (Binary = "application/octet-stream"),
            (Binary = "video/*"),
            (Binary = "audio/*"),
            (Binary = "image/*"),
            (Binary = "text/*"),
        )),
        (status = 304, description = "The file is the one named in `If-None-Match`."),
    )
)]
pub(crate) async fn shared_content(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let started = tokio::time::Instant::now();
    if let Err(r) = for_media(&s, &ctx) {
        return r;
    }
    let space = here.id();
    let view = View::Space(space);
    let found = async {
        let entry = s.core.media_entry(view, &id).await?;
        let file = s.core.media_file(view, &id).await?;
        Ok::<_, MediaError>((entry, file))
    };
    let (entry, place) = match found.await {
        Ok(f) => f,
        Err(e) => return failed(&e),
    };
    let ending = entry.ending.unwrap_or_default();
    let file = match s.core.open_media(&place).await {
        Ok(f) => f,
        Err(e) => return refusal(&e),
    };
    let user = ctx.principal.as_ref().map_or("", |p| &p.user.id);
    let answer = Outgoing {
        file: Counted {
            file,
            to: media_token(&s, &ctx).map(|(auth, token)| auth.transfer(token, ctx.meta.ip)),
        },
        tag: format!("\"{id}\""),
        content_type: media_type(&ending).map_or("application/octet-stream", |t| t.mime),
        started,
        slots: &s.slots,
        wait: std::time::Duration::from_secs(2),
        who: &format!("media {user}"),
        access: Access::of(&s, ctx.principal.as_ref(), space).while_shared(&s.core, view, &id),
    }
    .send(&method, &headers)
    .await;
    if answer.status().is_success() {
        // The name says no more than the listing does.
        guarded(answer, &format!("{}.{ending}", entry.title))
    } else {
        answer
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CoverSize {
    /// At most 160 pixels wide and high, if the cover has a small size.
    Small,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct CoverQuery {
    /// The larger one when it is left out.
    #[param(inline)]
    size: Option<CoverSize>,
}

/// The cover of a folder or a file of the shared media.
///
/// For tokens for playing media only. The `ETag` is what the entry calls it (`cover.name`).
#[utoipa::path(
    get,
    path = "/media/shared/{id}/cover",
    operation_id = "getSharedMediaCover",
    tag = "Shared media",
    params(CoverQuery),
    responses((status = 200, description = "The picture.", content(
        (Binary = "image/jpeg"),
        (Binary = "image/png"),
    )))
)]
pub(crate) async fn shared_cover(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Query(q): Query<CoverQuery>,
) -> Response {
    if let Err(r) = for_media(&s, &ctx) {
        return r;
    }
    let view = View::Space(here.id());
    let cover = match s.core.media_cover(view, &id, q.size.is_some()).await {
        Ok(c) => c,
        Err(e) => return failed(&e),
    };
    let headers = [
        (header::CONTENT_TYPE, cover.mime.to_owned()),
        (header::ETAG, format!("\"{}\"", cover.name)),
    ];
    guarded((headers, cover.bytes).into_response(), &cover.name)
}
