//! HTTP handlers.

use apitorrent_text::{Text, text};
use std::time::Duration;

use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use apitorrent_core::CoreError;
use apitorrent_core::trash::RemovedFiles;
use apitorrent_types::bulk::{BulkEdit, BulkReport, TorrentSettings, TorrentSettingsRequest};
use apitorrent_types::following::{FollowRequest, FollowedClient, UpdateFollowRequest};
use apitorrent_types::moves;
use apitorrent_types::network::{ConfirmWebNetwork, SetWebNetwork};
use apitorrent_types::pieces::{PieceMapQuery, PieceMapUpdate};
use apitorrent_types::tags::TagEdit;
use apitorrent_types::transfer::TransferQuery;
use apitorrent_types::{
    API_VERSION, AddPeersReport, AddPeersRequest, AddTorrentRequest, AddTorrentResponse, ApiError,
    Ban, BanRequest, ClientKind, ExportTorrentsRequest, ImportReport, ImportRequest,
    InspectTorrentRequest, QueueMoveRequest, QueuePlaceRequest, ReleaseHeldRequest, ServerInfo,
    SessionStats, SetFilePrioritiesRequest, SetLabelRequest, SetTagsRequest, SetTrackersRequest,
    SetUnwantedPolicyRequest, Settings, TorrentDetail, TorrentLimits,
};

use crate::AppState;
use crate::auth_routes::enabled;
use crate::authn::RequestCtx;
use crate::download::{file_body, save_as};
use crate::listen::{ChangeError, Local};
use crate::openapi::Binary;
use crate::space::{Here, server_admin};
use apitorrent_types::spaces::SpaceRole;

pub(crate) fn error(status: StatusCode, code: &str, message: Text) -> (StatusCode, Json<ApiError>) {
    (
        status,
        Json(ApiError {
            code: code.to_owned(),
            message,
        }),
    )
}

/// A core error as an HTTP response.
pub(crate) struct Failure(CoreError);

impl From<CoreError> for Failure {
    fn from(e: CoreError) -> Self {
        Self(e)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            CoreError::InvalidTorrent(_)
            | CoreError::InvalidRequest(_)
            | CoreError::Certificate(_)
            | CoreError::NotSsl(_) => StatusCode::BAD_REQUEST,
            CoreError::Duplicate
            | CoreError::OtherOwner(_)
            | CoreError::Private
            | CoreError::Busy(_)
            | CoreError::NeedsCopy(_)
            | CoreError::Trash(_) => StatusCode::CONFLICT,
            CoreError::NotFound => StatusCode::NOT_FOUND,
            // Not 502: a reverse proxy may put its own error page in its place.
            CoreError::Fetch(_) | CoreError::Link(..) => StatusCode::UNPROCESSABLE_ENTITY,
            CoreError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
            CoreError::Database(_) | CoreError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = if status == StatusCode::INTERNAL_SERVER_ERROR {
            // Internal details go to the log, not to clients.
            tracing::error!(error = %self.0, "request failed");
            text!("internal error")
        } else {
            self.0.text()
        };
        error(status, self.0.code(), message).into_response()
    }
}

pub(crate) type ApiResult<T> = Result<T, Failure>;

