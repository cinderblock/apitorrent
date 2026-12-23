//! What a media server for TVs says: UPnP device architecture 1.0, with the `ContentDirectory:1`
//! and `ConnectionManager:1` services, and the headers DLNA adds.
//!
//! Nothing here opens a socket or knows about torrents. [`ssdp`] is how the server is found,
//! [`description`] what it says it is, [`soap`] how it is asked, [`didl`] how it lists media,
//! [`criteria`] what a player searches for, and [`event`] how it hears of changes.

pub mod criteria;
pub mod description;
pub mod didl;
pub mod event;
pub mod media;
pub mod soap;
pub mod ssdp;
mod xml;

pub use criteria::Criteria;
pub use media::{Kind, Type, media_type};
pub use xml::escape;

/// What `SERVER` says, in answers and announcements.
pub const SERVER: &str = concat!(
    "OS/1.0 UPnP/1.0 DLNADOC/1.50 apitorrent/",
    env!("CARGO_PKG_VERSION")
);

/// The types of the device and its services, as they are searched for.
pub const DEVICE: &str = "urn:schemas-upnp-org:device:MediaServer:1";
pub const CONTENT_DIRECTORY: &str = "urn:schemas-upnp-org:service:ContentDirectory:1";
pub const CONNECTION_MANAGER: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";
