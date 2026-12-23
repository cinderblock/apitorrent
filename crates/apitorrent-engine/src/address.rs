//! Who a peer is, on whichever network it is.
//!
//! Most peers are an IP address and a port. A network with addresses of its own adds a variant
//! here, and a [`Transport`] to reach them over.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;

use apitorrent_i2p::{BadName, DestHash};

/// Where a peer is connected, or can be reached.
///
/// Torrents keep a great many, so one is no larger than a [`SocketAddr`]: what doesn't fit goes
/// behind a pointer.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PeerAddr {
    Ip(SocketAddr),
    /// The hash of an I2P destination. I2P peers have no ports.
    I2p(Arc<DestHash>),
    /// Where the other end of a WebRTC connection is. Nobody can be reached there without
    /// being introduced, so it is never dialed or passed on.
    WebRtc(Arc<SocketAddr>),
}

/// Who is behind an address: what bans and reputation go by.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PeerHost {
    Ip(IpAddr),
    I2p(Arc<DestHash>),
}

/// How a peer's connection is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transport {
    #[default]
    Tcp,
    /// uTP (BEP 29).
    Utp,
    /// A stream of an I2P router's.
    I2p,
    /// A WebRTC data channel, as web browsers have.
    WebRtc,
}

impl PeerAddr {
    pub fn host(&self) -> PeerHost {
        match self {
            Self::Ip(a) => PeerHost::Ip(a.ip()),
            Self::I2p(d) => PeerHost::I2p(d.clone()),
            Self::WebRtc(a) => PeerHost::Ip(a.ip()),
        }
    }

    /// The IP address and port to reach it at, for what only peers that have one can do.
    pub fn socket(&self) -> Option<SocketAddr> {
        match self {
            Self::Ip(a) => Some(*a),
            Self::I2p(_) | Self::WebRtc(_) => None,
        }
    }

    pub fn ip(&self) -> Option<IpAddr> {
        self.host().ip()
    }

    pub(crate) fn is_i2p(&self) -> bool {
        matches!(self, Self::I2p(_))
    }

    /// Whether it can be connected to, now that we know it.
    pub(crate) fn dialable(&self) -> bool {
        !matches!(self, Self::WebRtc(_))
    }

    /// The same address, with an IPv4 one written as IPv6 (`::ffff:1.2.3.4`) as itself.
    pub(crate) fn to_canonical(&self) -> Self {
        match self {
            Self::Ip(a) => Self::Ip(SocketAddr::new(a.ip().to_canonical(), a.port())),
            Self::I2p(_) | Self::WebRtc(_) => self.clone(),
        }
    }
}

impl PeerHost {
    pub fn ip(&self) -> Option<IpAddr> {
        match self {
            Self::Ip(ip) => Some(*ip),
            Self::I2p(_) => None,
        }
    }

    /// The same host, with an IPv4 address written as IPv6 (`::ffff:1.2.3.4`) as itself.
    pub(crate) fn to_canonical(&self) -> Self {
        match self {
            Self::Ip(ip) => Self::Ip(ip.to_canonical()),
            Self::I2p(_) => self.clone(),
        }
    }
}

impl From<SocketAddr> for PeerAddr {
    fn from(a: SocketAddr) -> Self {
        Self::Ip(a)
    }
}

impl From<DestHash> for PeerAddr {
    fn from(d: DestHash) -> Self {
        Self::I2p(Arc::new(d))
    }
}

impl From<IpAddr> for PeerHost {
    fn from(ip: IpAddr) -> Self {
        Self::Ip(ip)
    }
}

impl PartialEq<SocketAddr> for PeerAddr {
    fn eq(&self, other: &SocketAddr) -> bool {
        self.socket() == Some(*other)
    }
}

impl fmt::Display for PeerAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip(a) => a.fmt(f),
            Self::I2p(d) => d.fmt(f),
            Self::WebRtc(a) => a.fmt(f),
        }
    }
}

impl fmt::Debug for PeerAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for PeerHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip(ip) => ip.fmt(f),
            Self::I2p(d) => d.fmt(f),
        }
    }
}

impl fmt::Debug for PeerHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for PeerAddr {
    type Err = BadName;

    /// `203.0.113.5:6881`, `[2001:db8::1]:6881`, or a `.b32.i2p` name.
    fn from_str(s: &str) -> Result<Self, BadName> {
        if let Ok(a) = s.parse::<SocketAddr>() {
            return Ok(a.into());
        }
        s.parse::<DestHash>().map(Into::into)
    }
}

impl FromStr for PeerHost {
    type Err = BadName;

    /// An IP address, or a `.b32.i2p` name.
    fn from_str(s: &str) -> Result<Self, BadName> {
        if let Ok(ip) = s.parse::<IpAddr>() {
            return Ok(ip.into());
        }
        s.parse::<DestHash>().map(|d| Self::I2p(Arc::new(d)))
    }
}

impl fmt::Display for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Tcp => "TCP",
            Self::Utp => "uTP",
            Self::I2p => "I2P",
            Self::WebRtc => "WebRTC",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ordinary torrents keep thousands of these.
    #[test]
    fn an_address_is_no_larger_than_an_ip_one() {
        assert_eq!(size_of::<PeerAddr>(), size_of::<SocketAddr>());
        assert_eq!(size_of::<Option<PeerAddr>>(), size_of::<SocketAddr>());
    }

    #[test]
    fn addresses_read_back() {
        let hash = DestHash([3; 32]);
        for text in ["203.0.113.5:6881", "[2001:db8::1]:6881", &hash.to_string()] {
            assert_eq!(text.parse::<PeerAddr>().unwrap().to_string(), text);
        }
        let i2p: PeerAddr = hash.into();
        assert_eq!((i2p.socket(), i2p.host().ip()), (None, None));
        assert_eq!(i2p.host().to_string().parse(), Ok(i2p.host()));
        let far: SocketAddr = "203.0.113.5:6881".parse().unwrap();
        let webrtc = PeerAddr::WebRtc(Arc::new(far));
        assert_eq!((webrtc.socket(), webrtc.ip()), (None, Some(far.ip())));
        assert!(webrtc != PeerAddr::Ip(far) && !webrtc.dialable());
        let mapped: PeerAddr = "[::ffff:192.0.2.1]:5".parse().unwrap();
        assert_eq!(mapped.to_canonical().to_string(), "192.0.2.1:5");
        assert!("203.0.113.5".parse::<PeerAddr>().is_err());
    }
}
