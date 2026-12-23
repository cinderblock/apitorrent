//! SSDP: how players find the server. They ask a multicast group, or listen to what it is told.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, SystemTime};

use crate::{CONNECTION_MANAGER, CONTENT_DIRECTORY, DEVICE, SERVER};

pub const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
pub const PORT: u16 = 1900;
/// How long an announcement holds. They are repeated well before.
pub const MAX_AGE: Duration = Duration::from_mins(30);
/// A larger datagram isn't a search.
pub const MAX_DATAGRAM: usize = 2048;
/// The longest an answer waits, whatever a search says.
const MAX_WAIT: u8 = 5;

const ROOT: &str = "upnp:rootdevice";

/// A search a player sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    /// What it looks for (`ST`).
    pub target: String,
    /// It wants answers spread over this many seconds (`MX`).
    pub within: u8,
}

impl Search {
    pub fn parse(datagram: &[u8]) -> Option<Self> {
        if datagram.len() > MAX_DATAGRAM {
            return None;
        }
        let text = std::str::from_utf8(datagram).ok()?;
        let mut lines = text.lines();
        let mut first = lines.next()?.split_ascii_whitespace();
        if first.next()? != "M-SEARCH" || first.next()? != "*" {
            return None;
        }
        let (mut target, mut within, mut discover) = (None, 1, false);
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "st" => target = Some(value.to_owned()),
                // Too large for a byte is as good as the longest.
                "mx" => within = value.parse::<u8>().unwrap_or(MAX_WAIT).min(MAX_WAIT),
                "man" => discover = value.trim_matches('"') == "ssdp:discover",
                _ => {}
            }
        }
        Some(Self {
            target: target.filter(|_| discover)?,
            within,
        })
    }
}

/// The server, as it announces itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// Its UUID, without the `uuid:`.
    pub id: String,
    /// Where its description is.
    pub location: String,
}

impl Server {
    /// Everything it is: the target it answers to, and the name it has as that.
    fn all(&self) -> Vec<(String, String)> {
        let id = format!("uuid:{}", self.id);
        let mut all = vec![(id.clone(), id.clone())];
        for t in [ROOT, DEVICE, CONTENT_DIRECTORY, CONNECTION_MANAGER] {
            all.push((t.to_owned(), format!("{id}::{t}")));
        }
        all
    }

    /// The answers to a search; none when it is for something else.
    pub fn answers(&self, search: &Search, now: SystemTime) -> Vec<String> {
        let date = http_date(now);
        self.all()
            .into_iter()
            .filter(|(target, _)| search.target == "ssdp:all" || search.target == *target)
            .map(|(target, name)| {
                format!(
                    "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={}\r\nDATE: {date}\r\nEXT:\r\n\
                     LOCATION: {}\r\nSERVER: {SERVER}\r\nST: {target}\r\nUSN: {name}\r\n\
                     CONTENT-LENGTH: 0\r\n\r\n",
                    MAX_AGE.as_secs(),
                    self.location,
                )
            })
            .collect()
    }

    /// What the group is told while the server is there.
    pub fn alive(&self) -> Vec<String> {
        let more = format!(
            "CACHE-CONTROL: max-age={}\r\nLOCATION: {}\r\nSERVER: {SERVER}\r\n",
            MAX_AGE.as_secs(),
            self.location
        );
        self.notices("ssdp:alive", &more)
    }

    /// What it is told when the server goes.
    pub fn goodbye(&self) -> Vec<String> {
        self.notices("ssdp:byebye", "")
    }

    fn notices(&self, what: &str, more: &str) -> Vec<String> {
        let host = SocketAddrV4::new(GROUP, PORT);
        self.all()
            .into_iter()
            .map(|(target, name)| {
                format!(
                    "NOTIFY * HTTP/1.1\r\nHOST: {host}\r\n{more}NT: {target}\r\nNTS: {what}\r\n\
                     USN: {name}\r\n\r\n"
                )
            })
            .collect()
    }
}

/// `Wed, 23 Dec 2026 08:10:23 GMT`.
fn http_date(at: SystemTime) -> String {
    jiff::Timestamp::try_from(at)
        .map(|t| t.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(st: &str) -> Search {
        let text = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\n\
             MX: 3\r\nST: {st}\r\n\r\n"
        );
        Search::parse(text.as_bytes()).unwrap()
    }

    fn server() -> Server {
        Server {
            id: "1234".into(),
            location: "http://192.168.1.2:8743/device.xml".into(),
        }
    }

    #[test]
    fn answers_to_searches() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_013_423);
        let answers = |st: &str| server().answers(&search(st), at);
        assert_eq!(answers("ssdp:all").len(), 5);
        let router = "urn:schemas-upnp-org:device:InternetGatewayDevice:1";
        assert_eq!(answers(router).len(), 0);
        let one = answers(DEVICE);
        assert_eq!(one.len(), 1);
        assert!(one[0].contains(&format!("\r\nST: {DEVICE}\r\n")));
        assert!(one[0].contains(&format!("\r\nUSN: uuid:1234::{DEVICE}\r\n")));
        assert!(one[0].contains("\r\nLOCATION: http://192.168.1.2:8743/device.xml\r\n"));
        assert!(one[0].contains("\r\nDATE: Wed, 23 Dec 2026 "), "{}", one[0]);
        assert!(one[0].ends_with("\r\n\r\n"));
    }

    #[test]
    fn announcements() {
        let alive = server().alive();
        assert_eq!(alive.len(), 5);
        assert!(alive[0].starts_with("NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n"));
        assert!(alive[1].contains("\r\nNT: upnp:rootdevice\r\nNTS: ssdp:alive\r\n"));
        assert!(server().goodbye()[0].contains("NTS: ssdp:byebye"));
    }

    #[test]
    fn what_isnt_a_search() {
        for bad in [
            &b"NOTIFY * HTTP/1.1\r\nNT: x\r\n\r\n"[..],
            b"M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\n\r\n",
            b"M-SEARCH * HTTP/1.1\r\nMAN: \"ssdp:discover\"\r\n\r\n",
            b"",
            &[0xff; 100],
            &[b'a'; 5000],
        ] {
            assert_eq!(Search::parse(bad), None);
        }
    }
}
