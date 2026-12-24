//! Usenet, for downloading: reading [NZB files](nzb), [asking news servers for articles](nntp),
//! [decoding what they send](yenc), [putting the files together](download), and [repairing
//! them](repair).
//!
//! No database and no queue. NZB files come from strangers, and articles from anyone at all,
//! so nothing here trusts a size, a name, or a position it is told.

pub mod download;
/// For tests, this crate's and others'.
#[cfg(any(test, feature = "test-server"))]
pub mod fake;
pub mod finish;
pub mod nntp;
pub mod nzb;
pub mod pool;
pub mod post;
pub mod repair;
pub mod yenc;

use std::borrow::Cow;

/// Text of an unknown encoding: UTF-8 when it is that, else Windows-1252, as old posts are.
pub(crate) fn text(raw: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(raw) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(raw).0,
    }
}
