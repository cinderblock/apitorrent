//! The IP blocklist: where it comes from (a setting), how its last refresh went, and the
//! lists plugins supply beside it.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

/// A blocklist kept up to date from a file or a URL. Peers at its addresses are never
/// connected to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct BlocklistSettings {
    pub enabled: bool,
    /// An `http://` or `https://` URL, or the full path of a file on the server. P2P, DAT or
    /// CIDR lines; plain, gzipped or zipped. A URL's query may hold a subscription's
    /// credentials, so only server admins see it.
    pub source: String,
    /// Hours between refreshes; 0 refreshes only when asked to.
    pub refresh_hours: u32,
}

impl Default for BlocklistSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            source: String::new(),
            refresh_hours: 24,
        }
    }
}

impl BlocklistSettings {
    /// Whether the source is a URL rather than a file.
    #[must_use]
    pub fn is_url(&self) -> bool {
        let s = self.source.trim_start().to_ascii_lowercase();
        s.starts_with("http://") || s.starts_with("https://")
    }

    /// The source without what may be a credential: a URL's user name, password, query and
    /// fragment.
    #[must_use]
    pub fn public_source(&self) -> String {
        let source = self.source.trim();
        if !self.is_url() {
            return source.to_owned();
        }
        let end = source.find(['?', '#']).unwrap_or(source.len());
        let (scheme, rest) = source[..end].split_once("://").unwrap_or_default();
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        format!("{scheme}://{host}{path}")
    }
}

/// `GET /blocklist`: the list in force, and how its last refresh went.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BlocklistStatus {
    /// Address ranges in force from the setting's list, after merging.
    pub ranges: u32,
    /// Address ranges in force from the daemon's `--blocklist`, beside the setting's.
    pub fixed_ranges: u32,
    /// Lists supplied by plugins, beside the setting's. In force even while it is off.
    pub plugins: Vec<PluginBlocklist>,
    /// Lines of the setting's list that couldn't be read, and were left out.
    pub skipped: u32,
    /// When the setting's list in force was loaded (Unix milliseconds); null without one.
    #[ts(type = "number | null")]
    pub updated_at: Option<i64>,
    /// The list in force came from an earlier source: the one set now hasn't loaded yet.
    pub from_earlier_source: bool,
    pub refreshing: bool,
    /// Why the last refresh failed; null after one that worked.
    pub error: Option<Text>,
    /// When the last refresh failed (Unix milliseconds).
    #[ts(type = "number | null")]
    pub failed_at: Option<i64>,
    /// When the next refresh is due (Unix milliseconds); null when none is planned.
    #[ts(type = "number | null")]
    pub next_refresh_at: Option<i64>,
}

/// A blocklist supplied by a plugin with the `blocklist:write` capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PluginBlocklist {
    /// The plugin's id.
    pub plugin: String,
    /// Address ranges in force, after merging.
    pub ranges: u32,
    /// Lines that couldn't be read, and were left out.
    pub skipped: u32,
    /// When the plugin supplied the list (Unix milliseconds).
    #[ts(type = "number")]
    pub updated_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_stay_out_of_the_public_source() {
        let shown = |source: &str| {
            BlocklistSettings {
                source: source.into(),
                ..BlocklistSettings::default()
            }
            .public_source()
        };
        assert_eq!(
            shown("https://me:pw@list.example/a/b.gz?username=me&pin=123#x"),
            "https://list.example/a/b.gz"
        );
        assert_eq!(shown("https://list.example?pin=1"), "https://list.example");
        assert_eq!(shown("HTTPS://list.example/@x"), "HTTPS://list.example/@x");
        assert_eq!(shown("/etc/block?list.p2p"), "/etc/block?list.p2p");
    }
}
