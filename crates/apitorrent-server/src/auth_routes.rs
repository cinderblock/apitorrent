//! `/api/v1/auth/*`: setup, sign-in, re-authentication and account management.

use apitorrent_text::text;
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use apitorrent_auth::{Auth, AuthError, NewSession, PasswordMode, Principal};
use apitorrent_types::auth::{
    AddPasskeyFinishRequest, ApiTokenInfo, AuthStatus, CeremonyStart, CreateTokenRequest,
    CreatedToken, PasskeyFinishRequest, PasskeyInfo, PasswordLoginRequest, PasswordRequest,
    RenameRequest, SessionInfo, SetupFinishRequest, SetupPasswordRequest, SetupStartRequest,
};
use apitorrent_types::auth::{
    ApproveDeviceRequest, BrowserLink, DeviceCodeRequest, DeviceInfo, DevicePollRequest,
    DevicePollResponse, DeviceRequestInfo, DeviceRequestStart, DeviceRequestStarted,
};

use crate::authn::{RequestCtx, is_loopback_host};
use crate::routes::error;
use crate::{AppState, AuthMode};

/// An auth error as an HTTP response.
pub(crate) struct Failure(pub(crate) AuthError);

impl From<AuthError> for Failure {
    fn from(e: AuthError) -> Self {
        Self(e)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            AuthError::InvalidRequest(_) | AuthError::Unavailable(_) => StatusCode::BAD_REQUEST,
            AuthError::Unauthorized
            | AuthError::InvalidSetupToken
            | AuthError::InvalidRegistrationToken
            | AuthError::InvalidLink => StatusCode::UNAUTHORIZED,
            AuthError::AlreadySetUp | AuthError::Conflict(_) => StatusCode::CONFLICT,
            AuthError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
            AuthError::ReauthRequired | AuthError::Forbidden(_) => StatusCode::FORBIDDEN,
            AuthError::NotFound => StatusCode::NOT_FOUND,
            AuthError::Database(_) | AuthError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = if status == StatusCode::INTERNAL_SERVER_ERROR {
            tracing::error!(error = %self.0, "auth request failed");
            text!("internal error")
        } else {
            self.0.text()
        };
        let mut resp = error(status, self.0.code(), message).into_response();
        if let AuthError::RateLimited(after) = &self.0 {
            let secs = after.as_secs().max(1).to_string();
            if let Ok(v) = HeaderValue::from_str(&secs) {
                resp.headers_mut().insert(header::RETRY_AFTER, v);
            }
        }
        resp
    }
}

pub(crate) type AuthResult<T> = Result<T, Failure>;

pub(crate) fn enabled(s: &AppState) -> AuthResult<&Auth> {
    match &s.auth {
        AuthMode::Enabled(a) => Ok(a),
        AuthMode::DisabledOnLoopback => Err(Failure(AuthError::Unavailable(text!(
            "authentication is disabled (--insecure-no-auth-loopback)"
        )))),
    }
}

pub(crate) fn principal(ctx: &RequestCtx) -> AuthResult<&Principal> {
    ctx.principal
        .as_ref()
        .ok_or(Failure(AuthError::Unauthorized))
}

/// Run blocking auth work (password hashing) off the async workers.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> apitorrent_auth::Result<T> + Send + 'static,
) -> AuthResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Failure(AuthError::Internal(e.to_string())))?
        .map_err(Failure)
}

fn status_for(
    s: &AppState,
    ctx: &RequestCtx,
    principal: Option<&Principal>,
) -> AuthResult<AuthStatus> {
    let insecure_transport = !ctx.secure && !is_loopback_host(&ctx.host);
    let Ok(auth) = enabled(s) else {
        return Ok(AuthStatus {
            setup_required: false,
            auth_disabled: true,
            user: principal.map(|p| p.user.clone()),
            session: None,
            second_factor_required: false,
            passkeys_available: false,
            passkey_hint: None,
            password_mode: PasswordMode::Off,
            insecure_transport,
        });
    };
    let passkeys_available = auth.passkeys_available(&ctx.host);
    let passkey_hint = if passkeys_available {
        None
    } else if let Some(url) = auth.public_url() {
        Some(url.to_string().trim_end_matches('/').to_owned())
    } else if is_loopback_host(&ctx.host) {
        let port = ctx
            .host
            .rsplit_once(':')
            .map(|(_, p)| p)
            .filter(|p| !p.contains(']'));
        // The same scheme the request came over: an HTTPS listener doesn't speak HTTP.
        let scheme = if ctx.secure { "https" } else { "http" };
        Some(port.map_or_else(
            || format!("{scheme}://localhost"),
            |p| format!("{scheme}://localhost:{p}"),
        ))
    } else {
        None
    };
    let pending = principal.is_some_and(Principal::pending_second_factor);
    Ok(AuthStatus {
        setup_required: auth.setup_required()?,
        auth_disabled: false,
        user: principal.filter(|_| !pending).map(|p| p.user.clone()),
        session: principal
            .and_then(Principal::session)
            .map(|s| s.state.clone()),
        second_factor_required: pending,
        passkeys_available,
        passkey_hint,
        password_mode: auth.password_mode(),
        insecure_transport,
    })
}

