//! `/api/v1/search`: searching for torrents through the space's search plugins.
//!
//! For those who can add torrents to the space. Links to what was found stay on the server: a
//! result is inspected and added by its id (an `AddSource` of kind `search`).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use apitorrent_types::search::{SearchSources, SearchState, StartSearchRequest};
use apitorrent_types::spaces::SpaceRole;

use crate::AppState;
use crate::routes::Failure;
use crate::space::Here;

/// What a search asks.
///
/// The endpoints set up in the space's search plugins.
#[utoipa::path(
    get,
    path = "/search/sources",
    operation_id = "listSearchSources",
    tag = "Search",
    responses((status = 200, body = SearchSources))
)]
pub(crate) async fn sources(State(s): State<AppState>, here: Here) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    Json(s.core.search_sources(here.id()).await).into_response()
}

/// Search for torrents.
///
/// Asks every source at once, and answers right away. Get the results with
/// `GET /search/{id}`. A search is kept for an hour after its last use.
#[utoipa::path(
    post,
    path = "/search",
    operation_id = "startSearch",
    tag = "Search",
    responses((status = 201, body = SearchState))
)]
pub(crate) async fn start(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<StartSearchRequest>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.start_search(here.id(), &req.query).await {
        Ok(state) => (StatusCode::CREATED, Json(state)).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct StateQuery {
    /// The `version` you have: the answer comes once there is a newer one, or after 20 seconds.
    since: Option<u32>,
}

/// What a search has found so far.
///
/// Results come source by source. The same torrent from several is one result.
#[utoipa::path(
    get,
    path = "/search/{id}",
    operation_id = "getSearch",
    tag = "Search",
    params(StateQuery),
    responses((status = 200, body = SearchState))
)]
pub(crate) async fn state(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Query(q): Query<StateQuery>,
) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.search_state(here.id(), &id, q.since).await {
        Ok(state) => Json(state).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// End a search.
///
/// Stops asking, and forgets what it found.
#[utoipa::path(
    delete,
    path = "/search/{id}",
    operation_id = "endSearch",
    tag = "Search",
    responses((status = 204))
)]
pub(crate) async fn end(State(s): State<AppState>, here: Here, Path(id): Path<String>) -> Response {
    if let Err(e) = here.require(SpaceRole::User) {
        return e.into_response();
    }
    match s.core.end_search(here.id(), &id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
