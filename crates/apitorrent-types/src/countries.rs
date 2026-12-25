//! Peers' countries: looked up on the server, in a database kept there.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// Whether peers' countries are looked up, and in what. No address leaves the server for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct PeerCountriesSettings {
    pub enabled: bool,
    /// The full path of a `MaxMind` DB file (`.mmdb`) with countries on the server. Empty: DB-IP's
    /// IP to Country Lite, which the server downloads each month while someone looks at peers.
    pub file: String,
}

impl Default for PeerCountriesSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            file: String::new(),
        }
    }
}

/// Whose data the countries come from, for the credit it asks for where they show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CountriesFrom {
    /// "IP Geolocation by DB-IP", with a link to <https://db-ip.com>.
    DbIp,
    /// A `GeoLite` database, by `MaxMind`.
    MaxMind,
    /// A file that doesn't say.
    Other,
}

/// `GET /peer-countries` (server admins): the database in use, and how getting it went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PeerCountriesStatus {
    /// The database's own name for itself, such as `DBIP-Country-Lite`; null until one was
    /// needed.
    pub database: Option<String>,
    /// When it was made (Unix milliseconds).
    #[ts(type = "number | null")]
    pub built_at: Option<i64>,
    pub downloading: bool,
    /// Why the file couldn't be read or downloaded last time; null once it could.
    pub error: Option<Text>,
}