/// Set the new session's cookie and answer with the resulting status.
pub(crate) fn signed_in(
    s: &AppState,
    ctx: &RequestCtx,
    session: &NewSession,
) -> AuthResult<Response> {
    let auth = enabled(s)?;
    let principal = auth.authenticate_session(&session.secret)?;
    let status = status_for(s, ctx, principal.as_ref())?;
    let mut resp = Json(status).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        ctx.session_cookie(&session.secret, session.max_age.as_secs()),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

/// Who is signed in, and how one can sign in.
#[utoipa::path(
    get,
    path = "/auth/status",
    operation_id = "getAuthStatus",
    tag = "Signing in",
    responses((status = 200, body = AuthStatus))
)]
pub(crate) async fn status(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<AuthStatus>> {
    Ok(Json(status_for(&s, &ctx, ctx.principal.as_ref())?))
}

/// Start creating the first admin's passkey.
///
/// The setup token is the permission.
#[utoipa::path(
    post,
    path = "/auth/setup/start",
    operation_id = "startSetup",
    tag = "Signing in",
    responses((status = 200, body = CeremonyStart))
)]
pub(crate) async fn setup_start(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<SetupStartRequest>,
) -> AuthResult<Json<CeremonyStart>> {
    let auth = enabled(&s)?;
    Ok(Json(auth.start_setup(
        &ctx.host,
        &req.token,
        &req.username,
        req.display_name.as_deref(),
        &ctx.meta,
    )?))
}

/// Create the first admin with the new passkey.
#[utoipa::path(
    post,
    path = "/auth/setup/finish",
    operation_id = "finishSetup",
    tag = "Signing in",
    responses((status = 200, body = AuthStatus))
)]
pub(crate) async fn setup_finish(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<SetupFinishRequest>,
) -> AuthResult<Response> {
    let auth = enabled(&s)?;
    let session = auth.finish_setup(
        &ctx.host,
        &req.ceremony_id,
        &req.credential,
        req.passkey_name.as_deref(),
        &ctx.meta,
    )?;
    signed_in(&s, &ctx, &session)
}

/// Create the first admin with a password.
#[utoipa::path(
    post,
    path = "/auth/setup/password",
    operation_id = "setupWithPassword",
    tag = "Signing in",
    responses((status = 200, body = AuthStatus))
)]
pub(crate) async fn setup_password(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<SetupPasswordRequest>,
) -> AuthResult<Response> {
    let auth = enabled(&s)?.clone();
    let meta = ctx.meta.clone();
    let session = blocking(move || {
        auth.setup_with_password(
            &req.token,
            &req.username,
            req.display_name.as_deref(),
            &req.password,
            &meta,
        )
    })
    .await?;
    signed_in(&s, &ctx, &session)
}

/// Start signing in with a passkey.
#[utoipa::path(
    post,
    path = "/auth/login/passkey/start",
    operation_id = "startLogin",
    tag = "Signing in",
    responses((status = 200, body = CeremonyStart))
)]
pub(crate) async fn login_start(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<CeremonyStart>> {
    Ok(Json(enabled(&s)?.start_login(&ctx.host, &ctx.meta)?))
}

/// Sign in with a passkey.
///
/// Sets the session cookie.
#[utoipa::path(
    post,
    path = "/auth/login/passkey/finish",
    operation_id = "finishLogin",
    tag = "Signing in",
    responses((status = 200, body = AuthStatus))
)]
pub(crate) async fn login_finish(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<PasskeyFinishRequest>,
) -> AuthResult<Response> {
    let session = enabled(&s)?.finish_login(
        &ctx.host,
        &req.ceremony_id,
        &req.credential,
        &ctx.meta,
        ctx.principal.as_ref(),
    )?;
    signed_in(&s, &ctx, &session)
}

