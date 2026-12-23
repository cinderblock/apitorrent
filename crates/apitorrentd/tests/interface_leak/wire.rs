//! What the daemon's machine sends on one of its networks, read off the wire at the other end.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};

use crate::namespace::Namespace;

/// Every kind of packet, named by the ports of the internet built in `internet.rs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Dns,
    HttpTracker,
    UdpTracker,
    WsTracker,
    WebSeed,
    Blocklist,
    PeerTcp,
    PeerUtp,
    PeerWebRtc,
    Stun,
    Dht,
    Lsd,
    NatPmp,
    /// UPnP looking for a router.
    Ssdp,
    /// Joining a multicast group.
    Igmp,
    /// To the I2P router's port for programs, wherever it is.
    I2pRouter,
    Proxy,
    Other,
}

struct Seen {
    kind: Kind,
    version: u8,
    what: String,
    /// The name asked for, of a DNS query.
    name: Option<String>,
    /// The TCP ports, the lower first: which connection it belongs to.
    connection: Option<(u16, u16)>,
    /// What a DHT or local discovery packet says, which can be about any torrent.
    said: Vec<u8>,
}

/// Every TCP packet of the torrent traffic, on either network and in either direction, by
/// connection. A packet that leaked is explained by what came before it.
static CONNECTIONS: Mutex<BTreeMap<(u16, u16), Vec<String>>> = Mutex::new(BTreeMap::new());

pub struct Capture {
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
}

