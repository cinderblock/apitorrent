//! Making a torrent from files on the daemon's machine, or a pack of torrents the space has:
//! starting the job, and what can be done with the torrent it made. The hashing itself is a
//! background job (`GET /jobs`).
//!
//! The first reads any file the server may read, so it takes what browsing the server's
//! folders takes: a server admin, who must also be an admin of the space the job runs in. A
//! pack reads and writes only what the space's users can: it takes what adding a torrent does.

// Refusals are whole responses, built once per refused request; boxing them buys nothing.
#![allow(clippy::result_large_err)]

use axum::extract::{Extension, Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

use apitorrent_core::CoreError;
use apitorrent_types::create::CreateTorrentRequest;
use apitorrent_types::pack::{CreatePackRequest, PackPreviewRequest};
use apitorrent_types::spaces::SpaceRole;
use apitorrent_types::{Job, JobKind};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::routes::Failure;
use crate::space::{Here, server_admin};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/torrents/create/jobs", post(start))
        .route("/torrents/packs/preview", post(preview_pack))
        .route("/torrents/packs/jobs", post(start_pack))
        .route("/jobs", get(jobs))
        .route("/jobs/{id}", get(job).delete(forget))
        .route("/jobs/{id}/cancel", post(cancel))
        .route("/jobs/{id}/torrent", get(download))
        .route("/jobs/{id}/seed", post(seed))
}

/// May the caller see this job? What is being made into a torrent names files on the
/// server, which only its admins may browse. A pack is of the space's own torrents, so its
/// users may see it. The rest is for the space's admins, who start it.
fn shows(ctx: &RequestCtx, here: &Here, job: &Job) -> bool {
    match job.kind {
        JobKind::Pack => here.require(SpaceRole::User).is_ok(),
        JobKind::Create => here.require(SpaceRole::Admin).is_ok() && server_admin(ctx).is_ok(),
        JobKind::Import | JobKind::TakeOver => here.require(SpaceRole::Admin).is_ok(),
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

/// The space's background jobs, running and recently finished: those the caller may see.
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

/// One of the space's background jobs: its progress, then its outcome.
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

/// Stop a running job. It ends as cancelled soon after.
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

/// Forget a finished job, and the `.torrent` it made. A torrent that was added stays.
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

/// Start making a torrent in the background. Answers at once with the job.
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

/// What a pack of these torrents would be. One episode stands for its season.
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

/// Link the torrents' files into a pack, and start making its torrent in the background.
/// Answers with the job. 409 `needs_copy`: they can't be linked there, only copied.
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
        Ok((name, bytes)) => (
            [
                (header::CONTENT_TYPE, "application/x-bittorrent".to_owned()),
                (
                    header::CONTENT_DISPOSITION,
                    attachment(&format!("{name}.torrent")),
                ),
                (header::CACHE_CONTROL, "no-store".to_owned()),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Seed the torrent a job made, from the files where they are. Answers with the job.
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

/// A `Content-Disposition` that saves as `name`: its exact spelling for browsers that know
/// RFC 5987 (all current ones), and an ASCII stand-in.
fn attachment(name: &str) -> String {
    use std::fmt::Write as _;
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let ascii: String = name
        .chars()
        .map(|c| if plain(c) || c == ' ' { c } else { '_' })
        .collect();
    let mut exact = String::new();
    for b in name.bytes() {
        if plain(char::from(b)) {
            exact.push(char::from(b));
        } else {
            let _ = write!(exact, "%{b:02X}");
        }
    }
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{exact}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_in_headers() {
        assert_eq!(
            attachment("Ubuntu 26.04.torrent"),
            "attachment; filename=\"Ubuntu 26.04.torrent\"; \
             filename*=UTF-8''Ubuntu%2026.04.torrent"
        );
        assert_eq!(
            attachment("é\"\r\n"),
            "attachment; filename=\"____\"; filename*=UTF-8''%C3%A9%22%0D%0A"
        );
    }
}