/// The server's version, and what it can do.
///
/// Clients check `capabilities` before they use something newer than API version 1 itself.
#[utoipa::path(
    get,
    path = "/info",
    operation_id = "getInfo",
    tag = "Server",
    responses((status = 200, body = ServerInfo))
)]
pub(crate) async fn info(State(s): State<AppState>) -> Json<ServerInfo> {
    let mut capabilities: Vec<String> = [
        "sync",
        "file-priorities",
        "file-order",
        "auth",
        "storage-roots",
        "automation",
        "spaces",
        // `PATCH /torrents` and `POST /torrents/settings`.
        "bulk-edit",
        // `POST /torrents/{id}/recheck`.
        "recheck",
        // `POST /torrents/{id}/announce` and `POST /torrents/announce`.
        "announce",
        // `GET /blocklist`, `POST /blocklist/refresh` and `Settings.blocklist`.
        "blocklist",
        // `Settings.peer_countries`, `GET /peer-countries` (server admins), and
        // `PeerInfo.country`.
        "peer-countries",
        // `PUT /alt-speeds`, `Settings.altSpeeds` and `SessionStats.altSpeeds`.
        "altSpeeds",
        // `PUT /torrents/{id}/force-start` and `TorrentSummary.forced`.
        "force-start",
        // `AddSource` of kind `url`, and `TorrentPreview.source`.
        "add-url",
        // `/search`, and `AddSource` of kind `search`.
        "search",
        // `/cross-seed`, `/torrents/{id}/cross-seed`, and `Settings.crossSeed`.
        "cross-seed",
        // `Settings.newTorrentTrackers`.
        "new-torrent-trackers",
        // `GET /watch-folders` (admins) and `Settings.watchFolders`.
        "watch-folders",
        // `POST /torrents/inspect` and `PUT /spaces/{slug}/match-rules`.
        "torrent-inspect",
        // `PUT /torrents/{id}/name` and `POST /torrents/{id}/rename`.
        "rename",
        // `POST /torrents/create/jobs` (server admins), and `GET /folders?files=true`.
        "create-torrent",
        // `POST /torrents/packs/preview` and `POST /torrents/packs/jobs`.
        "make-pack",
        // `GET /torrents/{id}/torrent` and `POST /torrents/export`.
        "export-torrent",
        // `DELETE /torrents/{id}?trash=true`, `GET /trash` (server admins) and
        // `Settings.trash`.
        "trash",
        // `GET /read-only-folder` (server admins) and `Settings.readOnlyFolder`.
        "read-only-folder",
        // `/backups` (server admins) and `Settings.backup`.
        "backup",
        // `GET /torrents/{id}/pieces`.
        "piece-map",
        // `GET /torrents/{id}/files/{index}/content` and `GET /torrents/{id}/archive`.
        "file-content",
        // `GET /torrents/{id}/files/{index}/archive`, and links to a file in an archive and
        // to a folder.
        "archive-content",
        // `GET /transfer`.
        "transfer-history",
        // `GET /log` and `GET /log/file` (server admins).
        "log",
        // `PATCH /spaces/{slug}`, and `SpaceView.icon` and `color`.
        "space-badges",
        // `/mcp`, `Settings.mcp`, and `CreateTokenRequest.purpose`.
        "mcp",
        // `/downloads` and `/server-logins`: files from links.
        "downloads",
    ]
    .map(str::to_owned)
    .into();
    if enabled(&s).is_ok() {
        // `/links`: links to one file, for programs that can't sign in. Each is somebody's.
        capabilities.push("file-links".to_owned());
    }
    if s.core.has_system_trash() {
        // The trash is the system's own (the Recycle Bin on Windows).
        capabilities.push("system-trash".to_owned());
    }
    if s.updates.is_some() {
        // `/system/update` (admins).
        capabilities.push("updates".to_owned());
    }
    Json(ServerInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        api_version: API_VERSION,
        capabilities,
    })
}

/// The storage folders, and where other machines reach them.
#[utoipa::path(
    get,
    path = "/roots",
    operation_id = "listRoots",
    tag = "Settings",
    responses((status = 200, body = Vec<apitorrent_types::StorageRoot>))
)]
pub(crate) async fn roots(State(s): State<AppState>) -> Json<Vec<apitorrent_types::StorageRoot>> {
    Json(s.core.storage_roots())
}

/// Set where other machines reach a storage folder.
///
/// Server admins only. Such as `smb://`, `nfs://`, or `https://` addresses.
#[utoipa::path(
    put,
    path = "/roots/{id}/locators",
    operation_id = "setRootLocators",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::StorageRoot))
)]
pub(crate) async fn set_root_locators(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::SetLocatorsRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.set_root_locators(&id, &req.locators).await {
        Ok(root) => Json(root).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Check that a web address serves a storage folder.
///
/// Server admins only: the server fetches the address.
#[utoipa::path(
    post,
    path = "/roots/{id}/locators/check",
    operation_id = "checkRootLocator",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::LocatorCheck))
)]
pub(crate) async fn check_root_locator(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::CheckLocatorRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.check_root_locator(&id, &req.locator).await {
        Ok(check) => Json(check).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ListQuery {
    /// `all`: every space's torrents (server admins only).
    space: Option<String>,
}

/// The space's torrents.
#[utoipa::path(
    get,
    path = "/torrents",
    operation_id = "listTorrents",
    tag = "Torrents",
    params(ListQuery),
    responses((status = 200, body = Vec<apitorrent_types::TorrentSummary>))
)]
pub(crate) async fn list(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Query(q): Query<ListQuery>,
) -> Response {
    if q.space.as_deref() == Some("all") {
        if let Err(e) = server_admin(&ctx) {
            return e.into_response();
        }
        return Json(s.core.list(None)).into_response();
    }
    Json(s.core.list(Some(here.id()))).into_response()
}

/// Add a torrent.
///
/// From a `.torrent` file, a magnet link, a URL the server downloads it from, or a search
/// result. A torrent the space already has is refused with 409 `duplicate`.
#[utoipa::path(
    post,
    path = "/torrents",
    operation_id = "addTorrent",
    tag = "Torrents",
    responses((status = 201, body = AddTorrentResponse))
)]
pub(crate) async fn add(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<AddTorrentRequest>,
) -> ApiResult<(StatusCode, Json<AddTorrentResponse>)> {
    let id = s.core.add(here.id(), req).await?;
    Ok((StatusCode::CREATED, Json(AddTorrentResponse { id })))
}

