//! Spaces endpoints.
//!
//! - `GET /space`: the request's space, the caller's role there, and every space the caller
//!   may switch to. Signed-in browser sessions also remember it as their last space.
//! - `GET /spaces`: the spaces the caller may use (all of them for a server admin).
//! - `GET /memory`: the process's memory, and what each of those spaces holds of it.
//! - Server admins only: `POST /spaces` and `GET/PUT/DELETE /spaces/{slug}`.
//! - Server admins and the space's admins: `PATCH /spaces/{slug}` (display name,
//!   description, badge icon and color), `PUT /spaces/{slug}/match-rules`, and its members
//!   under `/spaces/{slug}/members` (a space's admins change and remove existing members;
//!   only server admins add users, whom they pick from `GET /users`). Invitations are in
//!   `user_routes`.
//!
//! A space the caller can't use is a 404, as for one that doesn't exist.

// Refusals are whole responses, built once per refused request; boxing them buys nothing.
#![allow(clippy::result_large_err)]

use apitorrent_text::text;
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_auth::Principal;
use apitorrent_types::spaces::{
    CreateSpaceRequest, PatchSpaceRequest, SetMemberRequest, Space, SpaceContext, SpaceMember,
    SpaceRole, SpaceStats, SpaceView, UpdateSpaceMatchRulesRequest, UpdateSpaceRequest,
};

use crate::authn::RequestCtx;
use crate::routes::{Failure, error};
use crate::space::{Here, server_admin};
use crate::{AppState, AuthMode};

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(current))
        .routes(routes!(memory))
        .routes(routes!(list, create))
        .routes(routes!(one, update, patch_space, delete_space))
        .routes(routes!(set_match_rules))
        .routes(routes!(members))
        .routes(routes!(set_member, remove_member))
}

fn not_found() -> Response {
    error(
        StatusCode::NOT_FOUND,
        "no_such_space",
        text!("no such space"),
    )
    .into_response()
}

fn auth_failure(e: apitorrent_auth::AuthError) -> Response {
    crate::auth_routes::Failure(e).into_response()
}

/// The spaces a caller may use, with their role and live stats in each.
pub(crate) fn visible(
    s: &AppState,
    p: &Principal,
    stats: &std::collections::HashMap<apitorrent_types::spaces::SpaceId, SpaceStats>,
) -> Result<Vec<SpaceView>, Response> {
    let mut out = Vec::new();
    for space in s.core.spaces() {
        // A token sees only its own space.
        if p.token_space().is_some_and(|t| t != space.id) {
            continue;
        }
        let role = match &s.auth {
            AuthMode::Enabled(auth) => auth.space_role(p, space.id).map_err(auth_failure)?,
            AuthMode::DisabledOnLoopback => Some(SpaceRole::Admin),
        };
        let role = if p.server_admin() {
            Some(role.unwrap_or(SpaceRole::Admin))
        } else {
            role
        };
        if let Some(role) = role {
            let st = stats.get(&space.id).copied().unwrap_or_default();
            out.push(view(&s.core, &space, role, st));
        }
    }
    Ok(out)
}

fn view(
    core: &apitorrent_core::Core,
    space: &Space,
    role: SpaceRole,
    stats: SpaceStats,
) -> SpaceView {
    SpaceView {
        id: space.id,
        slug: space.slug.clone(),
        name: space.name.clone(),
        description: space.description.clone(),
        role,
        stats,
        download_dir: core.download_dir(space.id).to_string_lossy().into_owned(),
        storage_roots: space.settings.storage_roots.clone(),
        folder_rules: space.settings.folder_rules.clone(),
        match_rules: space.settings.match_rules.clone(),
        icon: space.settings.icon.clone(),
        color: space.settings.color.clone(),
    }
}

pub(crate) fn principal(ctx: &RequestCtx) -> Result<&Principal, Response> {
    ctx.principal.as_ref().ok_or_else(|| {
        error(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            text!("sign in first"),
        )
        .into_response()
    })
}

/// The space this request is in, your role there, and the spaces you can use.
#[utoipa::path(
    get,
    path = "/space",
    operation_id = "getCurrentSpace",
    tag = "Spaces",
    responses((status = 200, body = SpaceContext))
)]
async fn current(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    let p = match principal(&ctx) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let stats = s.core.space_stats();
    let spaces = match visible(&s, p, &stats) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let (AuthMode::Enabled(auth), Some(_)) = (&s.auth, p.session())
        && let Err(e) = auth.set_last_space(&p.user.id, here.id())
    {
        tracing::warn!(error = %e, "could not remember the last space");
    }
    let Ok(space) = s.core.space(here.id()) else {
        return not_found();
    };
    let current_stats = stats.get(&space.id).copied().unwrap_or_default();
    Json(SpaceContext {
        current: view(&s.core, &space, here.0.role, current_stats),
        spaces,
        server_admin: p.server_admin(),
    })
    .into_response()
}

