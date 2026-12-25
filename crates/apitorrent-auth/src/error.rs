use apitorrent_text::{Text, text};
use std::time::Duration;

/// Why an auth operation failed. The server maps each variant to a status and a stable
/// error code ([`AuthError::code`]).
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum AuthError {
    InvalidRequest(Text),
    /// Deliberately vague: the client learns only that it didn't work.
    Unauthorized,
    InvalidSetupToken,
    InvalidRegistrationToken,
    AlreadySetUp,
    /// An invitation or recovery link that is wrong, used, revoked or expired. Which of
    /// these is not said.
    InvalidLink,
    RateLimited(Duration),
    ReauthRequired,
    Forbidden(Text),
    NotFound,
    Unavailable(Text),
    Conflict(Text),
    Database(#[from] rusqlite::Error),
    Internal(String),
}

impl AuthError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::InvalidRequest(why) => why.clone(),
            Self::Unauthorized => text!("authentication failed"),
            Self::InvalidSetupToken => text!("the setup token is wrong or has expired"),
            Self::InvalidRegistrationToken => text!(
                "the registration token is wrong, used or expired: make a new one on the server with `apitorrentd register-device`"
            ),
            Self::AlreadySetUp => text!("this instance is already set up"),
            Self::InvalidLink => {
                text!("this link doesn't work: it was already used, was revoked, or has expired")
            }
            Self::RateLimited(why) => text!(
                "too many attempts; try again in {seconds} seconds",
                seconds = why.as_secs().max(1)
            ),
            Self::ReauthRequired => text!("sign in again to confirm it's you"),
            Self::Forbidden(why) => why.clone(),
            Self::NotFound => text!("not found"),
            Self::Unavailable(why) => why.clone(),
            Self::Conflict(why) => why.clone(),
            Self::Database(why) => text!("database error"; why),
            Self::Internal(why) => text!("internal error"; why),
        }
    }
}

apitorrent_text::told!(AuthError);

impl AuthError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::Unauthorized => "unauthorized",
            Self::InvalidSetupToken => "invalid_setup_token",
            Self::InvalidRegistrationToken => "invalid_registration_token",
            Self::AlreadySetUp => "already_set_up",
            Self::InvalidLink => "invalid_link",
            Self::RateLimited(_) => "rate_limited",
            Self::ReauthRequired => "reauth_required",
            Self::Forbidden(_) => "forbidden",
            Self::NotFound => "not_found",
            Self::Unavailable(_) => "unavailable",
            Self::Conflict(_) => "conflict",
            Self::Database(_) | Self::Internal(_) => "internal",
        }
    }
}

pub type Result<T, E = AuthError> = std::result::Result<T, E>;