/// Sign in with a password.
///
/// Also the second step after a passkey, for accounts that use both. Sets the session cookie.
#[utoipa::path(
    post,
    path = "/auth/login/password",
    operation_id = "loginWithPassword",
    tag = "Signing in",
    responses((status = 200, body = AuthStatus))
)]
pub(crate) async fn login_password(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<PasswordLoginRequest>,
) -> AuthResult<Response> {
    let auth = enabled(&s)?.clone();
    let meta = ctx.meta.clone();
    let current = ctx.principal.clone();
    let session = blocking(move || match current {
        Some(p) if p.pending_second_factor() => {
            auth.complete_second_factor(&p, &req.password, &meta)
        }
        current => auth.password_login(
            req.username.as_deref().unwrap_or_default(),
            &req.password,
            &meta,
            current.as_ref(),
        ),
    })
    .await?;
    signed_in(&s, &ctx, &session)
}

/// Sign out.
#[utoipa::path(
    post,
    path = "/auth/logout",
    operation_id = "logout",
    tag = "Signing in",
    responses((status = 204))
)]
pub(crate) async fn logout(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Response> {
    if let (AuthMode::Enabled(auth), Some(p)) = (&s.auth, &ctx.principal) {
        auth.logout(p, &ctx.meta)?;
    }
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut()
        .insert(header::SET_COOKIE, ctx.clear_cookie());
    Ok(resp)
}

/// Start confirming it's you with a passkey.
///
/// Creating tokens and other sensitive steps need a recent sign-in.
#[utoipa::path(
    post,
    path = "/auth/reauth/passkey/start",
    operation_id = "startReauth",
    tag = "Signing in",
    responses((status = 200, body = CeremonyStart))
)]
pub(crate) async fn reauth_start(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<CeremonyStart>> {
    Ok(Json(enabled(&s)?.start_reauth(
        &ctx.host,
        principal(&ctx)?,
        &ctx.meta,
    )?))
}

/// Confirm it's you with a passkey.
#[utoipa::path(
    post,
    path = "/auth/reauth/passkey/finish",
    operation_id = "finishReauth",
    tag = "Signing in",
    responses((status = 200, body = AuthStatus))
)]
pub(crate) async fn reauth_finish(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<PasskeyFinishRequest>,
) -> AuthResult<Response> {
    let session = enabled(&s)?.finish_reauth(
        &ctx.host,
        principal(&ctx)?,
        &req.ceremony_id,
        &req.credential,
        &ctx.meta,
    )?;
    signed_in(&s, &ctx, &session)
}

/// Confirm it's you with a password.
#[utoipa::path(
    post,
    path = "/auth/reauth/password",
    operation_id = "reauthWithPassword",
    tag = "Signing in",
    responses((status = 200, body = AuthStatus))
)]
pub(crate) async fn reauth_password(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<PasswordRequest>,
) -> AuthResult<Response> {
    let auth = enabled(&s)?.clone();
    let p = principal(&ctx)?.clone();
    let meta = ctx.meta.clone();
    let session = blocking(move || auth.reauth_with_password(&p, &req.password, &meta)).await?;
    signed_in(&s, &ctx, &session)
}

/// Your passkeys.
#[utoipa::path(
    get,
    path = "/auth/passkeys",
    operation_id = "listPasskeys",
    tag = "Account",
    responses((status = 200, body = Vec<PasskeyInfo>))
)]
pub(crate) async fn passkeys(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<Vec<PasskeyInfo>>> {
    Ok(Json(enabled(&s)?.list_passkeys(principal(&ctx)?)?))
}

/// Start adding a passkey.
#[utoipa::path(
    post,
    path = "/auth/passkeys/start",
    operation_id = "startAddPasskey",
    tag = "Account",
    responses((status = 200, body = CeremonyStart))
)]
pub(crate) async fn passkey_start(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<CeremonyStart>> {
    Ok(Json(
        enabled(&s)?.start_add_passkey(&ctx.host, principal(&ctx)?)?,
    ))
}

/// Add a passkey.
#[utoipa::path(
    post,
    path = "/auth/passkeys/finish",
    operation_id = "finishAddPasskey",
    tag = "Account",
    responses((status = 201, body = PasskeyInfo))
)]
pub(crate) async fn passkey_finish(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<AddPasskeyFinishRequest>,
) -> AuthResult<(StatusCode, Json<PasskeyInfo>)> {
    let info = enabled(&s)?.finish_add_passkey(
        &ctx.host,
        principal(&ctx)?,
        &req.ceremony_id,
        &req.credential,
        req.name.as_deref(),
        &ctx.meta,
    )?;
    Ok((StatusCode::CREATED, Json(info)))
}

