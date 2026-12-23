//! Offers and answers, as browsers write them (RFC 8866, RFC 8841).
//!
//! We write ours from a fixed text, so nothing gets into one that isn't here: the addresses in
//! it are the caller's. Of theirs we read the few lines a data channel needs, and never hand
//! the text on.

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};

use crate::Error;

/// The longest offer or answer we read. Browsers' are 1 to 2 KiB.
pub const MAX_SDP: usize = 16 * 1024;

/// The most addresses we take from one offer or answer.
const MAX_CANDIDATES: usize = 16;

/// Who opens the DTLS connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setup {
    /// The other side chooses. Only in an offer.
    Either,
    /// The side that says so.
    Active,
    /// The side that hears it.
    Passive,
}

impl Setup {
    fn name(self) -> &'static str {
        match self {
            Self::Either => "actpass",
            Self::Active => "active",
            Self::Passive => "passive",
        }
    }
}

/// One side of a connection, as its offer or answer describes it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Description {
    pub ufrag: String,
    pub password: String,
    /// SHA-256 of the certificate it will show.
    pub fingerprint: [u8; 32],
    pub setup: Setup,
    /// The name of the section, which an answer repeats.
    pub mid: String,
    pub candidates: Vec<SocketAddr>,
}

impl std::fmt::Debug for Description {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Not the password, nor the addresses.
        f.debug_struct("Description")
            .field("setup", &self.setup)
            .field("candidates", &self.candidates.len())
            .finish_non_exhaustive()
    }
}

