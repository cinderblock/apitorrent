//! Saved filters: the caller's own, in the request's space.
//!
//! They change nothing but what this person sees, so (see `authn`) someone who may only read
//! the space may still keep their own. A `read` token may not.

// Refusals are whole responses, built once per refused request; boxing them buys nothing.
#![allow(clippy::result_large_err)]

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Extension, Json, Router};

use apitorrent_types::filters::{SaveFilterRequest, SavedFilter};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::routes::{Failure, error};
use crate::space::Here;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/filters", get(list).post(create))
        .route("/filters/{id}", put(change).delete(remove))
}

/// Whose they are.
fn user(ctx: &RequestCtx) -> Result<&str, Response> {
    ctx.principal
        .as_ref()
        .map(|p| p.user.id.as_str())
        .ok_or_else(|| {
            error(StatusCode::UNAUTHORIZED, "unauthenticated", "sign in first").into_response()
        })
}

fn fail(e: apitorrent_core::CoreError) -> Response {
    Failure::from(e).into_response()
}

async fn list(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
) -> Result<Json<Vec<SavedFilter>>, Response> {
    let found = s.core.saved_filters(here.id(), user(&ctx)?).await;
    found.map(Json).map_err(fail)
}

async fn create(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<SaveFilterRequest>,
) -> Result<(StatusCode, Json<SavedFilter>), Response> {
    let saved = s.core.save_filter(here.id(), user(&ctx)?, req).await;
    saved.map(|f| (StatusCode::CREATED, Json(f))).map_err(fail)
}

async fn change(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<i64>,
    Json(req): Json<SaveFilterRequest>,
) -> Result<Json<SavedFilter>, Response> {
    let saved = s
        .core
        .change_saved_filter(here.id(), user(&ctx)?, id, req)
        .await;
    saved.map(Json).map_err(fail)
}

async fn remove(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<i64>,
) -> Result<StatusCode, Response> {
    let done = s.core.delete_saved_filter(here.id(), user(&ctx)?, id).await;
    done.map(|()| StatusCode::NO_CONTENT).map_err(fail)
}
