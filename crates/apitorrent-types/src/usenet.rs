//! Usenet: the news servers that posts are downloaded from. Server admins only.

use std::fmt;

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// A news server, without its password.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NewsServer {
    pub id: String,
    /// A name or an IP address.
    pub host: String,
    pub port: u16,
    /// Connections are encrypted, and the server's certificate is checked.
    pub tls: bool,
    /// Empty for a server that asks for none.
    pub username: String,
    /// There is a password. It is never given back.
    pub password_set: bool,
    /// The most connections at once.
    pub connections: u32,
    /// Servers with a lower number are asked first; the others only for what those don't have.
    pub priority: u32,
    pub enabled: bool,
    /// Why it isn't used right now.
    pub problem: Option<Text>,
}

/// `POST /news-servers` and `PUT /news-servers/{id}`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SaveNewsServer {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub username: String,
    /// Without it, the server keeps the password it has. It needs a new one when `host` or
    /// `port` changes, or when `tls` is turned off: a saved password goes nowhere else.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub password: Option<String>,
    /// The most connections at once. Providers say how many an account may have.
    pub connections: u32,
    /// Servers with a lower number are asked first; the others only for what those don't have.
    pub priority: u32,
    pub enabled: bool,
}

impl Default for SaveNewsServer {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 563,
            tls: true,
            username: String::new(),
            password: None,
            connections: 10,
            priority: 0,
            enabled: true,
        }
    }
}

/// Secrets stay out of logs.
impl fmt::Debug for SaveNewsServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveNewsServer")
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

/// `POST /news-servers/test`: connect to a server, and sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TestNewsServer {
    /// The saved server whose password to use when `server` has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    pub server: SaveNewsServer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NewsServerTest {
    /// Why it doesn't work. `null` when it does.
    pub problem: Option<Text>,
}

/// What happens to posts once they are downloaded. They are always checked and repaired when
/// they come with PAR2 files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct UsenetSettings {
    /// Unpack their archives.
    pub unpack: bool,
    /// Keep the archives that were unpacked, and the PAR2 files. Otherwise they are deleted
    /// once everything is unpacked.
    pub keep_archives: bool,
}

impl Default for UsenetSettings {
    fn default() -> Self {
        Self {
            unpack: true,
            keep_archives: false,
        }
    }
}