/// The spaces you can use.
#[utoipa::path(
    get,
    path = "/spaces",
    operation_id = "listSpaces",
    tag = "Spaces",
    responses((status = 200, body = Vec<SpaceView>))
)]
async fn list(State(s): State<AppState>, Extension(ctx): Extension<RequestCtx>) -> Response {
    let stats = s.core.space_stats();
    match principal(&ctx).and_then(|p| visible(&s, p, &stats)) {
        Ok(v) => Json(v).into_response(),
        Err(r) => r,
    }
}

/// The memory the server uses, and what for.
///
/// Spaces you can't use are counted together, without their names.
#[utoipa::path(
    get,
    path = "/memory",
    operation_id = "getMemory",
    tag = "Server",
    responses((status = 200, body = apitorrent_types::memory::MemoryUsage))
)]
async fn memory(
    State(s): State<AppState>,
    here: Here,
    Extension(ctx): Extension<RequestCtx>,
) -> Response {
    let no_stats = std::collections::HashMap::new();
    match principal(&ctx).and_then(|p| visible(&s, p, &no_stats)) {
        Ok(v) => {
            let ids: Vec<_> = v.iter().map(|v| v.id).collect();
            let plugins = s.plugins.as_ref().map(|p| p.memory()).unwrap_or_default();
            Json(s.core.memory_usage(here.id(), &ids, &plugins).await).into_response()
        }
        Err(r) => r,
    }
}

/// A space by slug, for a server admin.
fn admin_space(s: &AppState, ctx: &RequestCtx, slug: &str) -> Result<Space, Response> {
    server_admin(ctx).map_err(IntoResponse::into_response)?;
    s.core.space_by_slug(slug).ok_or_else(not_found)
}

/// A space by slug, for someone who manages its members: a server admin or one of its
/// admins. A space the caller can't use at all is a 404; one they use but don't
/// administer, a 403.
fn member_space(s: &AppState, ctx: &RequestCtx, slug: &str) -> Result<Space, Response> {
    let p = principal(ctx)?;
    let space = s.core.space_by_slug(slug).ok_or_else(not_found)?;
    if p.server_admin() {
        return Ok(space);
    }
    let auth = enabled(s)?;
    match auth.space_role(p, space.id).map_err(auth_failure)? {
        Some(SpaceRole::Admin) => Ok(space),
        Some(_) => Err(error(
            StatusCode::FORBIDDEN,
            "space_role",
            text!("only an admin of this space can do that"),
        )
        .into_response()),
        None => Err(not_found()),
    }
}

/// Create a space.
///
/// Server admins only.
#[utoipa::path(
    post,
    path = "/spaces",
    operation_id = "createSpace",
    tag = "Spaces",
    responses((status = 201, body = Space))
)]
async fn create(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<CreateSpaceRequest>,
) -> Response {
    if let Err(e) = server_admin(&ctx) {
        return e.into_response();
    }
    match s.core.create_space(req).await {
        Ok(space) => {
            // Space-aware plugins get an instance in it.
            if let Some(p) = &s.plugins {
                p.spaces_changed().await;
            }
            (StatusCode::CREATED, Json(space)).into_response()
        }
        Err(e) => Failure::from(e).into_response(),
    }
}

/// A space's settings.
///
/// Server admins only.
#[utoipa::path(
    get,
    path = "/spaces/{slug}",
    operation_id = "getSpace",
    tag = "Spaces",
    responses((status = 200, body = Space))
)]
async fn one(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(slug): Path<String>,
) -> Response {
    match admin_space(&s, &ctx, &slug) {
        Ok(space) => Json(space).into_response(),
        Err(r) => r,
    }
}

