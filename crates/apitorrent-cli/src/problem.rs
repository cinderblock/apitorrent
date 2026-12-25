//! What can go wrong, and the exit code each has.

use std::fmt;
use std::process::ExitCode;

use apitorrent_client::ClientError;
use apitorrent_types::ApiError;

/// A failed command. The message is for a person; scripts go by the exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    /// 1: the server refused, or something here failed.
    Failed(String),
    /// 2, as for flags that make no sense.
    Usage(String),
    /// 3: no such torrent, or several the text could mean.
    NotFound(String),
    /// 4: not signed in, or not allowed to do this.
    SignIn(String),
    /// 5: the server can't be reached, or can't be trusted.
    Unreachable(String),
}

pub(crate) type Result<T> = std::result::Result<T, Problem>;

impl Problem {
    pub(crate) fn exit_code(&self) -> ExitCode {
        ExitCode::from(match self {
            Self::Failed(_) => 1,
            Self::Usage(_) => 2,
            Self::NotFound(_) => 3,
            Self::SignIn(_) => 4,
            Self::Unreachable(_) => 5,
        })
    }

    /// What an answer that isn't a success means.
    pub(crate) fn from_answer(status: u16, body: &[u8]) -> Self {
        let Ok(ApiError { code, message }) = serde_json::from_slice(body) else {
            return Self::Failed(format!(
                "the server answered {status}, and not as apitorrent does: check the address"
            ));
        };
        let message = message.to_string();
        match (status, code.as_str()) {
            (401, _) => Self::SignIn(format!(
                "{message}. Sign in again with `apitorrent login ADDRESS`, or check the API token"
            )),
            (403, _) => Self::SignIn(message),
            (404, "not_found") => Self::NotFound(message),
            _ => Self::Failed(message),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Failed(m)
        | Self::Usage(m)
        | Self::NotFound(m)
        | Self::SignIn(m)
        | Self::Unreachable(m)) = self;
        f.write_str(m)
    }
}

impl From<ClientError> for Problem {
    fn from(e: ClientError) -> Self {
        match e {
            ClientError::Url(m) => Self::Usage(m.to_string()),
            ClientError::Trust(_) | ClientError::PinMismatch(_) | ClientError::Connect(_) => {
                Self::Unreachable(e.to_string())
            }
            e => Self::Failed(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_problems() {
        let from = |status, code: &str| {
            let body = format!(r#"{{"code":"{code}","message":"Why"}}"#);
            Problem::from_answer(status, body.as_bytes())
        };
        assert_eq!(from(404, "not_found"), Problem::NotFound("Why".into()));
        assert_eq!(from(403, "forbidden"), Problem::SignIn("Why".into()));
        assert_eq!(from(409, "duplicate"), Problem::Failed("Why".into()));
        assert!(matches!(from(401, "unauthenticated"), Problem::SignIn(_)));
        let html = Problem::from_answer(404, b"<html>");
        assert!(matches!(html, Problem::Failed(m) if m.contains("404")));
    }
}