/// Look into a torrent without adding it.
///
/// Its files and trackers, the spaces that have it already, and the space whose rules match
/// it.
#[utoipa::path(
    post,
    path = "/torrents/inspect",
    operation_id = "inspectTorrent",
    tag = "Torrents",
    responses((status = 200, body = apitorrent_types::TorrentPreview))
)]
pub(crate) async fn inspect(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<InspectTorrentRequest>,
) -> Response {
    let Some(p) = ctx.principal.as_ref() else {
        return error(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            text!("sign in first"),
        )
        .into_response();
    };
    let spaces = match crate::space_routes::visible(&s, p, &std::collections::HashMap::new()) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let visible_ids: Vec<_> = spaces.iter().map(|sp| sp.id).collect();
    let writable_ids: Vec<_> = spaces
        .iter()
        .filter(|sp| sp.role >= SpaceRole::User)
        .map(|sp| sp.id)
        .collect();
    match s
        .core
        .inspect(&req.source, &visible_ids, &writable_ids)
        .await
    {
        Ok(preview) => Json(preview).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// One torrent, with its files, trackers, and peers.
#[utoipa::path(
    get,
    path = "/torrents/{id}",
    operation_id = "getTorrent",
    tag = "Torrents",
    responses((status = 200, body = TorrentDetail))
)]
pub(crate) async fn detail(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<Json<TorrentDetail>> {
    Ok(Json(s.core.detail(&here.key(id)).await?))
}

/// A torrent's piece map, or what changed in it.
///
/// Null while its files are being checked, or before it has its metadata.
#[utoipa::path(
    get,
    path = "/torrents/{id}/pieces",
    operation_id = "getPieces",
    tag = "Torrents",
    params(PieceMapQuery),
    responses((status = 200, body = Option<PieceMapUpdate>))
)]
pub(crate) async fn pieces(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Query(q): Query<PieceMapQuery>,
) -> ApiResult<Json<Option<PieceMapUpdate>>> {
    Ok(Json(s.core.piece_map(&here.key(id), q.since).await?))
}

/// What a `.torrent` file is sent as.
pub(crate) const TORRENT: &str = "application/x-bittorrent";

/// A torrent's `.torrent` file, with the trackers it has now.
///
/// For users of the space, not its viewers: tracker passkeys are in the file.
#[utoipa::path(
    get,
    path = "/torrents/{id}/torrent",
    operation_id = "exportTorrent",
    tag = "Torrents",
    responses((status = 200, body = Binary, content_type = "application/x-bittorrent"))
)]
pub(crate) async fn export(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.export_torrent(&here.key(id)).await {
        Ok((name, bytes)) => save_as(&format!("{name}.torrent"), TORRENT, bytes),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Several torrents' `.torrent` files, in a zip.
///
/// For users of the space, not its viewers: tracker passkeys are in the files.
#[utoipa::path(
    post,
    path = "/torrents/export",
    operation_id = "exportTorrents",
    tag = "Torrents",
    responses((status = 200, body = Binary, content_type = "application/zip"))
)]
pub(crate) async fn export_many(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<ExportTorrentsRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    let keys: Vec<_> = req.ids.into_iter().map(|id| here.key(id)).collect();
    match s.core.export_torrents(&keys).await {
        Ok(zip) => save_as("torrents.zip", "application/zip", file_body(&s.core, zip)),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Pause a torrent.
#[utoipa::path(
    post,
    path = "/torrents/{id}/pause",
    operation_id = "pauseTorrent",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn pause(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.core.pause(&here.key(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Resume a torrent.
#[utoipa::path(
    post,
    path = "/torrents/{id}/resume",
    operation_id = "resumeTorrent",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn resume(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.core.resume(&here.key(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Check a torrent's files on disk again.
#[utoipa::path(
    post,
    path = "/torrents/{id}/recheck",
    operation_id = "recheckTorrent",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn recheck(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.core.recheck(&here.key(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Announce a torrent to its trackers, now or as soon as each allows.
#[utoipa::path(
    post,
    path = "/torrents/{id}/announce",
    operation_id = "announceTorrent",
    tag = "Torrents",
    responses((status = 200, body = apitorrent_types::announce::TorrentAnnounce))
)]
pub(crate) async fn announce(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<Json<apitorrent_types::announce::TorrentAnnounce>> {
    Ok(Json(s.core.announce_now(&here.key(id)).await?))
}

/// Announce several torrents to their trackers now.
///
/// Answers for each torrent. One that can't announce doesn't fail the request.
#[utoipa::path(
    post,
    path = "/torrents/announce",
    operation_id = "announceTorrents",
    tag = "Torrents",
    responses((status = 200, body = apitorrent_types::announce::AnnounceReport))
)]
pub(crate) async fn announce_many(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<apitorrent_types::announce::AnnounceRequest>,
) -> Json<apitorrent_types::announce::AnnounceReport> {
    Json(s.core.announce_many(here.id(), &req.ids).await)
}

/// Choose which files to download, and how urgently.
#[utoipa::path(
    put,
    path = "/torrents/{id}/files/priorities",
    operation_id = "setFilePriorities",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_priorities(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<SetFilePrioritiesRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .set_file_priorities(&here.key(id), &req.priorities)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Choose what happens to parts of files that aren't wanted.
#[utoipa::path(
    put,
    path = "/torrents/{id}/unwanted-policy",
    operation_id = "setUnwantedPolicy",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_unwanted_policy(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<SetUnwantedPolicyRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .set_unwanted_policy(&here.key(id), req.policy)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Write out files that were held back.
#[utoipa::path(
    post,
    path = "/torrents/{id}/held/release",
    operation_id = "releaseHeldFiles",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn release_held(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<ReleaseHeldRequest>,
) -> ApiResult<StatusCode> {
    s.core.release_held(&here.key(id), req.files).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Speeds, connections, and reachability right now.
#[utoipa::path(
    get,
    path = "/stats",
    operation_id = "getStats",
    tag = "Server",
    responses((status = 200, body = SessionStats))
)]
pub(crate) async fn stats(State(s): State<AppState>, here: Here) -> Json<SessionStats> {
    Json(s.core.session_stats(here.id()))
}

/// What was downloaded and uploaded, in all and over time.
///
/// The space's, or with `server=true` the whole server's, for server admins.
#[utoipa::path(
    get,
    path = "/transfer",
    operation_id = "getTransfer",
    tag = "Server",
    params(TransferQuery),
    responses((status = 200, body = apitorrent_types::transfer::TransferHistory))
)]
pub(crate) async fn transfer(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
    Query(q): Query<TransferQuery>,
) -> Response {
    if q.server
        && let Err(e) = server_admin(&ctx)
    {
        return e.into_response();
    }
    let space = (!q.server).then(|| here.id());
    match s
        .core
        .transfer_history(space, q.range, q.zone.as_deref())
        .await
    {
        Ok(h) => Json(h).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// The disks that hold the space's files, with their free space.
#[utoipa::path(
    get,
    path = "/storage",
    operation_id = "getStorage",
    tag = "Server",
    responses((status = 200, body = Vec<apitorrent_types::storage::StorageVolume>))
)]
pub(crate) async fn storage(
    State(s): State<AppState>,
    here: Here,
) -> ApiResult<Json<Vec<apitorrent_types::storage::StorageVolume>>> {
    Ok(Json(s.core.storage_volumes(here.id()).await?))
}

/// Ask a public service to connect to the peer port.
///
/// The server makes the request, which names only the port.
#[utoipa::path(
    post,
    path = "/port-check",
    operation_id = "checkPort",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::PortCheckResponse))
)]
pub(crate) async fn check_port(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<apitorrent_types::PortCheckRequest>,
) -> ApiResult<Json<apitorrent_types::PortCheckResponse>> {
    Ok(Json(s.core.check_port(req.service, here.id()).await?))
}

/// The server's network interfaces, and the ones torrents and the web UI use.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/network",
    operation_id = "getNetwork",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::network::NetworkOverview))
)]
pub(crate) async fn network(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let mut overview = s.core.network_overview().await;
    if let Some(listeners) = &s.listeners {
        overview.web = listeners.status().await;
    }
    apitorrent_core::routes::add_the_servers_own(
        &mut overview.routes,
        overview.web.as_ref(),
        s.updates.is_some(),
        &overview.interfaces,
    );
    Json(overview).into_response()
}

