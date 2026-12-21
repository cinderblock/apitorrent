//! HTTP handlers.

use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use apitorrent_core::CoreError;
use apitorrent_core::trash::RemovedFiles;
use apitorrent_types::bulk::{BulkEdit, BulkReport, TorrentSettings, TorrentSettingsRequest};
use apitorrent_types::moves;
use apitorrent_types::network::{ConfirmWebNetwork, SetWebNetwork};
use apitorrent_types::pieces::{PieceMapQuery, PieceMapUpdate};
use apitorrent_types::tags::TagEdit;
use apitorrent_types::transfer::TransferQuery;
use apitorrent_types::{
    API_VERSION, AddTorrentRequest, AddTorrentResponse, ApiError, Ban, BanRequest, ClientKind,
    ExportTorrentsRequest, ImportReport, ImportRequest, InspectTorrentRequest, QueueMoveRequest,
    QueuePlaceRequest, ReleaseHeldRequest, ServerInfo, SessionStats, SetFilePrioritiesRequest,
    SetLabelRequest, SetTagsRequest, SetTrackersRequest, SetUnwantedPolicyRequest, Settings,
    TorrentDetail, TorrentLimits,
};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::download::{file_body, save_as};
use crate::listen::{ChangeError, Local};
use crate::space::{Here, server_admin};
use apitorrent_types::spaces::SpaceRole;

