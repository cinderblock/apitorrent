//! WebRTC data channels as byte streams, over a UDP port shared with other protocols.
//!
//! A [`Hub`] stands for the port. It makes offers and answers, and every datagram of every
//! connection goes in through [`Hub::receive`] and out through the caller's [`Port`]: nothing
//! here opens a socket, looks at the machine's network interfaces, or asks a server for
//! anything it wasn't told to. The ICE, DTLS, and SCTP are [str0m]'s, which does no I/O.
//!
//! **Addresses.** An offer or answer holds exactly the addresses in the caller's [`Reach`],
//! and none that this crate found by itself. Those of the other side come from strangers, so
//! nothing is sent to one that isn't out on the internet unless [`Reach::local`] says so, and
//! never anything to or from one that the hub's rule refuses.
//!
//! **Strangers.** Descriptions are read by a small parser of our own ([`MAX_SDP`]) that only
//! knows data channels. A connection that doesn't open in the time the caller allows is gone
//! with its future, and one holds a bounded number of bytes.
//!
//! [str0m]: https://github.com/algesten/str0m

mod conn;
mod hub;
mod sdp;
mod stun;

use apitorrent_text::{Text, text};
use std::io;

pub use conn::{Answer, Channel, Offer, Stream, TheirOffer};
pub use hub::{Hub, Port, Reach, Sending};
pub use sdp::MAX_SDP;

/// Why there is no connection.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum Error {
    Sdp(&'static str),
    TooMany,
    Timeout,
    Closed,
    PortClosed,
    Protocol(#[from] str0m::RtcError),
    Io(#[from] io::Error),
}

impl Error {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Sdp(why) => text!("the other side's description can't be used"; why),
            Self::TooMany => text!("too many WebRTC connections are open or being made"),
            Self::Timeout => text!("the other side couldn't be reached in time"),
            Self::Closed => text!("the other side closed the connection"),
            Self::PortClosed => text!("the port is closed"),
            Self::Protocol(why) => Text::of(why),
            Self::Io(e) => Text::from(e),
        }
    }
}

apitorrent_text::told!(Error);