/// ICE names and passwords are of these characters only (RFC 8839).
fn is_ice_text(s: &str, length: std::ops::RangeInclusive<usize>) -> bool {
    length.contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

fn fingerprint(value: &str) -> Option<[u8; 32]> {
    let (hash, digest) = value.split_once(' ')?;
    if !hash.eq_ignore_ascii_case("sha-256") {
        return None;
    }
    let mut out = [0; 32];
    let mut parts = digest.trim().split(':');
    for byte in &mut out {
        let part = parts.next().filter(|p| p.len() == 2)?;
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// The address of a candidate over UDP. `None` for the others, and for names: a browser hides
/// its local address behind one that only its own network can look up.
fn candidate(value: &str) -> Option<SocketAddr> {
    let mut parts = value.split_ascii_whitespace();
    let _foundation = parts.next()?;
    let component = parts.next()?;
    let transport = parts.next()?;
    let _priority = parts.next()?;
    let ip: IpAddr = parts.next()?.parse().ok()?;
    let port: u16 = parts.next()?.parse().ok()?;
    (component == "1" && transport.eq_ignore_ascii_case("udp") && port != 0)
        .then(|| SocketAddr::new(ip.to_canonical(), port))
}

impl Description {
    pub fn read(sdp: &str) -> Result<Self, Error> {
        if sdp.len() > MAX_SDP {
            return Err(Error::Sdp("it is too long"));
        }
        let mut sections = 0;
        let (mut ufrag, mut password, mut print, mut setup, mut mid) =
            (None, None, None, None, None);
        let mut candidates = Vec::new();
        for line in sdp.lines() {
            let line = line.trim_end();
            if let Some(section) = line.strip_prefix("m=") {
                sections += 1;
                if !section.starts_with("application ") {
                    return Err(Error::Sdp("it asks for more than a data channel"));
                }
            }
            let Some(attribute) = line.strip_prefix("a=") else {
                continue;
            };
            let Some((name, value)) = attribute.split_once(':') else {
                continue;
            };
            match name {
                "ice-ufrag" => ufrag = ufrag.or(Some(value)),
                "ice-pwd" => password = password.or(Some(value)),
                "fingerprint" => print = print.or_else(|| fingerprint(value)),
                "setup" => setup = setup.or(Some(value)),
                "mid" => mid = mid.or(Some(value)),
                "candidate" if candidates.len() < MAX_CANDIDATES => {
                    if let Some(addr) = candidate(value)
                        && !candidates.contains(&addr)
                    {
                        candidates.push(addr);
                    }
                }
                _ => {}
            }
        }
        if sections != 1 {
            return Err(Error::Sdp("it isn't for one data channel"));
        }
        let ufrag = ufrag
            .filter(|s| is_ice_text(s, 4..=256))
            .ok_or(Error::Sdp("it has no usable ice-ufrag"))?;
        let password = password
            .filter(|s| is_ice_text(s, 22..=256))
            .ok_or(Error::Sdp("it has no usable ice-pwd"))?;
        let fingerprint = print.ok_or(Error::Sdp("it has no SHA-256 fingerprint"))?;
        let setup = match setup {
            Some("actpass") => Setup::Either,
            Some("active") => Setup::Active,
            Some("passive") => Setup::Passive,
            _ => return Err(Error::Sdp("it doesn't say who opens the connection")),
        };
        let mid = mid.unwrap_or("0");
        if mid.is_empty() || mid.len() > 32 || !mid.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Sdp("its section has no usable name"));
        }
        Ok(Self {
            ufrag: ufrag.to_owned(),
            password: password.to_owned(),
            fingerprint,
            setup,
            mid: mid.to_owned(),
            candidates,
        })
    }

    pub fn write(&self) -> String {
        let mut out = String::with_capacity(1024);
        let session = rand::random::<u64>() >> 1;
        let mid = &self.mid;
        let _ = write!(
            out,
            "v=0\r\no=- {session} 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n\
             a=group:BUNDLE {mid}\r\n\
             m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nc=IN IP4 0.0.0.0\r\n"
        );
        for (n, addr) in self.candidates.iter().enumerate() {
            // A host candidate's priority (RFC 8445, 5.1.2.1), falling so no two are alike.
            let priority = (126_u32 << 24) | ((65_535 - u32::try_from(n).unwrap_or(0)) << 8) | 255;
            let _ = write!(
                out,
                "a=candidate:{} 1 udp {priority} {} {} typ host\r\n",
                n + 1,
                addr.ip(),
                addr.port()
            );
        }
        let _ = write!(
            out,
            "a=end-of-candidates\r\na=ice-ufrag:{}\r\na=ice-pwd:{}\r\na=fingerprint:sha-256 ",
            self.ufrag, self.password
        );
        for (n, byte) in self.fingerprint.iter().enumerate() {
            let _ = write!(out, "{}{byte:02X}", if n == 0 { "" } else { ":" });
        }
        let _ = write!(
            out,
            "\r\na=setup:{}\r\na=mid:{mid}\r\na=sctp-port:5000\r\na=max-message-size:262144\r\n",
            self.setup.name()
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Chromium writes one, with the addresses changed.
    const CHROMIUM: &str = "v=0\r\n\
        o=- 4611731400430051336 2 IN IP4 127.0.0.1\r\n\
        s=-\r\n\
        t=0 0\r\n\
        a=group:BUNDLE 0\r\n\
        a=extmap-allow-mixed\r\n\
        a=msid-semantic: WMS\r\n\
        m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n\
        c=IN IP4 0.0.0.0\r\n\
        a=candidate:1 1 udp 2113937151 6d1ee1a0-94a4-4b6b-8f0e-6a3b8a4f2f0e.local 50000 typ host generation 0 network-cost 999\r\n\
        a=candidate:2 1 udp 1677729535 198.51.100.7 50000 typ srflx raddr 0.0.0.0 rport 0 generation 0\r\n\
        a=candidate:3 1 tcp 1518280447 198.51.100.7 9 typ host tcptype active\r\n\
        a=candidate:2 1 udp 1677729535 198.51.100.7 50000 typ srflx raddr 0.0.0.0 rport 0\r\n\
        a=ice-ufrag:sXbE\r\n\
        a=ice-pwd:ZUwVnFBQiKcUxqk5zXyN1p0v\r\n\
        a=fingerprint:sha-256 00:01:02:03:04:05:06:07:08:09:0A:0B:0C:0D:0E:0F:10:11:12:13:14:15:16:17:18:19:1A:1B:1C:1D:1E:FF\r\n\
        a=setup:actpass\r\n\
        a=mid:0\r\n\
        a=sctp-port:5000\r\n\
        a=max-message-size:262144\r\n";

    #[test]
    fn reads_a_browsers_offer() {
        let d = Description::read(CHROMIUM).unwrap();
        assert_eq!(d.ufrag, "sXbE");
        assert_eq!(d.password, "ZUwVnFBQiKcUxqk5zXyN1p0v");
        assert_eq!(
            (d.fingerprint[1], d.fingerprint[10], d.fingerprint[31]),
            (1, 10, 255)
        );
        assert_eq!(d.setup, Setup::Either);
        assert_eq!(d.candidates, ["198.51.100.7:50000".parse().unwrap()]);
    }

    #[test]
    fn reads_what_it_writes() {
        let mut d = Description::read(CHROMIUM).unwrap();
        d.setup = Setup::Active;
        d.mid = "data".into();
        d.candidates = vec![
            "203.0.113.5:6881".parse().unwrap(),
            "[2001:db8::5]:6881".parse().unwrap(),
        ];
        let text = d.write();
        assert_eq!(Description::read(&text).unwrap(), d);
        assert!(text.contains("a=candidate:1 1 udp 2130706431 203.0.113.5 6881 typ host\r\n"));
        // Every line ends as SDP wants, and none is empty.
        let mut lines: Vec<_> = text.split("\r\n").collect();
        assert_eq!(lines.pop(), Some(""));
        assert!(lines.iter().all(|l| !l.is_empty() && !l.contains('\n')));
    }

    #[test]
    fn writes_no_address_it_wasnt_given() {
        let mut d = Description::read(CHROMIUM).unwrap();
        d.candidates.clear();
        assert!(!d.write().contains("a=candidate"));
    }

    #[test]
    fn refuses_what_isnt_a_data_channel() {
        for (from, to) in [
            ("m=application", "m=video"),
            (
                "a=mid:0",
                "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
            ),
            ("a=ice-ufrag:sXbE", "a=ice-ufrag:s:bE"),
            ("a=ice-pwd:ZUwVnFBQiKcUxqk5zXyN1p0v", "a=ice-pwd:short"),
            ("sha-256", "md5"),
            (":1E:FF", ":1E"),
            ("actpass", "holdconn"),
            ("a=mid:0", "a=mid:0 1"),
        ] {
            assert!(CHROMIUM.contains(from));
            let changed = CHROMIUM.replace(from, to);
            assert!(Description::read(&changed).is_err(), "{to}");
        }
        assert!(Description::read(&CHROMIUM.repeat(20)).is_err());
        assert!(Description::read("").is_err());
    }

    #[test]
    fn takes_only_so_many_addresses() {
        let mut many = CHROMIUM.to_owned();
        for n in 1..200 {
            let _ = write!(
                many,
                "a=candidate:1 1 udp 1 198.51.100.{n} 5000 typ host\r\n"
            );
        }
        let d = Description::read(&many).unwrap();
        assert_eq!(d.candidates.len(), MAX_CANDIDATES);
    }

    proptest::proptest! {
        #[test]
        fn never_panics(cut in 0..CHROMIUM.len(), insert in ".{0,40}") {
            let (a, b) = CHROMIUM.split_at(cut);
            let _ = Description::read(&format!("{a}{insert}{b}"));
        }
    }
}