/// Rename a passkey.
#[utoipa::path(
    patch,
    path = "/auth/passkeys/{id}",
    operation_id = "renamePasskey",
    tag = "Account",
    responses((status = 204))
)]
pub(crate) async fn passkey_rename(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
    Json(req): Json<RenameRequest>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.rename_passkey(principal(&ctx)?, &id, &req.name)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Remove a passkey.
#[utoipa::path(
    delete,
    path = "/auth/passkeys/{id}",
    operation_id = "deletePasskey",
    tag = "Account",
    responses((status = 204))
)]
pub(crate) async fn passkey_delete(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.remove_passkey(principal(&ctx)?, &id, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Set your password.
#[utoipa::path(
    put,
    path = "/auth/password",
    operation_id = "setPassword",
    tag = "Account",
    responses((status = 204))
)]
pub(crate) async fn password_set(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<PasswordRequest>,
) -> AuthResult<StatusCode> {
    let auth = enabled(&s)?.clone();
    let p = principal(&ctx)?.clone();
    let meta = ctx.meta.clone();
    blocking(move || auth.set_password(&p, &req.password, &meta)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Remove your password.
#[utoipa::path(
    delete,
    path = "/auth/password",
    operation_id = "deletePassword",
    tag = "Account",
    responses((status = 204))
)]
pub(crate) async fn password_delete(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.remove_password(principal(&ctx)?, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Your API tokens.
#[utoipa::path(
    get,
    path = "/auth/tokens",
    operation_id = "listTokens",
    tag = "Account",
    responses((status = 200, body = Vec<ApiTokenInfo>))
)]
pub(crate) async fn tokens(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<Vec<ApiTokenInfo>>> {
    Ok(Json(enabled(&s)?.list_tokens(principal(&ctx)?)?))
}

/// Create an API token.
///
/// It works in the space this request is in. Needs a browser session with a recent sign-in,
/// or a device that may manage the account. The token itself is shown only here.
#[utoipa::path(
    post,
    path = "/auth/tokens",
    operation_id = "createToken",
    tag = "Account",
    responses((status = 201, body = CreatedToken))
)]
pub(crate) async fn token_create(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<CreateTokenRequest>,
) -> AuthResult<Response> {
    // Bound to the space the request is in: a client using it lands there.
    let space = ctx
        .space
        .as_ref()
        .map_or(apitorrent_types::spaces::DEFAULT_SPACE, |h| h.id);
    let created: CreatedToken =
        enabled(&s)?.create_token_in(principal(&ctx)?, space, &req, &ctx.meta)?;
    let mut resp = (StatusCode::CREATED, Json(created)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

/// Give an API token a new secret.
///
/// The old one stops working at once. The token's name and what it may do stay. Needs a browser
/// session with a recent sign-in, or a device that may manage the account. The new secret is shown
/// only here.
#[utoipa::path(
    post,
    path = "/auth/tokens/{id}/roll",
    operation_id = "rollToken",
    tag = "Account",
    responses((status = 200, body = CreatedToken))
)]
pub(crate) async fn token_roll(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> AuthResult<Response> {
    let rolled = enabled(&s)?.roll_token(principal(&ctx)?, &id, &ctx.meta)?;
    let mut resp = Json(rolled).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

/// Revoke an API token.
#[utoipa::path(
    delete,
    path = "/auth/tokens/{id}",
    operation_id = "deleteToken",
    tag = "Account",
    responses((status = 204))
)]
pub(crate) async fn token_delete(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.revoke_token(principal(&ctx)?, &id, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The browsers you are signed in with.
#[utoipa::path(
    get,
    path = "/auth/sessions",
    operation_id = "listSessions",
    tag = "Account",
    responses((status = 200, body = Vec<SessionInfo>))
)]
pub(crate) async fn sessions(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<Vec<SessionInfo>>> {
    Ok(Json(enabled(&s)?.list_sessions(principal(&ctx)?)?))
}

/// Sign a browser out.
#[utoipa::path(
    delete,
    path = "/auth/sessions/{id}",
    operation_id = "deleteSession",
    tag = "Account",
    responses((status = 204))
)]
pub(crate) async fn session_delete(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> AuthResult<Response> {
    let p = principal(&ctx)?;
    let current = p.session().is_some_and(|c| c.public_id == id);
    enabled(&s)?.revoke_session(p, &id, &ctx.meta)?;
    let mut resp = StatusCode::NO_CONTENT.into_response();
    if current {
        resp.headers_mut()
            .insert(header::SET_COOKIE, ctx.clear_cookie());
    }
    Ok(resp)
}

// ----- Paired devices -----

/// Answers that carry a secret are never cached.
fn no_store(mut resp: Response) -> Response {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// Ask to be paired, as an app does.
///
/// Answers a code for the user to approve in a browser, and a secret to poll with.
#[utoipa::path(
    post,
    path = "/auth/devices/requests",
    operation_id = "requestDevice",
    tag = "Devices",
    responses((status = 201, body = DeviceRequestStarted))
)]
pub(crate) async fn device_request(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<DeviceRequestStart>,
) -> AuthResult<Response> {
    let served = s.tls.as_ref().and_then(crate::tls::TlsCtx::served_key);
    let started: DeviceRequestStarted =
        enabled(&s)?.start_device_request(&req, served, &ctx.meta)?;
    Ok(no_store(
        (StatusCode::CREATED, Json(started)).into_response(),
    ))
}