impl Capture {
    /// Capture in `ns`, the far end of `network`, what comes from the interface with the
    /// address `mac`.
    pub fn start(network: &'static str, ns: &Namespace, mac: &str) -> Self {
        let from: Vec<u8> = mac
            .split(':')
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen_too, stop_too) = (seen.clone(), stop.clone());
        let mut socket = ns.run(|| {
            const EVERY_PROTOCOL: u16 = 3;
            let protocol = Protocol::from(i32::from(EVERY_PROTOCOL.to_be()));
            let s = Socket::new(Domain::PACKET, Type::RAW, Some(protocol)).unwrap();
            s.set_recv_buffer_size(16 << 20).unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s
        });
        std::thread::spawn(move || {
            let mut frame = vec![0; 1 << 17];
            while !stop_too.load(Ordering::Relaxed) {
                let Ok(n) = socket.read(&mut frame) else {
                    continue;
                };
                let frame = &frame[..n];
                remember(network, frame);
                if frame.len() > 14
                    && frame[6..12] == from
                    && let Some(s) = classify(frame)
                {
                    seen_too.lock().unwrap().push(s);
                }
            }
        });
        Self { seen, stop }
    }

    pub fn forget(&self) {
        self.seen.lock().unwrap().clear();
    }

    fn kinds(&self) -> BTreeSet<(Kind, u8)> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|s| (s.kind, s.version)).collect()
    }

    /// Wait until each of `kinds` was seen.
    pub fn wait_for(&self, kinds: &[(Kind, u8)]) {
        let end = std::time::Instant::now() + Duration::from_secs(90);
        loop {
            let have = self.kinds();
            let missing: BTreeSet<_> = kinds
                .iter()
                .filter(|k| !have.contains(k))
                .copied()
                .collect();
            if missing.is_empty() {
                return;
            }
            assert!(
                std::time::Instant::now() < end,
                "never seen: {}\nseen: {}",
                crate::names(&missing),
                crate::names(&have)
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Wait until DNS is asked for a name of this batch.
    pub fn wait_for_question(&self, batch: usize) {
        crate::until(&format!("a question about batch {batch}"), || {
            !self.asked_about(&format!("-{batch}.test")).is_empty()
        });
    }

    /// None of `kinds` was seen since the last [`forget`](Self::forget), nor a query for a
    /// name of the batch `batch`.
    pub fn assert_none(&self, kinds: &[Kind], batch: usize, when: &str) {
        // What was sent just now is still being read.
        std::thread::sleep(Duration::from_millis(300));
        let seen = self.seen.lock().unwrap();
        let of_batch = format!("-{batch}.test");
        let wrong: Vec<&str> = seen
            .iter()
            .filter(|s| {
                let asked = s.name.as_ref().is_some_and(|n| n.ends_with(&of_batch));
                kinds.contains(&s.kind) || asked
            })
            .map(|s| s.what.as_str())
            .collect();
        assert!(
            wrong.is_empty(),
            "{when}: {} packets went the wrong way, starting with\n{}",
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
    }

    /// What the DHT and local discovery were told about the torrent with this info-hash since
    /// the last [`forget`](Self::forget).
    pub fn told_of(&self, hash: &[u8]) -> Vec<String> {
        std::thread::sleep(Duration::from_millis(300));
        let hex = hash
            .iter()
            .fold(String::new(), |hex, b| format!("{hex}{b:02x}"));
        let about = |said: &[u8]| {
            said.windows(hash.len()).any(|w| w == hash)
                || String::from_utf8_lossy(said).to_lowercase().contains(&hex)
        };
        let seen = self.seen.lock().unwrap();
        let of_it = seen.iter().filter(|s| about(&s.said));
        of_it.map(|s| s.what.clone()).collect()
    }

    /// The names ending in this that DNS was asked for since the last [`forget`](Self::forget).
    pub fn asked_about(&self, ending: &str) -> BTreeSet<String> {
        let seen = self.seen.lock().unwrap();
        let names = seen.iter().filter_map(|s| s.name.as_ref());
        names.filter(|n| n.ends_with(ending)).cloned().collect()
    }

    /// Nothing was seen since the last [`forget`](Self::forget).
    pub fn assert_quiet(&self, when: &str) {
        // What was sent just now is still being read.
        std::thread::sleep(Duration::from_millis(300));
        let seen = self.seen.lock().unwrap();
        let first: Vec<&str> = seen.iter().take(20).map(|s| s.what.as_str()).collect();
        let mut connections: Vec<_> = seen.iter().filter_map(|s| s.connection).collect();
        connections.dedup();
        connections.truncate(5);
        let all = CONNECTIONS.lock().unwrap();
        let history: Vec<String> = connections
            .iter()
            .filter_map(|c| all.get(c))
            .map(|lines| lines[lines.len().saturating_sub(60)..].join("\n"))
            .collect();
        // Other tests share it, and mustn't fail with this one.
        drop(all);
        assert!(
            seen.is_empty(),
            "{when}: {} packets leaked, starting with\n{}\ntheir connections:\n{}",
            seen.len(),
            first.join("\n"),
            history.join("\n--\n")
        );
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Keep a line about a TCP packet, for [`CONNECTIONS`].
fn remember(network: &str, frame: &[u8]) {
    let Some(packet) = frame.get(14..) else {
        return;
    };
    let payload = match [frame[12], frame[13]] {
        [0x08, 0x00] if packet[9] == 6 => &packet[usize::from(packet[0] & 0xf) * 4..],
        [0x86, 0xdd] if packet[6] == 6 => &packet[40..],
        _ => return,
    };
    let port = |at: usize| u16::from_be_bytes([payload[at], payload[at + 1]]);
    let number = |at: usize| u32::from_be_bytes(payload[at..at + 4].try_into().unwrap());
    let (from, to) = (port(0), port(2));
    if from == 8742 || to == 8742 {
        return;
    }
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros()
        % 3_600_000_000;
    let line = format!(
        "{:02}:{:02}.{:06} {network} IPv{} {from} to {to}, flags {:#04x}, seq {}, ack {}, frame of {}",
        time / 60_000_000,
        time / 1_000_000 % 60,
        time % 1_000_000,
        packet[0] >> 4,
        payload[13],
        number(4),
        number(8),
        frame.len(),
    );
    let mut all = CONNECTIONS.lock().unwrap();
    let lines = all.entry((from.min(to), from.max(to))).or_default();
    // Downloads are long; their beginnings tell nothing.
    if lines.len() >= 400 {
        lines.drain(..200);
    }
    lines.push(line);
}

/// What a frame is, or `None` for what isn't the daemon's doing (the system finding its
/// neighbours) or is meant to be there (the web UI).
fn classify(frame: &[u8]) -> Option<Seen> {
    let packet = &frame[14..];
    let (version, protocol, from, to, payload) = match [frame[12], frame[13]] {
        // ARP.
        [0x08, 0x06] => return None,
        [0x08, 0x00] => {
            let header = usize::from(packet[0] & 0xf) * 4;
            let address = |at: usize| {
                let a: [u8; 4] = packet[at..at + 4].try_into().unwrap();
                IpAddr::V4(Ipv4Addr::from(a))
            };
            (4, packet[9], address(12), address(16), &packet[header..])
        }
        [0x86, 0xdd] => {
            let address = |at: usize| {
                let a: [u8; 16] = packet[at..at + 16].try_into().unwrap();
                IpAddr::V6(Ipv6Addr::from(a))
            };
            (6, packet[6], address(8), address(24), &packet[40..])
        }
        other => {
            return Some(Seen {
                kind: Kind::Other,
                version: 0,
                name: None,
                connection: None,
                said: Vec::new(),
                what: format!("a frame of type {other:02x?}"),
            });
        }
    };
    let port = |at: usize| u16::from_be_bytes([payload[at], payload[at + 1]]);
    let kind = match protocol {
        // The system's multicast listener reports (after a hop-by-hop header), and its
        // neighbour discovery.
        0 if version == 6 => return None,
        58 if payload[0] >= 130 => return None,
        _ if refusal(packet, protocol, payload) => return None,
        6 if port(0) == 8742 => return None,
        6 => match port(2) {
            53 => Kind::Dns,
            8001 => Kind::HttpTracker,
            8002 => Kind::WebSeed,
            8003 => Kind::Blocklist,
            8004 => Kind::WsTracker,
            7001 | 7002 => Kind::PeerTcp,
            7656 => Kind::I2pRouter,
            1080 => Kind::Proxy,
            _ => Kind::Other,
        },
        17 => match port(2) {
            53 => Kind::Dns,
            6969 => Kind::UdpTracker,
            7001 | 7002 if is_webrtc(&payload[8..]) => Kind::PeerWebRtc,
            7001 | 7002 => Kind::PeerUtp,
            3478 => Kind::Stun,
            6881 => Kind::Dht,
            6771 => Kind::Lsd,
            5351 => Kind::NatPmp,
            1900 => Kind::Ssdp,
            _ => Kind::Other,
        },
        2 => Kind::Igmp,
        _ => Kind::Other,
    };
    let name = (kind == Kind::Dns && protocol == 17).then(|| asked_for(&payload[8..]));
    let said = match kind {
        Kind::Dht | Kind::Lsd => payload[8..].to_vec(),
        _ => Vec::new(),
    };
    let detail = match protocol {
        6 => format!(
            "port {} to {}, flags {:#04x}, {} bytes",
            port(0),
            port(2),
            payload[13],
            payload.len() - usize::from(payload[12] >> 4) * 4
        ),
        17 => format!(
            "port {} to {} {}",
            port(0),
            port(2),
            name.as_deref().unwrap_or_default()
        ),
        _ => format!("{:02x?}", &payload[..payload.len().min(48)]),
    };
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        % 3_600_000;
    Some(Seen {
        kind,
        version,
        name,
        said,
        connection: (protocol == 6).then(|| (port(0).min(port(2)), port(0).max(port(2)))),
        what: format!(
            "{:02}:{:06.3} {kind:?}: protocol {protocol}, {from} to {to}, {detail}",
            time / 60_000,
            f64::from(u32::try_from(time % 60_000).unwrap()) / 1000.0
        ),
    })
}

/// Whether a datagram is one of WebRTC's: STUN, by its magic cookie, or DTLS.
fn is_webrtc(datagram: &[u8]) -> bool {
    datagram.get(4..8) == Some(&[0x21, 0x12, 0xa4, 0x42]) || matches!(datagram, [20..=26, 0xfe, ..])
}

/// The name in a DNS query.
fn asked_for(query: &[u8]) -> String {
    let mut labels = Vec::new();
    let mut rest = query.get(12..).unwrap_or_default();
    while let [n, after @ ..] = rest
        && *n != 0
        && let Some((label, after)) = after.split_at_checked(usize::from(*n))
    {
        labels.push(String::from_utf8_lossy(label).into_owned());
        rest = after;
    }
    labels.join(".")
}

/// Whether the system is turning away what came in to the machine's ordinary address: a peer
/// that learned it before, say. It takes no program to send one, and it tells nothing but
/// that the port is closed. One about a packet to the VPN's address would tell more, so that
/// isn't let through.
fn refusal(packet: &[u8], protocol: u8, payload: &[u8]) -> bool {
    const RESET: u8 = 4;
    const OWN6: &[u8] = &[0x20, 1, 0x0d, 0xb8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2];
    let own4 = crate::HOME.parse::<Ipv4Addr>().unwrap().octets();
    // Where a packet's source and destination are, and what the source must be.
    let (from, to, own) = if packet[0] >> 4 == 4 {
        (12, 16, own4.as_slice())
    } else {
        (8, 24, OWN6)
    };
    if packet.get(from..from + own.len()) != Some(own) {
        return false;
    }
    match protocol {
        6 => payload[13] & RESET != 0,
        // "Unreachable", which quotes the packet it answers.
        1 | 58 if payload[0] == if protocol == 1 { 3 } else { 1 } => {
            payload.get(8 + to..8 + to + own.len()) == Some(own)
        }
        _ => false,
    }
}
