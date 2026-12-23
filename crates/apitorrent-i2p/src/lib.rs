//! I2P addresses, and connections over I2P through the SAM interface of a router the user runs.

mod name;
pub mod sam;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use apitorrent_netif::is_i2p_host;
pub use name::{BadName, DestHash, Destination, is_i2p_url};
