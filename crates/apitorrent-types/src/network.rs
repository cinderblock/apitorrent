//! Binding torrent traffic to one network interface: the setting, how it is doing, and the
//! interfaces there are.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Which network interface torrent traffic uses. Peers, the DHT, local discovery, trackers,
/// web seeds, port forwarding, the blocklist download, and plugins' requests go through it
/// and no other; while it is down, nothing is sent. The web UI and API don't follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct BindSettings {
    /// The interface's name, such as `wg0` or, on Windows, `Ethernet`. Empty: any.
    pub interface: String,
    /// The IP addresses of DNS servers to ask through it. Empty: the ones the system has
    /// for the interface.
    pub dns: Vec<String>,
}

/// How the interface that torrent traffic is bound to is doing.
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

/// The interface torrent traffic is bound to. Nothing is sent unless it is up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkStatus {
    pub interface: String,
    pub state: NetworkState,
    /// The addresses traffic comes from. A family without one isn't used.
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    /// The DNS servers asked through the interface. With none, names can't be looked up,
    /// and only trackers and peers given by address are reached.
    pub dns: Vec<String>,
    /// Why the peer port can't be opened although the interface is up.
    pub problem: Option<String>,
}

/// `GET /network/interfaces`: a network interface on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkInterface {
    pub name: String,
    pub up: bool,
    pub addresses: Vec<String>,
}