fn no_listeners() -> Response {
    error(
        StatusCode::CONFLICT,
        "not_in_settings",
        text!("where this server listens isn't chosen in the settings"),
    )
    .into_response()
}

impl IntoResponse for ChangeError {
    fn into_response(self) -> Response {
        let message = self.text();
        let (status, code) = match self {
            ChangeError::Core(e) => return Failure(e).into_response(),
            ChangeError::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
            ChangeError::InsecureLan => (StatusCode::BAD_REQUEST, "insecure_lan"),
            ChangeError::Unreachable => (StatusCode::CONFLICT, "unreachable"),
            ChangeError::Over => (StatusCode::CONFLICT, "trial_over"),
            ChangeError::WrongAddress => (StatusCode::CONFLICT, "wrong_address"),
        };
        error(status, code, message).into_response()
    }
}

/// Choose the network interfaces the web UI and API listen on.
///
/// Server admins only. When the address this request came in on isn't among them, the change
/// is on trial until it is confirmed.
#[utoipa::path(
    put,
    path = "/network/web",
    operation_id = "setWebNetwork",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::network::WebNetwork))
)]
pub(crate) async fn set_web_network(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    local: Option<Extension<Local>>,
    Json(body): Json<SetWebNetwork>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let Some(listeners) = &s.listeners else {
        return no_listeners();
    };
    let via = local.map(|Extension(l)| l.0);
    match listeners.choose(&s.core, body.interfaces, via).await {
        Ok(now) => Json(now).into_response(),
        Err(e) => e.into_response(),
    }
}

/// Confirm a change of network interfaces from a new address.
///
/// The token from the change is the permission.
#[utoipa::path(
    post,
    path = "/network/web/confirm",
    operation_id = "confirmWebNetwork",
    tag = "Settings",
    responses((status = 204))
)]
pub(crate) async fn confirm_web_network(
    State(s): State<AppState>,
    local: Option<Extension<Local>>,
    Json(body): Json<ConfirmWebNetwork>,
) -> Response {
    let Some(listeners) = &s.listeners else {
        return no_listeners();
    };
    let via = local.map(|Extension(l)| l.0);
    match listeners.confirm(&s.core, &body.token, via).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => e.into_response(),
    }
}

