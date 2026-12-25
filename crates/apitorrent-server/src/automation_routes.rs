//! Automation endpoints: candidates, rules (with the dry run), channels and their signed
//! feeds, and subscriptions.
//!
//! Who may do what, on top of the general rules in `authn` (a credential for everything,
//! one that may write for anything but `GET`):
//!
//! - **Reading** rules, candidates and channels, and fetching a channel's feed, takes any
//!   credential, so a subscriber needs only a `read` token.
//! - **Rules and candidates** may be changed by anyone who may write: a rule only adds, changes
//!   or removes the space's torrents, which they can do anyway.
//! - **Channels and subscriptions are for the space's admins.** A channel publishes this instance's
//!   torrents to other machines; a subscription stores another server's token and makes
//!   this daemon connect out to an address the caller chooses.

use apitorrent_text::text;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use apitorrent_types::automation::{
    ChannelInfo, ChannelSpec, CreateChannelRequest, DryRun, DryRunRequest, RuleInfo, RuleSpec,
    SignedChannel, StoredCandidate, SubscriptionInfo, SubscriptionSpec,
};
use apitorrent_types::spaces::SpaceRole;

use crate::AppState;
use crate::routes::{Failure, error};
use crate::space::Here;

pub(crate) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::default()
        .routes(routes!(candidates, forget_candidates))
        .routes(routes!(rules, create_rule))
        .routes(routes!(dry_run))
        .routes(routes!(run_rules))
        .routes(routes!(rule, update_rule, delete_rule))
        .routes(routes!(channels, create_channel))
        .routes(routes!(channel, update_channel, delete_channel))
        .routes(routes!(feed))
        .routes(routes!(subscriptions, create_subscription))
        .routes(routes!(
            subscription,
            update_subscription,
            delete_subscription
        ))
        .routes(routes!(refresh_subscription))
}

/// A refusal or a failure, boxed: a `Response` is large, and these travel in `Result`s.
struct Refusal(Box<Response>);

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        *self.0
    }
}

impl<T: IntoResponse> From<(StatusCode, T)> for Refusal {
    fn from(r: (StatusCode, T)) -> Self {
        Self(Box::new(r.into_response()))
    }
}

type Result<T> = std::result::Result<T, Refusal>;

fn fail(e: apitorrent_core::CoreError) -> Refusal {
    Refusal(Box::new(Failure::from(e).into_response()))
}

/// Channels and subscriptions are for the space's admins.
fn admin(here: &Here) -> Result<()> {
    here.require(SpaceRole::Admin).map_err(Refusal::from)
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
struct SourceQuery {
    /// Only the releases that this source found.
    source: Option<String>,
}

/// The releases that rules choose from.
#[utoipa::path(
    get,
    path = "/candidates",
    operation_id = "listCandidates",
    tag = "Automation",
    params(SourceQuery),
    responses((status = 200, body = Vec<StoredCandidate>))
)]
async fn candidates(
    State(s): State<AppState>,
    here: Here,
    Query(q): Query<SourceQuery>,
) -> Result<Json<Vec<StoredCandidate>>> {
    s.core
        .candidates(here.id(), q.source)
        .await
        .map(Json)
        .map_err(fail)
}

/// Forget the releases from one source.
#[utoipa::path(
    delete,
    path = "/candidates",
    operation_id = "forgetCandidates",
    tag = "Automation",
    params(SourceQuery),
    responses((status = 204))
)]
async fn forget_candidates(
    State(s): State<AppState>,
    here: Here,
    Query(q): Query<SourceQuery>,
) -> Result<StatusCode> {
    let source = q.source.ok_or_else(|| -> Refusal {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            text!("name the source: ?source=plugin:rss"),
        )
        .into()
    })?;
    s.core
        .forget_candidates(here.id(), source)
        .await
        .map_err(fail)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The space's rules.
#[utoipa::path(
    get,
    path = "/rules",
    operation_id = "listRules",
    tag = "Automation",
    responses((status = 200, body = Vec<RuleInfo>))
)]
async fn rules(State(s): State<AppState>, here: Here) -> Result<Json<Vec<RuleInfo>>> {
    s.core.rules(here.id()).await.map(Json).map_err(fail)
}

