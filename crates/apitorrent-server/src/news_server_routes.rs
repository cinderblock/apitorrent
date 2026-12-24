//! The news servers that Usenet posts are downloaded from. Server admins only: every space
//! uses them, and an account's connections are few. Passwords are never given back.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_types::usenet::{NewsServer, NewsServerTest, SaveNewsServer, TestNewsServer};

use crate::AppState;
use crate::authn::RequestCtx;
use crate::routes::Failure;
use crate::space::server_admin;

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(list, add))
        .routes(routes!(test))
        .routes(routes!(change, remove))
}

#[derive(Debug, Serialize, ToSchema)]
struct Added {
    id: String,
}

/// The news servers, those asked first at the top.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/news-servers",
    operation_id = "listNewsServers",
    tag = "Downloads",
    responses((status = 200, body = Vec<NewsServer>))
)]
async fn list(State(s): State<AppState>, Extension(ctx): Extension<RequestCtx>) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.news_servers().await {
        Ok(servers) => Json(servers).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Add a news server.
///
/// Server admins only. Downloads that stopped because no server worked go on.
#[utoipa::path(
    post,
    path = "/news-servers",
    operation_id = "addNewsServer",
    tag = "Downloads",
    responses((status = 201, body = Added))
)]
async fn add(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<SaveNewsServer>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.add_news_server(req).await {
        Ok(id) => (StatusCode::CREATED, Json(Added { id })).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Connect to a news server and sign in, to see whether it works.
///
/// Server admins only. Nothing is saved.
#[utoipa::path(
    post,
    path = "/news-servers/test",
    operation_id = "testNewsServer",
    tag = "Downloads",
    responses((status = 200, body = NewsServerTest))
)]
async fn test(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<TestNewsServer>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.test_news_server(req).await {
        Ok(result) => Json(result).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Change a news server.
///
/// Server admins only. Without `password` it keeps the one it has.
#[utoipa::path(
    put,
    path = "/news-servers/{id}",
    operation_id = "changeNewsServer",
    tag = "Downloads",
    responses((status = 204))
)]
async fn change(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Json(req): Json<SaveNewsServer>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.change_news_server(&id, req).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Remove a news server, and its password.
///
/// Server admins only.
#[utoipa::path(
    delete,
    path = "/news-servers/{id}",
    operation_id = "removeNewsServer",
    tag = "Downloads",
    responses((status = 204))
)]
async fn remove(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.remove_news_server(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}
