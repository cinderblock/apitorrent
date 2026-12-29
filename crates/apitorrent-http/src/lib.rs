//! What apitorrent's HTTP servers have in common: the API's, and the one for TVs.
//!
//! [`Door`] listens on addresses that come and go, for one server. [`Outgoing`] answers a request
//! for a file, whole or in parts, and [`Slots`] limits how many go out at once. [`handover`] keeps
//! listeners open while the program restarts.

mod door;
pub mod handover;
mod send;
mod slots;

use apitorrent_text::Text;
use apitorrent_types::ApiError;
use axum::Json;
use axum::http::StatusCode;

pub use door::{
    Conn, Door, HANDSHAKE_TIMEOUT, Incoming, ListenError, Local, MAX_HANDSHAKES, Stream, Tls,
    covers, serve,
};
pub use send::{Always, Asked, Contents, FIRST_WAIT, Grant, Outgoing, asked, beyond, busy};
pub use slots::{Slot, Slots};

/// An error as the API says it.
pub fn error(status: StatusCode, code: &str, message: Text) -> (StatusCode, Json<ApiError>) {
    (
        status,
        Json(ApiError {
            code: code.to_owned(),
            message,
        }),
    )
}