/// Undo a change of network interfaces that is on trial.
///
/// Server admins only.
#[utoipa::path(
    delete,
    path = "/network/web/trial",
    operation_id = "undoWebNetwork",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::network::WebNetwork))
)]
pub(crate) async fn undo_web_network(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    let Some(listeners) = &s.listeners else {
        return no_listeners();
    };
    match listeners.cancel().await {
        Ok(now) => Json(now).into_response(),
        Err(e) => e.into_response(),
    }
}

/// The programs that run when a torrent is added or finishes.
///
/// Server admins only. They are set when the server starts, never through the API.
#[utoipa::path(
    get,
    path = "/programs",
    operation_id = "getPrograms",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::programs::ProgramsStatus))
)]
pub(crate) async fn programs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    // Read only, and it stays that way: whoever could set them here could run anything on the
    // server.
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.programs()).into_response()
}

/// The server's settings.
///
/// Secrets are left out. Those who can't change the settings also don't see the blocklist's
/// URL when it may hold a credential.
#[utoipa::path(
    get,
    path = "/settings",
    operation_id = "getSettings",
    tag = "Settings",
    responses((status = 200, body = Settings))
)]
pub(crate) async fn get_settings(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Json<Settings> {
    let settings = s.core.settings();
    Json(if server_admin(&ctx).is_ok() {
        settings.redacted()
    } else {
        settings.redacted_for_viewers()
    })
}

/// Change the server's settings.
///
/// Server admins only. Send the whole object, as `GET` answers it, with the changes. Secrets
/// left out stay as they are.
#[utoipa::path(
    put,
    path = "/settings",
    operation_id = "setSettings",
    tag = "Settings",
    responses((status = 204))
)]
pub(crate) async fn put_settings(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<Settings>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.set_settings(req).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Set a torrent's own speed and connection limits.
#[utoipa::path(
    put,
    path = "/torrents/{id}/limits",
    operation_id = "setLimits",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_limits(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<TorrentLimits>,
) -> ApiResult<StatusCode> {
    s.core.set_torrent_limits(&here.key(id), req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Set when a torrent stops seeding.
#[utoipa::path(
    put,
    path = "/torrents/{id}/seed-limits",
    operation_id = "setSeedLimits",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_seed_limits(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::SetSeedLimitsRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_seed_limits(&here.key(id), req.limits).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Set the order a torrent's files download in.
#[utoipa::path(
    put,
    path = "/torrents/{id}/file-order",
    operation_id = "setFileOrder",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_file_order(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetFileOrderRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_file_order(&here.key(id), req.order).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Download each file's first and last pieces first, or stop doing so.
#[utoipa::path(
    put,
    path = "/torrents/{id}/first-last",
    operation_id = "setFirstLast",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_first_last(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetFirstLastRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_first_last(&here.key(id), req.on).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Turn super-seeding on or off.
#[utoipa::path(
    put,
    path = "/torrents/{id}/super-seed",
    operation_id = "setSuperSeed",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_super_seed(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetSuperSeedRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_super_seed(&here.key(id), req.on).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Choose files to download from start to end.
#[utoipa::path(
    put,
    path = "/torrents/{id}/sequential",
    operation_id = "setSequential",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_sequential(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetSequentialRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_sequential(&here.key(id), &req.files).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Set where a torrent's finished files move.
#[utoipa::path(
    put,
    path = "/torrents/{id}/move-completed",
    operation_id = "setMoveCompleted",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_move_completed(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetMoveCompletedRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .set_move_completed(&here.key(id), req.settings)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Set whether a torrent's archives are unpacked when it finishes.
#[utoipa::path(
    put,
    path = "/torrents/{id}/unpack",
    operation_id = "setUnpack",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_unpack(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::unpack::SetUnpackRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_unpack(&here.key(id), req.settings).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Set the password of a torrent's archives.
///
/// It is stored with the torrent, for reading what is in them and for unpacking them.
#[utoipa::path(
    put,
    path = "/torrents/{id}/archivePassword",
    operation_id = "setArchivePassword",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_archive_password(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::unpack::SetArchivePasswordRequest>,
) -> ApiResult<StatusCode> {
    let key = here.key(id);
    s.core.set_archive_password(&key, req.password).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Unpack a torrent's archives now.
///
/// All that are complete and aren't unpacked yet, whatever the settings say. A job of the
/// space does it; the torrent's `archives` say how each went.
#[utoipa::path(
    post,
    path = "/torrents/{id}/unpack",
    operation_id = "unpackTorrent",
    tag = "Torrents",
    responses((status = 202, description = "Queued"))
)]
pub(crate) async fn unpack_now(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::unpack::UnpackRequest>,
) -> ApiResult<StatusCode> {
    s.core.unpack_now(&here.key(id), req).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Rename a torrent in the list.
///
/// Its files keep their names.
#[utoipa::path(
    put,
    path = "/torrents/{id}/name",
    operation_id = "setName",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_name(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetNameRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .rename_torrent(&here.key(id), req.name.as_deref())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Rename one of a torrent's files or folders on disk.
#[utoipa::path(
    post,
    path = "/torrents/{id}/rename",
    operation_id = "renamePath",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn rename(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::RenamePathRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .rename_path(&here.key(id), &req.from, &req.to)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Set or clear a torrent's label.
#[utoipa::path(
    put,
    path = "/torrents/{id}/label",
    operation_id = "setLabel",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_label(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<SetLabelRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_label(&here.key(id), req.label).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Replace a torrent's tags.
#[utoipa::path(
    put,
    path = "/torrents/{id}/tags",
    operation_id = "setTags",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_tags(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<SetTagsRequest>,
) -> ApiResult<StatusCode> {
    s.core
        .edit_tags(&here.key(id), &TagEdit::replace(req.tags))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Replace a torrent's trackers.
#[utoipa::path(
    put,
    path = "/torrents/{id}/trackers",
    operation_id = "setTrackers",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_trackers(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<SetTrackersRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_trackers(&here.key(id), req.tiers).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Move a torrent to other networks: the ordinary one, I2P, or both.
///
/// On I2P it uses nothing else, and waits while the I2P router can't be reached. On both, whoever
/// meets it in both places can tell that they are the same client, so I2P no longer hides the
/// server's IP address. Its connections on a network it leaves are closed.
#[utoipa::path(
    put,
    path = "/torrents/{id}/network",
    operation_id = "setNetwork",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn set_network(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::i2p::SetNetworkRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_network(&here.key(id), req.network).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// How long adding peers waits to see whether they connect.
const PEERS_PATIENCE: Duration = Duration::from_secs(6);

/// Try peers for a torrent.
///
/// They are tried before all others, and are subject to everything other peers are: bans, the
/// blocklist, the proxy, the network interfaces, and the connection limits. Answers for each one
/// whether it connected, or what stopped it, after 6 seconds at most. A private torrent answers
/// 409: its peers come from its trackers alone.
#[utoipa::path(
    post,
    path = "/torrents/{id}/peers",
    operation_id = "addPeers",
    tag = "Torrents",
    responses((status = 200, body = AddPeersReport))
)]
pub(crate) async fn add_peers(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<AddPeersRequest>,
) -> ApiResult<Json<AddPeersReport>> {
    let key = here.key(id);
    let report = s.core.add_peers(&key, &req.peers, PEERS_PATIENCE).await?;
    Ok(Json(report))
}

/// Change settings of several torrents at once.
///
/// Answers what changed and what didn't, for each torrent. One that can't be changed doesn't
/// fail the request.
#[utoipa::path(
    patch,
    path = "/torrents",
    operation_id = "editTorrents",
    tag = "Torrents",
    responses((status = 200, body = BulkReport))
)]
pub(crate) async fn bulk_edit(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<BulkEdit>,
) -> Json<BulkReport> {
    Json(s.core.bulk_edit(here.id(), req).await)
}

/// The settings that can be changed for several torrents at once.
#[utoipa::path(
    post,
    path = "/torrents/settings",
    operation_id = "getTorrentSettings",
    tag = "Torrents",
    responses((status = 200, body = Vec<TorrentSettings>))
)]
pub(crate) async fn torrent_settings(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<TorrentSettingsRequest>,
) -> Json<Vec<TorrentSettings>> {
    Json(s.core.torrent_settings(here.id(), &req.ids))
}

/// Move a torrent up or down in the queue.
#[utoipa::path(
    post,
    path = "/torrents/{id}/queue",
    operation_id = "moveInQueue",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn queue_move(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<QueueMoveRequest>,
) -> ApiResult<StatusCode> {
    s.core.queue_move(&here.key(id), req.to).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Run a torrent whatever the queue says, or stop doing so.
#[utoipa::path(
    put,
    path = "/torrents/{id}/force-start",
    operation_id = "forceStart",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn force_start(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::ForceStartRequest>,
) -> ApiResult<StatusCode> {
    s.core.force_start(&here.key(id), req.on).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Place torrents before or after another in the queue.
#[utoipa::path(
    post,
    path = "/torrents/queue",
    operation_id = "placeInQueue",
    tag = "Torrents",
    responses((status = 204))
)]
pub(crate) async fn queue_place(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<QueuePlaceRequest>,
) -> ApiResult<StatusCode> {
    s.core.queue_place(here.id(), req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Import another client's torrents.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/{client}",
    operation_id = "importClient",
    tag = "Import",
    params(ClientKind),
    responses((status = 200, body = ImportReport))
)]
pub(crate) async fn import_client(
    State(s): State<AppState>,
    here: Here,
    Path(client): Path<ClientKind>,
    Json(req): Json<ImportRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.import_client(here.id(), client, req).await {
        Ok(r) => Json::<ImportReport>(r).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Import another client's torrents in the background.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/{client}/jobs",
    operation_id = "startImport",
    tag = "Import",
    params(ClientKind),
    responses((status = 202, body = apitorrent_types::Job))
)]
pub(crate) async fn start_import(
    State(s): State<AppState>,
    here: Here,
    Path(client): Path<ClientKind>,
    Json(req): Json<ImportRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.start_import(here.id(), client, req) {
        Ok(job) => (StatusCode::ACCEPTED, Json(job)).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Pause imported torrents in the client they came from, in the background.
///
/// They run here then, as with `POST /import/take-over`. Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/take-over/jobs",
    operation_id = "startTakeOver",
    tag = "Import",
    responses((status = 202, body = apitorrent_types::Job))
)]
pub(crate) async fn start_take_over(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<apitorrent_types::TakeOverRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.start_take_over(here.id(), req) {
        Ok(job) => (StatusCode::ACCEPTED, Json(job)).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// What another client holds, for choosing what to import.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/{client}/preview",
    operation_id = "previewImport",
    tag = "Import",
    params(ClientKind),
    responses((status = 200, body = apitorrent_types::ImportPreview))
)]
pub(crate) async fn preview_import(
    State(s): State<AppState>,
    here: Here,
    Path(client): Path<ClientKind>,
    Json(req): Json<apitorrent_types::ImportPreviewRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.preview_import(here.id(), client, req).await {
        Ok(p) => Json(p).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Sign in to another machine, to move torrents here from a client there.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/machines",
    operation_id = "connectMachine",
    tag = "Import",
    responses((status = 200, body = moves::ConnectMachineAnswer))
)]
pub(crate) async fn connect_machine(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<moves::ConnectMachineRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.connect_machine(here.id(), req).await {
        Ok(a) => Json(a).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// The SSH key this server signs in to another machine with.
///
/// Admins of the space only. It is made the first time.
#[utoipa::path(
    post,
    path = "/import/machines/key",
    operation_id = "getMachineKey",
    tag = "Import",
    responses((status = 200, body = moves::MachineKey))
)]
pub(crate) async fn machine_key(
    State(s): State<AppState>,
    here: Here,
    Json(machine): Json<moves::RemoteMachine>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.machine_key(here.id(), &machine).await {
        Ok(k) => Json(k).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Start moving torrents here from a client on another machine.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/{client}/move",
    operation_id = "startMove",
    tag = "Import",
    params(ClientKind),
    responses((status = 202, body = moves::Move))
)]
pub(crate) async fn start_move(
    State(s): State<AppState>,
    here: Here,
    Path(client): Path<ClientKind>,
    Json(req): Json<moves::MoveRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.start_move(here.id(), client, req).await {
        Ok(m) => (StatusCode::ACCEPTED, Json(m)).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// The moves into the space from other machines.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/import/moves",
    operation_id = "listMoves",
    tag = "Import",
    responses((status = 200, body = Vec<moves::Move>))
)]
pub(crate) async fn moves(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.moves(here.id()).await {
        Ok(m) => Json(m).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// One move, and how far it is.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/import/moves/{id}",
    operation_id = "getMove",
    tag = "Import",
    responses((status = 200, body = moves::Move))
)]
pub(crate) async fn get_move(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<i64>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.get_move(here.id(), id).await {
        Ok(m) => Json(m).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Go on with a move that has stopped.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/moves/{id}/resume",
    operation_id = "resumeMove",
    tag = "Import",
    responses((status = 202, body = moves::Move))
)]
pub(crate) async fn resume_move(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<i64>,
    Json(req): Json<moves::ResumeMoveRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.resume_move(here.id(), id, req).await {
        Ok(m) => (StatusCode::ACCEPTED, Json(m)).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Clear away a move that isn't running.
///
/// Admins of the space only. What it moved stays.
#[utoipa::path(
    delete,
    path = "/import/moves/{id}",
    operation_id = "forgetMove",
    tag = "Import",
    responses((status = 204))
)]
pub(crate) async fn forget_move(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<i64>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.forget_move(here.id(), id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// The clients whose new torrents are imported as they appear.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/import/following",
    operation_id = "followedClients",
    tag = "Import",
    responses((status = 200, body = Vec<FollowedClient>))
)]
pub(crate) async fn followed_clients(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.followed(here.id()).await {
        Ok(f) => Json(f).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Import a client's new torrents as they appear.
///
/// Its files are read every minute. Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/following",
    operation_id = "followClient",
    tag = "Import",
    responses((status = 200, body = FollowedClient))
)]
pub(crate) async fn follow_client(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<FollowRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.follow(here.id(), req).await {
        Ok(f) => Json(f).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Choose what happens to a client's new torrents.
///
/// Admins of the space only.
#[utoipa::path(
    put,
    path = "/import/following/{id}",
    operation_id = "updateFollowedClient",
    tag = "Import",
    responses((status = 204))
)]
pub(crate) async fn update_followed_client(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<i64>,
    Json(req): Json<UpdateFollowRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    let done = s.core.set_follow_take_over(here.id(), id, req.take_over);
    match done.await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Import no more new torrents from a client.
///
/// Admins of the space only. What came in stays.
#[utoipa::path(
    delete,
    path = "/import/following/{id}",
    operation_id = "unfollowClient",
    tag = "Import",
    responses((status = 204))
)]
pub(crate) async fn unfollow_client(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<i64>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.unfollow(here.id(), id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// The other clients found on the server.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/import/found",
    operation_id = "findClients",
    tag = "Import",
    responses((status = 200, body = Vec<apitorrent_types::ClientInstall>))
)]
pub(crate) async fn find_clients(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.find_clients(here.id()).await {
        Ok(f) => Json(f).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Imported torrents that the client they came from may still run.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/import/waiting",
    operation_id = "listImportsWaiting",
    tag = "Import",
    responses((status = 200, body = Vec<apitorrent_types::ImportSource>))
)]
pub(crate) async fn imports_waiting(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.imports_not_taken_over(here.id()).await {
        Ok(w) => Json(w).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Pause imported torrents in the client they came from, and run them here.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/import/take-over",
    operation_id = "takeOver",
    tag = "Import",
    responses((status = 200, body = apitorrent_types::TakeOverReport))
)]
pub(crate) async fn take_over(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<apitorrent_types::TakeOverRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.take_over(here.id(), &req).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// The space's tracker passkeys, masked.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/tracker-passkeys",
    operation_id = "listTrackerPasskeys",
    tag = "Torrents",
    responses((status = 200, body = Vec<apitorrent_types::TrackerPasskey>))
)]
pub(crate) async fn tracker_passkeys(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    Json(s.core.tracker_passkeys(here.id())).into_response()
}

/// Change a tracker passkey on every torrent in the space that uses it.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/tracker-passkeys/replace",
    operation_id = "replaceTrackerPasskey",
    tag = "Torrents",
    responses((status = 200, body = apitorrent_types::ReplacePasskeyReport))
)]
pub(crate) async fn replace_tracker_passkey(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<apitorrent_types::ReplacePasskeyRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.replace_tracker_passkey(here.id(), req).await {
        Ok(r) => Json(r).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// The banned peers.
#[utoipa::path(
    get,
    path = "/bans",
    operation_id = "listBans",
    tag = "Settings",
    responses((status = 200, body = Vec<Ban>))
)]
pub(crate) async fn bans(State(s): State<AppState>) -> Json<Vec<Ban>> {
    Json(s.core.bans())
}

/// Ban a peer's address.
///
/// Server admins only: bans apply to every space.
#[utoipa::path(
    post,
    path = "/bans",
    operation_id = "banPeer",
    tag = "Settings",
    responses((status = 204))
)]
pub(crate) async fn ban(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<BanRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.ban(&req.ip) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Lift a ban.
///
/// Server admins only.
#[utoipa::path(
    delete,
    path = "/bans/{ip}",
    operation_id = "unbanPeer",
    tag = "Settings",
    responses((status = 204))
)]
pub(crate) async fn unban(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(ip): Path<String>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.unban(&ip) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// The blocklist in force, and how its last refresh went.
#[utoipa::path(
    get,
    path = "/blocklist",
    operation_id = "getBlocklist",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::blocklist::BlocklistStatus))
)]
pub(crate) async fn blocklist(
    State(s): State<AppState>,
) -> Json<apitorrent_types::blocklist::BlocklistStatus> {
    Json(s.core.blocklist_status())
}

