//! Keeping torrent traffic on chosen network interfaces: the setting, how each interface is
//! doing, and the interfaces there are.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{PortForwardStatus, Reachability};

/// Which network interfaces torrent traffic uses. Peers, the DHT, local discovery, trackers,
/// web seeds, port forwarding, the blocklist download, and plugins' requests go through them
/// and no other; while none is up, nothing is sent. The web UI and API don't follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct NetworkSettings {
    /// In order of preference. Empty: any interface.
    pub interfaces: Vec<NetworkChoice>,
    /// Private torrents use every main interface, as others do. Off, they use one address at
    /// a time, the first interface that is up: some private trackers don't allow an account
    /// at several addresses.
    pub private_on_all: bool,
}

/// An interface torrent traffic may use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkChoice {
    /// Its name, such as `wg0` or, on Windows, `Ethernet`.
    pub interface: String,
    /// Used only while no main interface is up: the first backup that is up then.
    #[serde(default)]
    pub backup: bool,
    /// The IP addresses of DNS servers to ask through it. Empty: the ones the system has
    /// for the interface.
    #[serde(default)]
    pub dns: Vec<String>,
    /// The peer port on it, such as the one a VPN provider forwards. 0: the server's.
    #[serde(default)]
    pub peer_port: u16,
}

/// How a network interface is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NetworkState {
    Up,
    /// No interface has the name.
    Missing,
    /// It is there, but turned off or disconnected.
    Off,
    /// It has no address to send from.
    NoAddress,
}

/// An interface torrent traffic may use, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkStatus {
    pub interface: String,
    pub state: NetworkState,
    pub backup: bool,
    /// Whether torrents use it now, or would if it were up. False for a backup that isn't
    /// needed.
    pub in_use: bool,
    /// The addresses traffic comes from. A family without one isn't used.
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    /// The DNS servers asked through the interface. With none, names can't be looked up,
    /// and only trackers and peers given by address are reached.
    pub dns: Vec<String>,
    /// Why the peer port can't be opened although the interface is up.
    pub problem: Option<String>,
    pub peer_port: u16,
    /// The router's port forwards on it; null when port forwarding is off.
    pub port_forward: Option<PortForwardStatus>,
    /// Whether peers on the internet can connect in through it, and its public address.
    pub reachability: Reachability,
}

/// The network interfaces of a space's torrents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceNetworks {
    /// The space's own; null: the server's.
    pub own: Option<NetworkSettings>,
}

/// A network interface on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkInterface {
    pub name: String,
    pub up: bool,
    pub addresses: Vec<String>,
}

/// `GET /network`: the server's network interfaces, and how those that torrents may use are
/// doing. For server admins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkOverview {
    pub interfaces: Vec<NetworkInterface>,
    /// The ones in the server's settings; empty: any.
    pub server: Vec<NetworkStatus>,
    /// Of each space with its own.
    pub spaces: Vec<SpaceNetworkStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceNetworkStatus {
    /// The space's slug.
    pub space: String,
    /// Empty: any interface.
    pub networks: Vec<NetworkStatus>,
}