/// One rule.
#[utoipa::path(
    get,
    path = "/rules/{id}",
    operation_id = "getRule",
    tag = "Automation",
    responses((status = 200, body = RuleInfo))
)]
async fn rule(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<Json<RuleInfo>> {
    s.core.rule(here.id(), &id).await.map(Json).map_err(fail)
}

/// Create a rule.
#[utoipa::path(
    post,
    path = "/rules",
    operation_id = "createRule",
    tag = "Automation",
    responses((status = 201, body = RuleInfo))
)]
async fn create_rule(
    State(s): State<AppState>,
    here: Here,
    Json(spec): Json<RuleSpec>,
) -> Result<(StatusCode, Json<RuleInfo>)> {
    let info = s.core.create_rule(here.id(), spec).await.map_err(fail)?;
    Ok((StatusCode::CREATED, Json(info)))
}

/// Change a rule.
#[utoipa::path(
    put,
    path = "/rules/{id}",
    operation_id = "updateRule",
    tag = "Automation",
    responses((status = 200, body = RuleInfo))
)]
async fn update_rule(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(spec): Json<RuleSpec>,
) -> Result<Json<RuleInfo>> {
    s.core
        .update_rule(here.id(), &id, spec)
        .await
        .map(Json)
        .map_err(fail)
}

/// Delete a rule.
#[utoipa::path(
    delete,
    path = "/rules/{id}",
    operation_id = "deleteRule",
    tag = "Automation",
    responses((status = 204))
)]
async fn delete_rule(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    s.core.delete_rule(here.id(), &id).await.map_err(fail)?;
    Ok(StatusCode::NO_CONTENT)
}

/// See what a rule would do, without doing it.
#[utoipa::path(
    post,
    path = "/rules/dry-run",
    operation_id = "dryRunRule",
    tag = "Automation",
    responses((status = 200, body = DryRun))
)]
async fn dry_run(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<DryRunRequest>,
) -> Result<Json<DryRun>> {
    s.core.dry_run(here.id(), req).await.map(Json).map_err(fail)
}

/// Run the rules now.
#[utoipa::path(
    post,
    path = "/rules/run",
    operation_id = "runRules",
    tag = "Automation",
    responses((status = 200, body = Vec<RuleInfo>))
)]
async fn run_rules(State(s): State<AppState>, here: Here) -> Result<Json<Vec<RuleInfo>>> {
    s.core.run_rules().await;
    s.core.rules(here.id()).await.map(Json).map_err(fail)
}

/// The channels that share the space's torrents with other servers.
#[utoipa::path(
    get,
    path = "/channels",
    operation_id = "listChannels",
    tag = "Automation",
    responses((status = 200, body = Vec<ChannelInfo>))
)]
async fn channels(State(s): State<AppState>, here: Here) -> Result<Json<Vec<ChannelInfo>>> {
    s.core.channels(here.id()).await.map(Json).map_err(fail)
}

/// One channel.
#[utoipa::path(
    get,
    path = "/channels/{id}",
    operation_id = "getChannel",
    tag = "Automation",
    responses((status = 200, body = ChannelInfo))
)]
async fn channel(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<Json<ChannelInfo>> {
    s.core.channel(here.id(), &id).await.map(Json).map_err(fail)
}

/// Create a channel.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/channels",
    operation_id = "createChannel",
    tag = "Automation",
    responses((status = 201, body = ChannelInfo))
)]
async fn create_channel(
    State(s): State<AppState>,
    here: Here,
    Json(req): Json<CreateChannelRequest>,
) -> Result<(StatusCode, Json<ChannelInfo>)> {
    admin(&here)?;
    let info = s.core.create_channel(here.id(), req).await.map_err(fail)?;
    Ok((StatusCode::CREATED, Json(info)))
}