/// The database that peers' countries are looked up in.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/peer-countries",
    operation_id = "getPeerCountries",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::countries::PeerCountriesStatus))
)]
pub(crate) async fn peer_countries(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    // An error can name a file on the server.
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.peer_countries_status()).into_response()
}

/// How the watch folders are doing.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/watch-folders",
    operation_id = "listWatchFolders",
    tag = "Settings",
    responses((status = 200, body = Vec<apitorrent_types::watch::WatchFolderStatus>))
)]
pub(crate) async fn watch_folders(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.watch_folder_status()).into_response()
}

/// Load the blocklist again now.
///
/// Server admins only. Answers at once; `GET /blocklist` says how it went.
#[utoipa::path(
    post,
    path = "/blocklist/refresh",
    operation_id = "refreshBlocklist",
    tag = "Settings",
    responses((status = 202, body = apitorrent_types::blocklist::BlocklistStatus))
)]
pub(crate) async fn refresh_blocklist(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.refresh_blocklist() {
        Ok(status) => (StatusCode::ACCEPTED, Json(status)).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Turn the alternative speed limits on or off.
///
/// Server admins only: they are the whole server's limits.
#[utoipa::path(
    put,
    path = "/alt-speeds",
    operation_id = "setAltSpeeds",
    tag = "Settings",
    responses((status = 200, body = apitorrent_types::speeds::AltSpeedsStatus))
)]
pub(crate) async fn set_alt_speeds(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<apitorrent_types::speeds::AltSpeedsRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.set_alt_speeds(req.on).await {
        Ok(status) => Json(status).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoveQuery {
    /// Remove the files too: to the trash or for good, whichever the settings say, unless
    /// `trash` does.
    #[serde(default)]
    delete_files: bool,
    /// `true` moves the files to the trash, also without `deleteFiles`: a server that doesn't
    /// know it then keeps them. `false` with `deleteFiles` deletes them for good.
    trash: Option<bool>,
}

/// Remove a torrent, and its files if asked.
#[utoipa::path(
    delete,
    path = "/torrents/{id}",
    operation_id = "removeTorrent",
    tag = "Torrents",
    params(RemoveQuery),
    responses((status = 204))
)]
pub(crate) async fn remove(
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
    s.core.remove_with(&here.key(id), files).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn not_found() -> impl IntoResponse {
    error(
        StatusCode::NOT_FOUND,
        "not_found",
        text!("no such endpoint"),
    )
}
