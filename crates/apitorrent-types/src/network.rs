//! Keeping torrent traffic on chosen network interfaces: the setting, how each interface is
//! doing, and the interfaces there are.

use apitorrent_text::Text;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use utoipa::ToSchema;

use crate::{PortForwardStatus, ProxyType, Reachability};

/// Which network interfaces torrent traffic uses. Peers, the DHT, local discovery, trackers,
/// web seeds, port forwarding, the blocklist download, and plugins' requests go through them
/// and no other; while none is up, nothing is sent. The web UI and API don't follow it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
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

/// Peers in web browsers, over WebRTC, which WebSocket trackers (`ws://` and `wss://`) bring
/// together. Applies at once. They can't go through a proxy, so while one is set, none are met
/// and those trackers aren't contacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct WebRtcSettings {
    /// While it is off, WebSocket trackers aren't contacted either.
    pub enabled: bool,
    /// A STUN server, `host` or `host:port`, that is asked how the internet sees the peer port.
    /// It helps browsers reach us when the port isn't open, and it learns our IP address.
    /// Empty: none is asked.
    pub stun_server: String,
}

impl Default for WebRtcSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            stun_server: String::new(),
        }
    }
}

/// How the server connects to a proxy: the first hop of what goes through it, and nothing else.
/// Torrents wait while their own network interfaces are down, whatever this is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "via", rename_all = "camelCase")]
#[ts(export)]
pub enum ProxyWay {
    /// Over the network interfaces of the torrents that go through it.
    #[default]
    AsTorrents,
    /// Over a network interface of its own, and no other.
    Own { interface: String },
    /// Wherever the system routes it, whatever interfaces are chosen for torrents. A proxy on
    /// the server itself needs this while they are kept to an interface.
    Direct,
}

/// How a network interface is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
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
    pub problem: Option<Text>,
    pub peer_port: u16,
    /// The router's port forwards on it; null when port forwarding is off.
    pub port_forward: Option<PortForwardStatus>,
    /// Whether peers on the internet can connect in through it, and its public address.
    pub reachability: Reachability,
}

/// The network interfaces of a space's torrents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceNetworks {
    /// The space's own; null: the server's.
    pub own: Option<NetworkSettings>,
}

/// A network interface on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkInterface {
    pub name: String,
    pub up: bool,
    pub addresses: Vec<String>,
}

/// `GET /network`: the server's network interfaces, and how those that torrents may use are
/// doing. For server admins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkOverview {
    pub interfaces: Vec<NetworkInterface>,
    /// The ones in the server's settings; empty: any.
    pub server: Vec<NetworkStatus>,
    /// Of each space with its own.
    pub spaces: Vec<SpaceNetworkStatus>,
    /// Where the web UI and API listen; null when the settings don't decide it.
    pub web: Option<WebNetwork>,
    /// Which way everything goes, with the server's settings.
    pub routes: NetworkRoutes,
}

/// Which way each kind of traffic goes, as the server does it now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetworkRoutes {
    /// What traffic passes, each once. `paths` count them from 0.
    pub stops: Vec<RouteStop>,
    /// One for each way that is used at the same time.
    pub paths: Vec<RoutePath>,
    /// Kinds of traffic that go nowhere.
    pub off: Vec<TrafficOff>,
}

/// A kind of traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Traffic {
    /// Connections to peers, and web seeds.
    Peers,
    Trackers,
    /// Files and torrents added by a link.
    Links,
    /// Feeds and what else plugins ask for, the blocklist, and the country database.
    Requests,
    /// Peers that connect in, the DHT, and local discovery.
    Incoming,
    /// Everything of torrents on I2P.
    I2p,
    /// The web UI and API.
    Web,
    Updates,
}

/// Something traffic passes, or reaches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum RouteStop {
    Proxy {
        /// It is only for the connection to the I2P router.
        #[serde(rename = "forI2p")]
        for_i2p: bool,
        protocol: ProxyType,
        host: String,
        port: u16,
        /// It is on the server itself.
        here: bool,
        /// Whether the last connection to it worked; null before the first.
        reached: Option<bool>,
    },
    Interface {
        /// Null: wherever the system routes it.
        name: Option<String>,
        state: NetworkState,
        /// The addresses traffic comes from.
        addresses: Vec<String>,
        /// It is chosen in the settings as a backup.
        backup: bool,
    },
    Router {
        /// The SAM interface of the I2P router.
        host: String,
        port: u16,
        /// It is on the server itself.
        here: bool,
    },
    Internet,
    I2p,
    /// Whoever opens the web UI.
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RoutePath {
    pub traffic: Traffic,
    /// In order, as places in [`NetworkRoutes::stops`]. A proxy comes before the network
    /// interface it is reached over.
    pub stops: Vec<u32>,
    /// It is kept to a network interface from the settings.
    pub bound: bool,
    /// Why it doesn't work now. What would go this way waits.
    pub problem: Option<RouteProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RouteProblem {
    /// Which stop of the path can't be reached or used, from 0.
    pub at: u32,
    pub why: RouteProblemKind,
    /// More about it, in English.
    pub detail: Option<Text>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RouteProblemKind {
    /// The network interface is down.
    InterfaceDown,
    /// It is on the server itself, which no network interface leads to.
    OnThisMachine,
    /// The network interfaces chosen for torrents are down, and this waits with them although
    /// it goes another way.
    TorrentsWait,
    /// The last connection to it failed.
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrafficOff {
    pub traffic: Traffic,
    pub why: TrafficOffReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum TrafficOffReason {
    /// Force proxy, since a proxy can't carry it.
    ForceProxy,
    /// It is turned off in the settings.
    TurnedOff,
}

/// Where the web UI and API listen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WebNetwork {
    pub https: bool,
    pub port: u16,
    /// Whether only this machine may be let in, because the server uses plain HTTP.
    pub this_machine_only: bool,
    /// The network interfaces chosen in the settings, beside this machine's own address.
    /// Null: as the server was started.
    pub interfaces: Option<Vec<String>>,
    /// Where it was started to listen (`--api`): addresses, or interfaces, with the port.
    pub started: Vec<String>,
    /// The addresses it listens on now.
    pub listening: Vec<String>,
    /// Addresses it can't listen on, and why. It keeps trying.
    pub problems: Vec<Text>,
    /// A change that hasn't been confirmed; `interfaces` already has it.
    pub trial: Option<WebTrial>,
}

/// A change of the web UI's network interfaces that is undone unless one of the links is
/// opened in time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WebTrial {
    /// Until it is undone.
    pub seconds_left: u32,
    /// On each address of the change. Each holds a token that confirms it.
    pub links: Vec<String>,
}

/// `PUT /network/web`: the network interfaces the web UI and API listen on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SetWebNetwork {
    /// Null: as the server was started. Empty: only this machine.
    pub interfaces: Option<Vec<String>>,
}

/// `POST /network/web/confirm`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConfirmWebNetwork {
    /// From the link.
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, ToSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SpaceNetworkStatus {
    /// The space's slug.
    pub space: String,
    /// Empty: any interface.
    pub networks: Vec<NetworkStatus>,
    /// Which way its torrents go.
    pub routes: NetworkRoutes,
}