/// Change a channel.
///
/// Admins of the space only.
#[utoipa::path(
    put,
    path = "/channels/{id}",
    operation_id = "updateChannel",
    tag = "Automation",
    responses((status = 200, body = ChannelInfo))
)]
async fn update_channel(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(spec): Json<ChannelSpec>,
) -> Result<Json<ChannelInfo>> {
    admin(&here)?;
    s.core
        .update_channel(here.id(), &id, spec)
        .await
        .map(Json)
        .map_err(fail)
}

/// Delete a channel.
///
/// Admins of the space only.
#[utoipa::path(
    delete,
    path = "/channels/{id}",
    operation_id = "deleteChannel",
    tag = "Automation",
    responses((status = 204))
)]
async fn delete_channel(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    admin(&here)?;
    s.core.delete_channel(here.id(), &id).await.map_err(fail)?;
    Ok(StatusCode::NO_CONTENT)
}

/// A channel's signed feed, for the servers that subscribe to it.
#[utoipa::path(
    get,
    path = "/channels/{id}/feed",
    operation_id = "getChannelFeed",
    tag = "Automation",
    responses((status = 200, body = SignedChannel))
)]
async fn feed(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<Json<SignedChannel>> {
    s.core
        .channel_feed(here.id(), &id)
        .await
        .map(Json)
        .map_err(fail)
}

/// The channels of other servers that the space follows.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/subscriptions",
    operation_id = "listSubscriptions",
    tag = "Automation",
    responses((status = 200, body = Vec<SubscriptionInfo>))
)]
async fn subscriptions(
    State(s): State<AppState>,
    here: Here,
) -> Result<Json<Vec<SubscriptionInfo>>> {
    admin(&here)?;
    s.core
        .subscriptions(here.id())
        .await
        .map(Json)
        .map_err(fail)
}

/// One subscription.
///
/// Admins of the space only.
#[utoipa::path(
    get,
    path = "/subscriptions/{id}",
    operation_id = "getSubscription",
    tag = "Automation",
    responses((status = 200, body = SubscriptionInfo))
)]
async fn subscription(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<Json<SubscriptionInfo>> {
    admin(&here)?;
    s.core
        .subscription(here.id(), &id)
        .await
        .map(Json)
        .map_err(fail)
}

/// Follow another server's channel.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/subscriptions",
    operation_id = "createSubscription",
    tag = "Automation",
    responses((status = 201, body = SubscriptionInfo))
)]
async fn create_subscription(
    State(s): State<AppState>,
    here: Here,
    Json(spec): Json<SubscriptionSpec>,
) -> Result<(StatusCode, Json<SubscriptionInfo>)> {
    admin(&here)?;
    let info = s
        .core
        .create_subscription(here.id(), spec)
        .await
        .map_err(fail)?;
    Ok((StatusCode::CREATED, Json(info)))
}

/// Change a subscription.
///
/// Admins of the space only.
#[utoipa::path(
    put,
    path = "/subscriptions/{id}",
    operation_id = "updateSubscription",
    tag = "Automation",
    responses((status = 200, body = SubscriptionInfo))
)]
async fn update_subscription(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
    Json(spec): Json<SubscriptionSpec>,
) -> Result<Json<SubscriptionInfo>> {
    admin(&here)?;
    s.core
        .update_subscription(here.id(), &id, spec)
        .await
        .map(Json)
        .map_err(fail)
}

/// Stop following a channel.
///
/// Admins of the space only.
#[utoipa::path(
    delete,
    path = "/subscriptions/{id}",
    operation_id = "deleteSubscription",
    tag = "Automation",
    responses((status = 204))
)]
async fn delete_subscription(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    admin(&here)?;
    s.core
        .delete_subscription(here.id(), &id)
        .await
        .map_err(fail)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Fetch a channel now.
///
/// Admins of the space only.
#[utoipa::path(
    post,
    path = "/subscriptions/{id}/refresh",
    operation_id = "refreshSubscription",
    tag = "Automation",
    responses((status = 200, body = SubscriptionInfo))
)]
async fn refresh_subscription(
    State(s): State<AppState>,
    here: Here,
    Path(id): Path<String>,
) -> Result<Json<SubscriptionInfo>> {
    admin(&here)?;
    s.core
        .refresh_subscription(here.id(), &id)
        .await
        .map(Json)
        .map_err(fail)
}
