//! `/api/v1/cross-seed` and `/api/v1/torrents/{id}/cross-seed`: looking for a torrent on the
//! space's other indexers, and seeding what matches.
//!
//! For those who can add torrents to the space. Links to what was found stay on the server.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use apitorrent_types::cross_seed::{CrossSeedAdded, CrossSeedOverview, CrossSeedState};
use apitorrent_types::spaces::SpaceRole;

use crate::AppState;
use crate::routes::Failure;
use crate::space::Here;

/// How cross-seeding goes in the space.
///
/// Whether a search is under way, how many finished torrents are left to search for, and the
/// matches that weren't added.
#[utoipa::path(
    get,
    path = "/cross-seed",
    operation_id = "getCrossSeeding",
    tag = "Search",
    responses((status = 200, body = CrossSeedOverview))
)]
pub(crate) async fn overview(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.cross_seed_overview(here.id()).await {
        Ok(o) => Json(o).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// What cross-seeding a torrent has found.
#[utoipa::path(
    get,
    path = "/torrents/{id}/cross-seed",
    operation_id = "getCrossSeed",
    tag = "Search",
    responses((status = 200, body = CrossSeedState))
)]
pub(crate) async fn state(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.cross_seed_state(&here.key(id)).await {
        Ok(state) => Json(state).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Look for a finished torrent on the space's other indexers.
///
/// It waits its turn: there is a pause between searches. Within an hour of the last one, no new
/// search starts. A match whose files are all here is added, checked, and seeded from links to
/// them. Others are listed, or added too if `Settings.crossSeed` says so.
#[utoipa::path(
    post,
    path = "/torrents/{id}/cross-seed",
    operation_id = "startCrossSeed",
    tag = "Search",
    responses((status = 202, body = CrossSeedState))
)]
pub(crate) async fn start(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.cross_seed(&here.key(id)).await {
        Ok(state) => (StatusCode::ACCEPTED, Json(state)).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Add a match that wasn't added.
///
/// The files that are here are linked, and what is missing is downloaded.
#[utoipa::path(
    post,
    path = "/torrents/{id}/cross-seed/{match}",
    operation_id = "addCrossSeed",
    tag = "Search",
    responses((status = 201, body = CrossSeedAdded))
)]
pub(crate) async fn add(
    State(s): State<AppState>,
    here: Here,
    Path((id, found)): Path<(String, String)>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.add_cross_seed(&here.key(id), &found).await {
        Ok(id) => (StatusCode::CREATED, Json(CrossSeedAdded { id })).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Take a match off the list.
///
/// It isn't listed again for 90 days. A torrent that was added stays.
#[utoipa::path(
    delete,
    path = "/torrents/{id}/cross-seed/{match}",
    operation_id = "dismissCrossSeed",
    tag = "Search",
    responses((status = 204))
)]
pub(crate) async fn dismiss(
    State(s): State<AppState>,
    here: Here,
    Path((id, found)): Path<(String, String)>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.dismiss_cross_seed(&here.key(id), &found).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