pub(crate) fn error(status: StatusCode, code: &str, message: &str) -> (StatusCode, Json<ApiError>) {
    (
        status,
        Json(ApiError {
            code: code.to_owned(),
            message: message.to_owned(),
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
            CoreError::InvalidTorrent(_) | CoreError::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            CoreError::Duplicate
            | CoreError::OtherOwner(_)
            | CoreError::Busy(_)
            | CoreError::NeedsCopy(_)
            | CoreError::Trash(_) => StatusCode::CONFLICT,
            CoreError::NotFound => StatusCode::NOT_FOUND,
            // Not 502: a reverse proxy may put its own error page in its place.
            CoreError::Fetch(_) => StatusCode::UNPROCESSABLE_ENTITY,
            CoreError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
            CoreError::Database(_) | CoreError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = if status == StatusCode::INTERNAL_SERVER_ERROR {
            // Internal details go to the log, not to clients.
            tracing::error!(error = %self.0, "request failed");
            "internal error".to_owned()
        } else {
            self.0.to_string()
        };
        error(status, self.0.code(), &message).into_response()
    }
}

type ApiResult<T> = Result<T, Failure>;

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
        // `/backups` (server admins) and `Settings.backup`.
        "backup",
        // `GET /torrents/{id}/pieces`.
        "piece-map",
        // `GET /transfer`.
        "transfer-history",
        // `GET /log` and `GET /log/file` (server admins).
        "log",
    ]
    .map(str::to_owned)
    .into();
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

/// The storage roots, so a desktop client can map them to local paths.
pub(crate) async fn roots(State(s): State<AppState>) -> Json<Vec<apitorrent_types::StorageRoot>> {
    Json(s.core.storage_roots())
}

/// Set where other machines reach a storage root (UNC, `smb://`, `nfs://`, `https://`).
/// Roots belong to the instance: server admins only.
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

/// Check from the daemon that a web locator serves a storage root (it fetches the root's
/// marker file there). Server admins only: it makes the daemon fetch a URL.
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

#[derive(Debug, Deserialize)]
pub(crate) struct ListQuery {
    /// `all`: every space's torrents (server admins only).
    space: Option<String>,
}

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

pub(crate) async fn add(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<AddTorrentRequest>,
) -> ApiResult<(StatusCode, Json<AddTorrentResponse>)> {
    let id = s.core.add(here.id(), req).await?;
    Ok((StatusCode::CREATED, Json(AddTorrentResponse { id })))
}

/// `POST /torrents/inspect`: parse a `.torrent` file or magnet link without adding it,
/// reporting its files, trackers, existing space presence, and auto-matched space.
pub(crate) async fn inspect(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<InspectTorrentRequest>,
) -> Response {
    let Some(p) = ctx.principal.as_ref() else {
        return error(StatusCode::UNAUTHORIZED, "unauthenticated", "sign in first").into_response();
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

pub(crate) async fn detail(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<Json<TorrentDetail>> {
    Ok(Json(s.core.detail(&here.key(id)).await?))
}

/// `GET /torrents/{id}/pieces?since=…`: its piece map, or what changed in it. Null while its
/// files are being checked, or it has no metadata yet.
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

/// `GET /torrents/{id}/torrent`: its `.torrent` file, with the trackers it has now. For those
/// who may change torrents here: the space's tracker passkeys are in it.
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

/// `POST /torrents/export`: the same of several torrents, in a zip.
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
        Ok(zip) => save_as("torrents.zip", "application/zip", file_body(zip)),
        Err(e) => Failure::from(e).into_response(),
    }
}

pub(crate) async fn pause(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.core.pause(&here.key(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn resume(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.core.resume(&here.key(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /torrents/{id}/recheck`: verify its pieces on disk again.
pub(crate) async fn recheck(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.core.recheck(&here.key(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /torrents/{id}/announce`: announce to its trackers now, or as soon as each allows.
pub(crate) async fn announce(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> ApiResult<Json<apitorrent_types::announce::TorrentAnnounce>> {
    Ok(Json(s.core.announce_now(&here.key(id)).await?))
}

/// `POST /torrents/announce`: the same for several of the space's torrents. Answers per
/// torrent; ones that can't announce don't fail the request.
pub(crate) async fn announce_many(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<apitorrent_types::announce::AnnounceRequest>,
) -> Json<apitorrent_types::announce::AnnounceReport> {
    Json(s.core.announce_many(here.id(), &req.ids).await)
}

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

pub(crate) async fn release_held(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<ReleaseHeldRequest>,
) -> ApiResult<StatusCode> {
    s.core.release_held(&here.key(id), req.files).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn stats(State(s): State<AppState>, here: Here) -> Json<SessionStats> {
    Json(s.core.session_stats(here.id()))
}

/// `GET /transfer?range=…`: what this space transferred, in all and over time. With
/// `server=true` the whole server, for server admins: it counts spaces they may not be in.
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

/// The filesystems holding this space's storage folders and torrents, with their free
/// space, for the status bar. Any member: the paths are already in the torrents' save paths.
pub(crate) async fn storage(
    State(s): State<AppState>,
    here: Here,
) -> ApiResult<Json<Vec<apitorrent_types::storage::StorageVolume>>> {
    Ok(Json(s.core.storage_volumes(here.id()).await?))
}

/// Ask a public service to connect back to the peer port. The daemon makes the request,
/// so the service tests the daemon's address; it names only the port.
pub(crate) async fn check_port(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<apitorrent_types::PortCheckRequest>,
) -> ApiResult<Json<apitorrent_types::PortCheckResponse>> {
    Ok(Json(s.core.check_port(req.service, here.id()).await?))
}

/// The server's network interfaces, and how those that torrents may use are doing: server
/// admins only, who can change which ones they use.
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
    Json(overview).into_response()
}

fn no_listeners() -> Response {
    error(
        StatusCode::CONFLICT,
        "not_in_settings",
        "where this server listens isn't chosen in the settings",
    )
    .into_response()
}

impl IntoResponse for ChangeError {
    fn into_response(self) -> Response {
        let (status, code) = match self {
            ChangeError::Core(e) => return Failure(e).into_response(),
            ChangeError::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
            ChangeError::InsecureLan => (StatusCode::BAD_REQUEST, "insecure_lan"),
            ChangeError::Unreachable => (StatusCode::CONFLICT, "unreachable"),
            ChangeError::Over => (StatusCode::CONFLICT, "trial_over"),
            ChangeError::WrongAddress => (StatusCode::CONFLICT, "wrong_address"),
        };
        error(status, code, &self.to_string()).into_response()
    }
}

/// Choose the network interfaces the web UI and API listen on: server admins only. On trial
/// when the address the request came in on isn't one of them (see `listen`).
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

/// Confirm a change on trial, from one of its addresses. The token is the permission.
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

/// Undo a change on trial now.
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

/// Which programs run when torrents are added or finish. Read only, and it stays that way:
/// whoever could set them here could run anything on the server.
pub(crate) async fn programs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.programs()).into_response()
}

/// Secrets (the proxy password) are left out; see [`Settings::redacted`]. Those who can't
/// change the settings also don't see what may be a credential in the blocklist's URL.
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

/// The instance's settings apply to every space: server admins only.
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

pub(crate) async fn set_limits(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<TorrentLimits>,
) -> ApiResult<StatusCode> {
    s.core.set_torrent_limits(&here.key(id), req).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn set_seed_limits(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::SetSeedLimitsRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_seed_limits(&here.key(id), req.limits).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn set_file_order(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetFileOrderRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_file_order(&here.key(id), req.order).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn set_first_last(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetFirstLastRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_first_last(&here.key(id), req.on).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn set_super_seed(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetSuperSeedRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_super_seed(&here.key(id), req.on).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn set_sequential(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::files::SetSequentialRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_sequential(&here.key(id), &req.files).await?;
    Ok(StatusCode::NO_CONTENT)
}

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

pub(crate) async fn set_label(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<SetLabelRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_label(&here.key(id), req.label).await?;
    Ok(StatusCode::NO_CONTENT)
}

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

/// An entry's own tracker list (the space's users; viewers are refused before this).
pub(crate) async fn set_trackers(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<SetTrackersRequest>,
) -> ApiResult<StatusCode> {
    s.core.set_trackers(&here.key(id), req.tiers).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PATCH /torrents`: change settings on several of the space's torrents. Answers with
/// what changed and what didn't, per torrent; refused ids don't fail the request.
pub(crate) async fn bulk_edit(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<BulkEdit>,
) -> Json<BulkReport> {
    Json(s.core.bulk_edit(here.id(), req).await)
}

/// `POST /torrents/settings`: the settings a bulk edit changes, for each torrent asked.
pub(crate) async fn torrent_settings(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<TorrentSettingsRequest>,
) -> Json<Vec<TorrentSettings>> {
    Json(s.core.torrent_settings(here.id(), &req.ids))
}

pub(crate) async fn queue_move(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<QueueMoveRequest>,
) -> ApiResult<StatusCode> {
    s.core.queue_move(&here.key(id), req.to).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /torrents/{id}/force-start`: run it whatever the queue says, or stop doing so.
pub(crate) async fn force_start(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(req): Json<apitorrent_types::ForceStartRequest>,
) -> ApiResult<StatusCode> {
    s.core.force_start(&here.key(id), req.on).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /torrents/queue`: place a block of torrents next to another in the queue.
pub(crate) async fn queue_place(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<QueuePlaceRequest>,
) -> ApiResult<StatusCode> {
    s.core.queue_place(here.id(), req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Import another client's torrents into the request's space: its admins only.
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

/// Start importing into the request's space in the background (its admins only). Answers
/// at once with the job; `GET /jobs/{id}` follows it.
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

/// Start a take-over in the background (the space's admins).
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

/// What another client holds, for choosing what to import (this space's admins).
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

/// Sign in to another machine to move torrents here from a client there (this space's admins).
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

/// The key to sign in to another machine with, made the first time (this space's admins).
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

/// Start moving torrents here from a client on another machine (this space's admins).
/// Answers at once.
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

/// The moves into the space from other machines (its admins).
pub(crate) async fn moves(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.moves(here.id()).await {
        Ok(m) => Json(m).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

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

/// Go on with a move that has stopped (the space's admins). Answers at once.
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

/// Clear a move away that doesn't run (the space's admins). What it moved stays.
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

/// The other clients' installations on the server, for the import wizard (this space's admins,
/// who can import from any of them).
pub(crate) async fn find_clients(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.find_clients(here.id()).await {
        Ok(f) => Json(f).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Imported torrents the client they came from may still run (the space's admins).
pub(crate) async fn imports_waiting(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.imports_not_taken_over(here.id()).await {
        Ok(w) => Json(w).into_response(),
        Err(e) => Failure(e).into_response(),
    }
}

/// Pause imported torrents in the client they came from and run them here (the space's admins).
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

/// The space's tracker passkeys, masked (the space's admins: they are its credentials).
pub(crate) async fn tracker_passkeys(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    Json(s.core.tracker_passkeys(here.id())).into_response()
}

/// Change one passkey on every torrent in the space that uses it.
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

pub(crate) async fn bans(State(s): State<AppState>) -> Json<Vec<Ban>> {
    Json(s.core.bans())
}

/// Bans apply to every space: server admins only.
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
pub(crate) async fn blocklist(
    State(s): State<AppState>,
) -> Json<apitorrent_types::blocklist::BlocklistStatus> {
    Json(s.core.blocklist_status())
}

/// `GET /peer-countries`: the database peers' countries are looked up in. Server admins only:
/// an error can name a file on the server.
pub(crate) async fn peer_countries(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.peer_countries_status()).into_response()
}

/// `GET /watch-folders`: how the watch folders that are on are doing. Server admins only:
/// they are part of the settings, and say what is on the server's disks.
pub(crate) async fn watch_folders(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    Json(s.core.watch_folder_status()).into_response()
}

/// `POST /blocklist/refresh`: load the list again now. Answers at once; `GET /blocklist`
/// says how it went. Server admins only: the list applies to every space.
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

/// `PUT /alt-speeds`: turn the alternative speed limits on or off. Server admins only: they
/// are the whole server's limits. `GET /stats` says which are in force.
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

#[derive(Debug, Deserialize)]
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
    error(StatusCode::NOT_FOUND, "not_found", "no such endpoint")
}
