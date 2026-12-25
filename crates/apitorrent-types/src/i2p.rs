//! Torrents over I2P, through a router the user runs: the settings, how it is doing, and which
//! networks a torrent is on.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::ProxyType;

/// The networks a torrent is on.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TS, ToSchema,
)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TorrentNetwork {
    /// The ordinary network. Trackers on I2P aren't used.
    #[default]
    Internet,
    /// I2P and nothing else: no ordinary trackers, peers, DHT, local discovery, or web seeds.
    /// It waits while the I2P router can't be reached.
    I2p,
    /// Both. Whoever meets us in both places can tell that we are the same client, so I2P
    /// doesn't hide our IP address.
    Both,
}

/// The I2P router that torrents on I2P use, through its SAM interface. Applies at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct I2pSettings {
    /// While it is off, torrents on I2P wait.
    pub enabled: bool,
    /// The host name or IP address of its SAM interface. What goes to a router on another
    /// machine isn't encrypted.
    pub host: String,
    pub port: u16,
    /// How a router on another machine is reached. A settings update without it keeps the
    /// stored one; the API always gives it.
    #[serde(default)]
    #[ts(as = "RouterWay")]
    pub way: Option<RouterWay>,
    /// Routers each tunnel passes through, 1 to 7. More hides us better and is slower.
    pub tunnel_length: u8,
    /// Tunnels each way, 1 to 16. More is faster, and more work for the router.
    pub tunnel_count: u8,
}

impl Default for I2pSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "127.0.0.1".to_owned(),
            port: 7656,
            way: Some(RouterWay::default()),
            tunnel_length: 3,
            tunnel_count: 3,
        }
    }
}

/// How the server connects to an I2P router on another machine. One on the server itself is
/// always reached directly. How the router reaches I2P is set in the router.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "via", rename_all = "camelCase")]
#[ts(export)]
pub enum RouterWay {
    /// Over the server's network interfaces for torrents, and through the proxy when peers go
    /// through it.
    #[default]
    AsTorrents,
    /// Over a network interface of its own, through a proxy of its own, or both.
    Own {
        /// Null: wherever the system routes it.
        #[serde(default)]
        interface: Option<String>,
        #[serde(default)]
        proxy: Option<RouterProxy>,
    },
    /// Wherever the system routes it, and through no proxy.
    Direct,
}

/// A proxy for the connection to the I2P router alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RouterProxy {
    #[serde(rename = "type")]
    pub kind: ProxyType,
    /// Its host name or IP address.
    pub host: String,
    pub port: u16,
    /// Empty for a proxy without authentication.
    #[serde(default)]
    pub username: String,
    /// Write-only: the API never sends it back (see `password_set`). A settings update
    /// without it keeps the stored password; an empty string removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub password: Option<String>,
    /// Read-only: whether a password is stored. Ignored in updates.
    #[serde(default)]
    pub password_set: bool,
}

impl I2pSettings {
    /// The proxy only the router is reached through, if it has one.
    pub fn own_proxy(&self) -> Option<&RouterProxy> {
        match &self.way {
            Some(RouterWay::Own { proxy, .. }) => proxy.as_ref(),
            _ => None,
        }
    }

    pub fn own_proxy_mut(&mut self) -> Option<&mut RouterProxy> {
        match &mut self.way {
            Some(RouterWay::Own { proxy, .. }) => proxy.as_mut(),
            _ => None,
        }
    }
}

/// How one of our addresses on I2P is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "state", rename_all = "camelCase")]
#[ts(export)]
pub enum I2pState {
    /// I2P is off in the settings.
    #[default]
    Off,
    /// No torrent needs the address.
    Unused,
    /// On its way onto the network, which can take minutes.
    Connecting,
    Up {
        /// Our name there, ending in `.b32.i2p`.
        address: String,
    },
    /// Its torrents wait. It is tried again.
    Problem {
        /// Why, in English.
        detail: Text,
    },
}

/// How I2P is doing. Torrents that are on the ordinary network too have an address of their
/// own, so that it says nothing about those that are only on I2P.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct I2pStatus {
    /// For torrents that are only on I2P.
    pub alone: I2pState,
    /// For torrents that are on the ordinary network too.
    pub mixed: I2pState,
}

/// `PUT /torrents/{id}/network`: move a torrent to other networks. Its connections on those it
/// leaves are closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetNetworkRequest {
    pub network: TorrentNetwork,
}
