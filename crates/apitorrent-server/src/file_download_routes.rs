//! Downloads that aren't torrents, and the credentials saved for the servers they come from.
//!
//! Those who may only read the space see the downloads, but not their links, which may hold
//! secrets. Credentials are never given back to anyone.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_core::trash::RemovedFiles;
use apitorrent_types::downloads::{
    AddDownloadRequest, AddDownloadResponse, DownloadLink, DownloadLoginRequest,
    DownloadPasswordRequest, DownloadSummary, EditDownloadRequest, InspectLinkRequest, LinkPreview,
    ResumeDownloadRequest, SaveLoginRequest, SavedLogin,
};
use apitorrent_types::spaces::SpaceRole;

use crate::AppState;
use crate::routes::{ApiResult, Failure};
use crate::space::Here;

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(list, add))
        .routes(routes!(inspect))
        .routes(routes!(edit, remove))
        .routes(routes!(pause))
        .routes(routes!(resume))
        .routes(routes!(sign_in))
        .routes(routes!(set_password))
        .routes(routes!(link))
        .routes(routes!(logins, save_login, forget_login))
}

/// The space's downloads that aren't torrents.
#[utoipa::path(
    get,
    path = "/downloads",
    operation_id = "listDownloads",
    tag = "Downloads",
    responses((status = 200, body = Vec<DownloadSummary>))
)]
async fn list(State(s): State<AppState>, here: Here) -> Json<Vec<DownloadSummary>> {
    Json(s.core.downloads(Some(here.id())))
}

/// Download what a link leads to.
///
/// A file is downloaded, and goes on where it was after an interruption. A `.torrent` file or
/// a magnet link is added as a torrent. An `.nzb` file, from the link or in `nzb`, starts a
/// download of what it lists; with no news server set up, that is refused with 422
/// `no_news_server`. When the server wants credentials, the answer is 422
/// `needs_login`: send the same request with `login`. A web page is refused with 422
/// `web_page`, unless `webPage` is true.
#[utoipa::path(
    post,
    path = "/downloads",
    operation_id = "addDownload",
    tag = "Downloads",
    responses((status = 201, body = AddDownloadResponse))
)]
async fn add(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<AddDownloadRequest>,
) -> ApiResult<(StatusCode, Json<AddDownloadResponse>)> {
    let added = s.core.add_download(here.id(), req).await?;
    Ok((StatusCode::CREATED, Json(added)))
}

/// See what a link leads to, or what an NZB file lists, without downloading it.
///
/// It fails as adding the link does, except that a web page is described, not refused.
#[utoipa::path(
    post,
    path = "/downloads/inspect",
    operation_id = "inspectLink",
    tag = "Downloads",
    responses((status = 200, body = LinkPreview))
)]
async fn inspect(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<InspectLinkRequest>,
) -> ApiResult<Json<LinkPreview>> {
    Ok(Json(s.core.inspect_link(here.id(), req).await?))
}

#[derive(Debug, Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in = Query)]
struct RemoveQuery {
    /// Remove the file too, or what is there of an unfinished one: to the trash, or for good, as
    /// the server's settings say.
    #[serde(default)]
    delete_files: bool,
    /// `true` moves the file to the trash. `false` with `deleteFiles` deletes it for good.
    trash: Option<bool>,
}

/// Remove a download, and its file if asked.
///
/// Without `deleteFiles` or `trash`, what is there of an unfinished file stays too.
#[utoipa::path(
    delete,
    path = "/downloads/{id}",
    operation_id = "removeDownload",
    tag = "Downloads",
    params(RemoveQuery),
    responses((status = 204))
)]
async fn remove(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Query(q): Query<RemoveQuery>,
) -> ApiResult<StatusCode> {
    let files = match (q.delete_files, q.trash) {
        (_, Some(true)) => RemovedFiles::Trash,
        (true, Some(false)) => RemovedFiles::Delete,
        (true, None) => s.core.default_removal(),
        (false, _) => RemovedFiles::Keep,
    };
    s.core.remove_download(here.id(), &id, files).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Pause a download.
#[utoipa::path(
    post,
    path = "/downloads/{id}/pause",
    operation_id = "pauseDownload",
    tag = "Downloads",
    responses((status = 204))
)]
async fn pause(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.core.pause_download(here.id(), &id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Resume a download, or try again after an error.
#[utoipa::path(
    post,
    path = "/downloads/{id}/resume",
    operation_id = "resumeDownload",
    tag = "Downloads",
    responses((status = 204))
)]
async fn resume(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<ResumeDownloadRequest>,
) -> ApiResult<StatusCode> {
    s.core.resume_download(here.id(), &id, req.force).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Change a download's label, tags, or speed limit.
///
/// Its place in the queue is changed as a torrent's is, with its id.
#[utoipa::path(
    patch,
    path = "/downloads/{id}",
    operation_id = "editDownload",
    tag = "Downloads",
    responses((status = 204))
)]
async fn edit(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<EditDownloadRequest>,
) -> ApiResult<StatusCode> {
    s.core.edit_download(here.id(), &id, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Give a download other credentials, and try again.
#[utoipa::path(
    put,
    path = "/downloads/{id}/login",
    operation_id = "signInDownload",
    tag = "Downloads",
    responses((status = 204))
)]
async fn sign_in(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<DownloadLoginRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .sign_in_download(here.id(), &id, req.login, req.save)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Give a Usenet post the password of its archives, and try again.
#[utoipa::path(
    put,
    path = "/downloads/{id}/password",
    operation_id = "setDownloadPassword",
    tag = "Downloads",
    responses((status = 204))
)]
async fn set_password(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<DownloadPasswordRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .set_download_password(here.id(), &id, req.password)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A download's link.
///
/// It may hold a secret, so it takes a role that may add downloads.
#[utoipa::path(
    get,
    path = "/downloads/{id}/link",
    operation_id = "getDownloadLink",
    tag = "Downloads",
    responses((status = 200, body = DownloadLink))
)]
async fn link(State(s): State<AppState>, here: Here, Path(id): Path<String>) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.download_url(here.id(), &id) {
        Ok(url) => Json(DownloadLink { url }).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// The servers that credentials are saved for.
///
/// The credentials themselves are never given back.
#[utoipa::path(
    get,
    path = "/server-logins",
    operation_id = "listServerLogins",
    tag = "Downloads",
    responses((status = 200, body = Vec<SavedLogin>))
)]
async fn logins(State(s): State<AppState>, here: Here) -> ApiResult<Json<Vec<SavedLogin>>> {
    Ok(Json(s.core.saved_logins(here.id()).await?))
}

/// Save credentials for a server.
///
/// They replace those it had, and are sent to that server only.
#[utoipa::path(
    put,
    path = "/server-logins",
    operation_id = "saveServerLogin",
    tag = "Downloads",
    responses((status = 204))
)]
async fn save_login(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<SaveLoginRequest>,
) -> ApiResult<StatusCode> {
    s.core.save_login(here.id(), &req.server, req.login).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct ForgetQuery {
    /// The server: `https://files.example`.
    server: String,
}

/// Forget the credentials for a server.
#[utoipa::path(
    delete,
    path = "/server-logins",
    operation_id = "forgetServerLogin",
    tag = "Downloads",
    params(ForgetQuery),
    responses((status = 204))
)]
async fn forget_login(
    State(s): State<AppState>,
    here: Here,
    Query(q): Query<ForgetQuery>,
) -> ApiResult<StatusCode> {
    s.core.forget_login(here.id(), &q.server).await?;
    Ok(StatusCode::NO_CONTENT)
}