/// Change a space's settings.
///
/// Server admins only.
#[utoipa::path(
    put,
    path = "/spaces/{slug}",
    operation_id = "updateSpace",
    tag = "Spaces",
    responses((status = 200, body = Space))
)]
async fn update(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(slug): Path<String>,
    Json(req): Json<UpdateSpaceRequest>,
) -> Response {
    let space = match admin_space(&s, &ctx, &slug) {
        Ok(space) => space,
        Err(r) => return r,
    };
    match s.core.update_space(space.id, req).await {
        Ok(space) => Json(space).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Change a space's name, description, and badge.
///
/// Admins of the space only. What the request leaves out stays as it is.
#[utoipa::path(
    patch,
    path = "/spaces/{slug}",
    operation_id = "patchSpace",
    tag = "Spaces",
    responses((status = 200, body = SpaceView))
)]
async fn patch_space(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(slug): Path<String>,
    Json(req): Json<PatchSpaceRequest>,
) -> Response {
    let space = match member_space(&s, &ctx, &slug) {
        Ok(space) => space,
        Err(r) => return r,
    };
    match s.core.patch_space(space.id, req).await {
        Ok(space) => {
            let st = s
                .core
                .space_stats()
                .get(&space.id)
                .copied()
                .unwrap_or_default();
            Json(view(&s.core, &space, SpaceRole::Admin, st)).into_response()
        }
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Set which new torrents belong in a space.
///
/// Admins of the space only.
#[utoipa::path(
    put,
    path = "/spaces/{slug}/match-rules",
    operation_id = "setMatchRules",
    tag = "Spaces",
    responses((status = 200, body = apitorrent_types::spaces::SpaceMatchRules))
)]
async fn set_match_rules(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(slug): Path<String>,
    Json(req): Json<UpdateSpaceMatchRulesRequest>,
) -> Response {
    let space = match member_space(&s, &ctx, &slug) {
        Ok(space) => space,
        Err(r) => return r,
    };
    match s
        .core
        .update_space_match_rules(space.id, req.match_rules)
        .await
    {
        Ok(space) => Json(space.settings.match_rules).into_response(),
        Err(e) => Failure::from(e).into_response(),
    }
}

/// Delete a space.
///
/// Server admins only.
#[utoipa::path(
    delete,
    path = "/spaces/{slug}",
    operation_id = "deleteSpace",
    tag = "Spaces",
    responses((status = 204))
)]
async fn delete_space(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(slug): Path<String>,
) -> Response {
    let space = match admin_space(&s, &ctx, &slug) {
        Ok(space) => space,
        Err(r) => return r,
    };
    if let Err(e) = s.core.delete_space(space.id).await {
        return Failure::from(e).into_response();
    }
    if let AuthMode::Enabled(auth) = &s.auth
        && let Err(e) = auth.forget_space(space.id)
    {
        return auth_failure(e);
    }
    if let Some(p) = &s.plugins {
        p.spaces_changed().await;
    }
    StatusCode::NO_CONTENT.into_response()
}

fn enabled(s: &AppState) -> Result<&apitorrent_auth::Auth, Response> {
    match &s.auth {
        AuthMode::Enabled(auth) => Ok(auth),
        AuthMode::DisabledOnLoopback => Err(error(
            StatusCode::CONFLICT,
            "auth_disabled",
            text!("authentication is disabled, so there are no members"),
        )
        .into_response()),
    }
}

/// A space's members.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/spaces/{slug}/members",
    operation_id = "listMembers",
    tag = "Spaces",
    responses((status = 200, body = Vec<SpaceMember>))
)]
async fn members(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(slug): Path<String>,
) -> Response {
    let space = match member_space(&s, &ctx, &slug) {
        Ok(space) => space,
        Err(r) => return r,
    };
    match enabled(&s).and_then(|a| a.members(space.id).map_err(auth_failure)) {
        Ok(m) => Json::<Vec<SpaceMember>>(m).into_response(),
        Err(r) => r,
    }
}

/// Change a member's role, or add a user.
///
/// Admins of the space only. Only server admins add users.
#[utoipa::path(
    put,
    path = "/spaces/{slug}/members/{user}",
    operation_id = "setMember",
    tag = "Spaces",
    responses((status = 204))
)]
async fn set_member(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path((slug, user)): Path<(String, String)>,
    Json(req): Json<SetMemberRequest>,
) -> Response {
    let space = match member_space(&s, &ctx, &slug) {
        Ok(space) => space,
        Err(r) => return r,
    };
    let result = enabled(&s).and_then(|a| {
        let p = principal(&ctx)?;
        a.set_member(p, space.id, &user, req.role, &ctx.meta)
            .map_err(auth_failure)
    });
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => r,
    }
}

/// Take a member out of a space.
///
/// Admins of the space only.
#[utoipa::path(
    delete,
    path = "/spaces/{slug}/members/{user}",
    operation_id = "removeMember",
    tag = "Spaces",
    responses((status = 204))
)]
async fn remove_member(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path((slug, user)): Path<(String, String)>,
) -> Response {
    let space = match member_space(&s, &ctx, &slug) {
        Ok(space) => space,
        Err(r) => return r,
    };
    let result = enabled(&s).and_then(|a| {
        let p = principal(&ctx)?;
        a.remove_member(p, space.id, &user, &ctx.meta)
            .map_err(auth_failure)
    });
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(r) => r,
    }
}
