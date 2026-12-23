//! A BitTorrent tracker client: HTTP and HTTPS trackers ([BEP 3], with [BEP 23] compact
//! peers, [BEP 7] `peers6` and [BEP 48] scrape) and UDP trackers ([BEP 15]).
//!
//! [`TrackerClient`] does the I/O and picks the protocol from the URL scheme. The protocol
//! itself lives in plain functions that are tested without a network: [`http`] builds
//! request URLs and parses response bodies, and [`udp`] encodes and decodes packets. Every
//! decoder treats its input as hostile: lengths, transaction ids and action codes are
//! checked, peer lists are capped at [`MAX_PEERS`], and no input makes it panic.
//!
//! HTTPS certificates are always verified against the operating system's trust store, and
//! nothing can turn that off (see the `tls` module).
//!
//! [`TrackerClient::set_proxy`] sends every request through a proxy: HTTP(S) trackers
//! through any kind, UDP trackers through a SOCKS5 UDP association. Proxies are never
//! picked up from the environment.
//!
//! WebSocket trackers, whose peers are met over WebRTC, are a client of their own: [`ws`].
//!
//! [`TrackerClient::on`] gives the [`Net`](apitorrent_netif::Net) requests go through: one
//! network interface, if the user bound to one. [`Http`] is the same for other downloads,
//! and [`guarded`] for URLs that someone else chose.
//!
//! [`i2p`] announces to trackers on I2P. Nothing else here connects to an I2P name, or looks one
//! up.
//!
//! Not yet supported: BEP 41 UDP URL options (the path and query of a `udp://` URL are
//! ignored).
//!
//! [BEP 3]: https://www.bittorrent.org/beps/bep_0003.html
//! [BEP 7]: https://www.bittorrent.org/beps/bep_0007.html
//! [BEP 15]: https://www.bittorrent.org/beps/bep_0015.html
//! [BEP 23]: https://www.bittorrent.org/beps/bep_0023.html
//! [BEP 48]: https://www.bittorrent.org/beps/bep_0048.html

mod bound;
mod client;
mod error;
pub mod guarded;
pub mod http;
pub mod i2p;
pub mod passkey;
mod strict;
#[cfg(feature = "testing")]
pub mod testing;
mod tls;
mod types;
pub mod udp;
pub mod ws;

pub use client::{TrackerClient, TrackerConfig};
pub use error::{RequestError, TrackerError};
/// Re-exported so users of [`Http`] share the exact same version.
pub use reqwest;
pub use strict::{Client, Http, Rules, Strict, unbound_http_client};
pub use tls::strict_tls;
pub use types::{
    AnnounceEvent, AnnounceRequest, AnnounceResponse, MAX_PEERS, MAX_SCRAPE_HASHES, ResponseQuirk,
    ScrapeResponse, ScrapeStats,
};
pub use udp::RetryPolicy;