/// Ask whether the pairing was approved.
///
/// The poll secret is the permission.
#[utoipa::path(
    post,
    path = "/auth/devices/poll",
    operation_id = "pollDevice",
    tag = "Devices",
    responses((status = 200, body = DevicePollResponse))
)]
pub(crate) async fn device_poll(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<DevicePollRequest>,
) -> AuthResult<Response> {
    let r: DevicePollResponse = enabled(&s)?.poll_device_request(&req.poll_secret, &ctx.meta)?;
    Ok(no_store(Json(r).into_response()))
}

/// What asks to be paired with a code.
#[utoipa::path(
    post,
    path = "/auth/devices/lookup",
    operation_id = "lookupDevice",
    tag = "Devices",
    responses((status = 200, body = DeviceRequestInfo))
)]
pub(crate) async fn device_lookup(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<DeviceCodeRequest>,
) -> AuthResult<Json<DeviceRequestInfo>> {
    Ok(Json(enabled(&s)?.lookup_device_request(
        principal(&ctx)?,
        &req.user_code,
        &ctx.meta,
    )?))
}

/// Approve a device.
///
/// It works in the space this request is in.
#[utoipa::path(
    post,
    path = "/auth/devices/approve",
    operation_id = "approveDevice",
    tag = "Devices",
    responses((status = 204))
)]
pub(crate) async fn device_approve(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<ApproveDeviceRequest>,
) -> AuthResult<StatusCode> {
    let space = ctx
        .space
        .as_ref()
        .map_or(apitorrent_types::spaces::DEFAULT_SPACE, |h| h.id);
    enabled(&s)?.approve_device_request(principal(&ctx)?, space, &req, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Refuse a device.
#[utoipa::path(
    post,
    path = "/auth/devices/deny",
    operation_id = "denyDevice",
    tag = "Devices",
    responses((status = 204))
)]
pub(crate) async fn device_deny(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Json(req): Json<DeviceCodeRequest>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.deny_device_request(principal(&ctx)?, &req.user_code, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Your paired devices.
#[utoipa::path(
    get,
    path = "/auth/devices",
    operation_id = "listDevices",
    tag = "Devices",
    responses((status = 200, body = Vec<DeviceInfo>))
)]
pub(crate) async fn devices(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<Vec<DeviceInfo>>> {
    Ok(Json(enabled(&s)?.list_devices(principal(&ctx)?)?))
}

/// A link that signs the device's user in on a browser, once.
///
/// They create a passkey there. For devices with the `account` permission.
#[utoipa::path(
    post,
    path = "/auth/devices/browser-link",
    operation_id = "createBrowserLink",
    tag = "Devices",
    responses((status = 200, body = BrowserLink))
)]
pub(crate) async fn browser_link(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
) -> AuthResult<Json<BrowserLink>> {
    let link = enabled(&s)?.create_browser_link(principal(&ctx)?, &ctx.meta)?;
    Ok(Json(BrowserLink {
        token: link.secret,
        expires_at: link.record.expires_at,
    }))
}

/// Remove a paired device.
#[utoipa::path(
    delete,
    path = "/auth/devices/{id}",
    operation_id = "deleteDevice",
    tag = "Devices",
    responses((status = 204))
)]
pub(crate) async fn device_delete(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestCtx>,
    Path(id): Path<String>,
) -> AuthResult<StatusCode> {
    enabled(&s)?.revoke_device(principal(&ctx)?, &id, &ctx.meta)?;
    Ok(StatusCode::NO_CONTENT)
}
