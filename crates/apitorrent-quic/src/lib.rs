//! Large files over UDP, as another way next to HTTPS, for connections that lose packets.
//!
//! It is QUIC: every packet is encrypted and has a number, and what got lost is sent again. Three
//! things are our own:
//!
//! - **How fast to send** ([`Pace`]): lost packets alone don't slow it down.
//! - **A file comes in pieces, each on a stream of its own.** The pieces after a gap don't wait for
//!   it, and [`Answer`] puts them in order. Those from the front of a part go first.
//! - **Who the server is** isn't a matter of certificates. A client asks over HTTPS, where the
//!   server has shown who it is, for the port and the hash of the key it has there. Only a server
//!   with that key is spoken to. So a relay may pass the packets on, and can't read them.
//!
//! A request is a stream from the client with an [`Ask`]. What comes back on it is the status and
//! the headers, as HTTP has them, and at the end how long the content was. This crate knows
//! nothing about files or who may have them: the server gives it something that [`Answers`].

mod client;
mod pace;
mod server;
mod timer;

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use noq::{RecvStream, SendStream, TransportConfig, VarInt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};

pub use client::{Answer, Line};
pub use pace::Pace;
pub use server::{Answers, Body, Listener, Reply};

const ALPN: &[u8] = b"apitorrent-files/1";
/// What one stream carries. A library that waits for a gap in a stream remembers what came
/// after it, and gives up on a stream with a thousand gaps.
const PIECE: usize = 256 * 1024;
/// How much of a stream may be on its way: more than a piece.
const ONE_STREAM: u32 = 512 * 1024;
/// What starts a piece: the number of the request, and where in its content the piece belongs.
const HEAD: usize = 16;
/// How many pieces may be on their way at once,
const PIECES: u32 = 512;
/// and how many bytes. A gigabit over 165 ms has 20 MB on its way, and what gets lost arrives
/// up to a whole round later.
const ON_THE_WAY: u32 = 64 * 1024 * 1024;
/// How many requests one connection may have open.
const REQUESTS: u32 = 32;
/// The longest request, and the longest status with its headers.
const MOST_WORDS: usize = 16 * 1024;
/// When nothing comes for this long, the connection is gone.
const GONE_AFTER: Duration = Duration::from_secs(20);
/// Something is sent this often, so that routers in between keep the way open.
const KEEP_OPEN: Duration = Duration::from_secs(5);
/// What is asked of the system for packets that wait. It may give less.
const BUFFER: usize = 8 * 1024 * 1024;

/// Nothing is wrong: it isn't needed any more.
const NOT_NEEDED: VarInt = VarInt::from_u32(0);
/// The content ends before its time.
const BROKE_OFF: VarInt = VarInt::from_u32(1);

/// What a client asks for.
#[derive(Clone, Serialize, Deserialize)]
pub struct Ask {
    /// The file's id.
    pub id: String,
    /// The part, as a `Range` header has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
    pub token: String,
}

impl std::fmt::Debug for Ask {
    /// Without the token.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ask")
            .field("id", &self.id)
            .field("range", &self.range)
            .finish_non_exhaustive()
    }
}

/// What a server says before the content.
#[derive(Debug, Serialize, Deserialize)]
struct Said {
    status: u16,
    headers: Vec<(String, String)>,
}

fn transport() -> Arc<TransportConfig> {
    let mut t = TransportConfig::default();
    t.max_concurrent_uni_streams(PIECES.into())
        .max_concurrent_bidi_streams(REQUESTS.into())
        .stream_receive_window(ONE_STREAM.into())
        .receive_window(ON_THE_WAY.into())
        .send_window(ON_THE_WAY.into())
        .max_idle_timeout(Some(
            GONE_AFTER.try_into().expect("a time far below the limit"),
        ))
        .keep_alive_interval(Some(KEEP_OPEN))
        .congestion_controller_factory(Arc::new(pace::PacedConfig));
    Arc::new(t)
}

/// A UDP socket with room for the packets of a fast line.
fn socket(on: SocketAddr) -> std::io::Result<std::net::UdpSocket> {
    let s = Socket::new(Domain::for_address(on), Type::DGRAM, Some(Protocol::UDP))?;
    if on.is_ipv6() {
        s.set_only_v6(false)?;
    }
    // As much of it as the system allows.
    let _ = s.set_recv_buffer_size(BUFFER);
    let _ = s.set_send_buffer_size(BUFFER);
    s.set_nonblocking(true)?;
    s.bind(&on.into())?;
    Ok(s.into())
}

/// A socket on all addresses, IPv6 too if the system has it.
fn socket_everywhere(port: u16) -> std::io::Result<std::net::UdpSocket> {
    socket((Ipv6Addr::UNSPECIFIED, port).into())
        .or_else(|_| socket((Ipv4Addr::UNSPECIFIED, port).into()))
}

/// Its length, and then the thing as JSON.
async fn say(to: &mut SendStream, it: &impl Serialize) -> Result<(), String> {
    let words = serde_json::to_vec(it).map_err(|e| e.to_string())?;
    let length = u32::try_from(words.len()).map_err(|e| e.to_string())?;
    let all = [&length.to_le_bytes()[..], &words].concat();
    to.write_all(&all).await.map_err(|e| e.to_string())
}

async fn hear<T: DeserializeOwned>(from: &mut RecvStream) -> Result<T, String> {
    let mut length = [0; 4];
    from.read_exact(&mut length)
        .await
        .map_err(|e| e.to_string())?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MOST_WORDS {
        return Err("it is too long".into());
    }
    let mut words = vec![0; length];
    from.read_exact(&mut words)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&words).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
