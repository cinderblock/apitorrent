//! Making a torrent from files on the daemon's machine, or a pack of torrents the space has:
//! starting the job, and what can be done with the torrent it made. The hashing itself is a
//! background job (`GET /jobs`).
//!
//! The first reads any file the server may read, so it takes what browsing the server's
//! folders takes: a server admin, who must also be an admin of the space the job runs in. A
//! pack reads and writes only what the space's users can: it takes what adding a torrent does.

// Refusals are whole responses, built once per refused request; boxing them buys nothing.
#![allow(clippy::result_large_err)]

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_core::CoreError;
use apitorrent_types::create::CreateTorrentRequest;
use apitorrent_types::pack::{CreatePackRequest, PackPreviewRequest};
use apitorrent_types::spaces::SpaceRole;
use apitorrent_types::{Job, JobKind};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::download::save_as;
use crate::openapi::Binary;
use crate::routes::{Failure, TORRENT};
use crate::space::{Here, server_admin};

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(start))
        .routes(routes!(preview_pack))
        .routes(routes!(start_pack))
        .routes(routes!(jobs))
        .routes(routes!(job, forget))
        .routes(routes!(cancel))
        .routes(routes!(download))
        .routes(routes!(seed))
}

/// May the caller see this job? What is being made into a torrent names files on the
/// server, which only its admins may browse. A pack is of the space's own torrents, and what is
/// unpacked is in them, so its users may see both. The rest is for the space's admins, who start it.
fn shows(ctx: &RequestCtx, here: &Here, job: &Job) -> bool {
    match job.kind {
        JobKind::Pack | JobKind::Unpack => here.require(SpaceRole::User).is_ok(),
        JobKind::Create => here.require(SpaceRole::Admin).is_ok() && server_admin(ctx).is_ok(),
        JobKind::Import | JobKind::TakeOver | JobKind::Move => {
            here.require(SpaceRole::Admin).is_ok()
        }
    }
}

/// One of the space's jobs, if the caller may see it.
fn visible(s: &AppState, ctx: &RequestCtx, here: &Here, id: u64) -> Result<Job, Response> {
    here.require(SpaceRole::User)
        .map_err(IntoResponse::into_response)?;
    s.core
        .job(here.id(), id)
        .and_then(|job| {
            if shows(ctx, here, &job) {
                Ok(job)
            } else {
                Err(CoreError::NotFound)
            }
        })
        .map_err(|e| Failure::from(e).into_response())
}

/// The space's background jobs that you may see.
///
/// Running and recently finished ones.
#[utoipa::path(
    get,
    path = "/jobs",
    operation_id = "listJobs",
    tag = "Jobs",
    responses((status = 200, body = Vec<Job>))
)]
async fn jobs(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    let mut jobs = s.core.jobs(here.id());
    jobs.retain(|j| shows(&ctx, &here, j));
    Json(jobs).into_response()
}

/// One background job: its progress, then its outcome.
#[utoipa::path(
    get,
    path = "/jobs/{id}",
    operation_id = "getJob",
    tag = "Jobs",
    responses((status = 200, body = Job))
)]
async fn job(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
    Path(id): Path<u64>,
) -> Response {
    match visible(&s, &ctx, &here, id) {
        Ok(job) => Json(job).into_response(),
        Err(r) => r,
    }
}

/// Stop a running job.
#[utoipa::path(
    post,
    path = "/jobs/{id}/cancel",
    operation_id = "cancelJob",
    tag = "Jobs",
    responses((status = 204))
)]
async fn cancel(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
    Path(id): Path<u64>,
) -> Response {
    if let Err(r) = visible(&s, &ctx, &here, id) {
        return r;
    }
    match s.core.cancel_job(here.id(), id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Forget a finished job, and the `.torrent` it made.
///
/// A torrent that was added stays.
#[utoipa::path(
    delete,
    path = "/jobs/{id}",
    operation_id = "forgetJob",
    tag = "Jobs",
    responses((status = 204))
)]
async fn forget(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
    Path(id): Path<u64>,
) -> Response {
    if let Err(r) = visible(&s, &ctx, &here, id) {
        return r;
    }
    match s.core.forget_job(here.id(), id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Make a torrent from files on the server, in the background.
///
/// For server admins who are also admins of the space.
#[utoipa::path(
    post,
    path = "/torrents/create/jobs",
    operation_id = "createTorrent",
    tag = "Making torrents",
    responses((status = 202, body = Job))
)]
async fn start(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
    Json(req): Json<CreateTorrentRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    if let Err(e) = here.require(SpaceRole::Admin) {
        return e.into_response();
    }
    match s.core.start_create(here.id(), req).await {
        Ok(job) => (StatusCode::ACCEPTED, Json(job)).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// What a pack of these torrents would be.
///
/// One episode stands for its season.
#[utoipa::path(
    post,
    path = "/torrents/packs/preview",
    operation_id = "previewPack",
    tag = "Making torrents",
    responses((status = 200, body = apitorrent_types::pack::PackPreview))
)]
async fn preview_pack(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<PackPreviewRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.preview_pack(here.id(), &req.torrents).await {
        Ok(preview) => Json(preview).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Make one torrent out of several the space has, in the background.
///
/// Their files are linked into the pack. When they can't be, the answer is 409 `needs_copy`:
/// ask again with `copy` to copy them.
#[utoipa::path(
    post,
    path = "/torrents/packs/jobs",
    operation_id = "createPack",
    tag = "Making torrents",
    responses((status = 202, body = Job))
)]
async fn start_pack(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<CreatePackRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.start_pack(here.id(), req).await {
        Ok(job) => (StatusCode::ACCEPTED, Json(job)).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// The `.torrent` file a job made.
#[utoipa::path(
    get,
    path = "/jobs/{id}/torrent",
    operation_id = "downloadCreatedTorrent",
    tag = "Making torrents",
    responses((status = 200, body = Binary, content_type = "application/x-bittorrent"))
)]
async fn download(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
    Path(id): Path<u64>,
) -> Response {
    if let Err(r) = visible(&s, &ctx, &here, id) {
        return r;
    }
    match s.core.created_torrent(here.id(), id) {
        Ok((name, bytes)) => save_as(&format!("{name}.torrent"), TORRENT, bytes),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Seed the torrent a job made, from the files where they are.
#[utoipa::path(
    post,
    path = "/jobs/{id}/seed",
    operation_id = "seedCreatedTorrent",
    tag = "Making torrents",
    responses((status = 200, body = Job))
)]
async fn seed(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    here: Here,
    Path(id): Path<u64>,
) -> Response {
    if let Err(r) = visible(&s, &ctx, &here, id) {
        return r;
    }
    match s.core.seed_created(here.id(), id).await {
        Ok(job) => Json(job).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
