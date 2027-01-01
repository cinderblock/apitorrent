//! The apitorrent BitTorrent engine.
//!
//! The protocol-level pieces (bitfields, layout, picking, verification) are plain state with
//! no I/O. The session layer drives them from tokio tasks: one actor per torrent, one task
//! per peer connection.

mod address;
mod announce;
pub mod ban;
pub mod bitfield;
mod disk;
pub mod fileid;
pub mod filepool;
pub mod foreign_parts;
pub mod hashreq;
mod held_back;
mod i2p;
pub mod layout;
pub mod limits;
pub mod lsd;
pub mod metadata;
pub mod moves;
mod networks;
mod online;
pub mod partial;
pub mod parts;
mod peer;
pub mod picker;
pub mod port_check;
pub mod reachability;
pub mod reputation;
mod reserve;
mod route;
mod session;
pub mod ssl;
pub mod storage;
mod torrent;
mod turns;
mod uplink;
pub mod verify;
mod voices;
mod webrtc;
mod webseed;

pub use address::{PeerAddr, PeerHost, Transport};
pub use announce::{AnnounceNow, AnnounceRefused, TrackerStatus};
pub use apitorrent_i2p::sam::{Router as I2pRouter, Tunnels as I2pTunnels};
pub use apitorrent_netif as netif;
pub use apitorrent_proxy::{Credentials, Health, Proxy, ProxyKind, Reached};
pub use i2p::{I2pAddress, I2pConfig, I2pKeys, I2pReport, I2pState, NewKeys, is_this_machine};
pub use networks::Way;
pub use picker::PieceMap;
pub use reserve::Reservation;
pub use route::{NetworkMember, NetworkSet, Networks, Via};
pub use session::{
    AddError, DhtReport, PortAnswers, ProxySettings, Session, SessionConfig, SessionHeap,
    UplinkReport, listen_everywhere, peer_port_free,
};
pub use storage::{AdoptMode, Adopted};
pub use torrent::{
    AddTorrent, AdoptRefused, Adoption, ByHand, CantRead, EntryKey, EntryParams, EntryStats,
    FileEvent, FilePieces, FileReader, Offered, PeerInfo, PieceEvent, PieceOrigin, SpaceState,
    TorrentHandle, TorrentHeap, TorrentState, TorrentStats, UnwantedPolicy,
};
pub use webrtc::{BadStunServer, StunServer, WebRtc};
