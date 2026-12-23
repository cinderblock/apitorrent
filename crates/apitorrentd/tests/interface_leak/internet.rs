//! A small internet: DNS that gives every name one address, and at that address trackers, a
//! web seed, a blocklist, and two peers with every torrent. Each network has a copy with the
//! same addresses.

use std::collections::BTreeSet;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use apitorrent_engine::{AddTorrent, Session, SessionConfig};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_tracker::testing::WebSocketTracker;
use base64::Engine as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, UdpSocket};
use tokio::runtime::Runtime;

use crate::namespace::Namespace;

pub const DNS: &str = "203.0.113.53";
const HOST: Ipv4Addr = Ipv4Addr::new(10, 20, 0, 1);
const HOST6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0xff, 0, 0, 0, 0, 1);
/// The peers' ports. The second takes TCP only.
const PEERS: [u16; 2] = [7001, 7002];
const SIZE: usize = 1_500_000;
pub const I2P_TRACKER: &str = "http://tracker.i2p/announce";

/// Torrents that between them use every kind of tracker.
pub struct Batch {
    pub torrents: Vec<TestTorrent>,
}

pub struct TestTorrent {
    pub name: String,
    data: Arc<Vec<u8>>,
    file: Vec<u8>,
}

impl Batch {
    pub fn new(n: usize) -> Self {
        Self::with(n, None)
    }

    /// The same, for torrents that a tracker on I2P has too.
    pub fn on_i2p(n: usize) -> Self {
        Self::with(n, Some(I2P_TRACKER))
    }

    fn with(n: usize, first: Option<&str>) -> Self {
        // A new name each time, so no answer comes from a cache.
        let trackers = [
            ("http", format!("http://tracker-{n}.test:8001/announce")),
            ("udp", format!("udp://udp-{n}.test:6969/announce")),
            ("http6", format!("http://[{HOST6}]:8001/announce")),
            ("ws", format!("ws://browsers-{n}.test:8004/announce")),
        ];
        let torrents = trackers.map(|(kind, tracker)| {
            let name = format!("{kind}-{n}.bin");
            let seed = match kind {
                "http6" => format!("[{HOST6}]"),
                _ => format!("seed-{n}.test"),
            };
            let mut x = u64::from(
                name.bytes()
                    .fold(7_u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b))),
            );
            let data: Vec<u8> = std::iter::repeat_with(|| {
                x = x
                    .wrapping_mul(0x5851_f42d_4c95_7f2d)
                    .wrapping_add(0x1405_7b7e_f767_814f);
                x.to_be_bytes()[0]
            })
            .take(SIZE)
            .collect();
            let mut file = TorrentBuilder::new(&name, Version::V1)
                .piece_length(64 * 1024)
                .file(FileSource::from_bytes(&[], data.clone()));
            if let Some(first) = first {
                file = file.tracker_tier(vec![first.to_owned()]);
            }
            file = file.tracker_tier(vec![tracker]);
            // Without a web seed, the one with a WebSocket tracker comes over WebRTC or not at all.
            if kind != "ws" {
                file = file.web_seed(format!("http://{seed}:8002/{name}"));
            }
            let file = file.build().unwrap();
            TestTorrent {
                name,
                data: Arc::new(data),
                file,
            }
        });
        Self {
            torrents: torrents.into(),
        }
    }
}

impl TestTorrent {
    pub fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.file)
    }

    pub fn torrent(&self) -> Torrent {
        Torrent::from_bytes(&self.file).unwrap()
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

pub struct Internet {
    /// Runs the servers, in the namespace's threads.
    _runtime: Runtime,
    _peers: Vec<Session>,
    browsers: WebSocketTracker,
    /// How many milliseconds DNS and the UDP tracker take to answer.
    lag: Arc<AtomicU64>,
}

impl Internet {
    pub fn start(ns: &Namespace, dir: &Path, batches: &[Batch]) -> Self {
        for address in [format!("{HOST}/32"), format!("{DNS}/32")] {
            ns.ip(&format!("address add {address} dev lo"));
        }
        ns.ip(&format!("address add {HOST6}/128 dev lo nodad"));
        std::fs::create_dir_all(dir).unwrap();
        let mut torrents = Vec::new();
        let mut files = Vec::new();
        for t in batches.iter().flat_map(|b| &b.torrents) {
            std::fs::write(dir.join(&t.name), &*t.data).unwrap();
            torrents.push(Arc::new(Torrent::from_bytes(&t.file).unwrap()));
            files.push((format!("/{}", t.name), t.data.clone()));
        }
        let dir = dir.to_owned();
        let lag = Arc::new(AtomicU64::new(0));
        ns.run(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            let (peers, browsers) = runtime.block_on(async {
                let files = Arc::new(files);
                for host in [IpAddr::V4(HOST), IpAddr::V6(HOST6)] {
                    for port in [8001, 8002, 8003] {
                        let listener = TcpListener::bind((host, port)).await.unwrap();
                        tokio::spawn(web(listener, files.clone()));
                    }
                }
                let udp = UdpSocket::bind((HOST, 6969)).await.unwrap();
                tokio::spawn(udp_tracker(udp, lag.clone()));
                let stun = UdpSocket::bind((HOST, 3478)).await.unwrap();
                tokio::spawn(stun_server(stun));
                let browsers = WebSocketTracker::on((HOST, 8004).into()).await.unwrap();
                let dns = UdpSocket::bind((DNS, 53)).await.unwrap();
                tokio::spawn(name_server(dns, lag.clone()));
                let mut peers = Vec::new();
                for port in PEERS {
                    peers.push(peer(port, &dir, &torrents).await);
                }
                (peers, browsers)
            });
            Self {
                _runtime: runtime,
                _peers: peers,
                browsers,
                lag,
            }
        })
    }

    /// Have DNS and the UDP tracker take this long to answer.
    pub fn answer_after(&self, lag: Duration) {
        let lag = u64::try_from(lag.as_millis()).unwrap();
        self.lag.store(lag, Ordering::Relaxed);
    }

    /// The addresses at which peers on WebRTC said they are, but for the internet's own peers.
    pub fn named(&self) -> BTreeSet<String> {
        let messages = self.browsers.log();
        let offers = messages
            .iter()
            .flat_map(|m| m["offers"].as_array().into_iter().flatten())
            .map(|o| &o["offer"]["sdp"]);
        let answers = messages.iter().map(|m| &m["answer"]["sdp"]);
        offers
            .chain(answers)
            .filter_map(|sdp| sdp.as_str())
            .flat_map(str::lines)
            .filter_map(|l| l.strip_prefix("a=candidate:")?.split(' ').nth(4))
            .filter(|a| *a != HOST.to_string())
            .map(str::to_owned)
            .collect()
    }
}

/// A peer that has every torrent.
async fn peer(port: u16, dir: &Path, torrents: &[Arc<Torrent>]) -> Session {
    let session = Session::start(SessionConfig {
        listen: vec![
            SocketAddr::new(HOST.into(), port),
            SocketAddr::new(HOST6.into(), port),
        ],
        utp: port == PEERS[0],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    for t in torrents {
        let handle = session
            .add_torrent(AddTorrent::new(t.clone(), dir.to_owned()))
            .unwrap();
        handle.wait_finished().await;
        // The other trackers hand out these peers without hearing from them. This one passes on
        // what its peers say, so they have to be there. No name resolves in here.
        let on_websocket = |url: &String| url.starts_with("ws://");
        if t.trackers.iter().flatten().any(on_websocket) {
            let tracker = format!("ws://{HOST}:8004/announce");
            handle.set_trackers(0, vec![vec![tracker]]).await;
        }
    }
    session
}

/// The HTTP tracker, the web seed, and the blocklist: what a path isn't told apart by port.
async fn web(listener: TcpListener, files: Arc<Vec<(String, Arc<Vec<u8>>)>>) {
    while let Ok((mut stream, _)) = listener.accept().await {
        let files = files.clone();
        tokio::spawn(async move {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                match stream.read_buf(&mut request).await {
                    Ok(n) if n > 0 => {}
                    _ => return,
                }
            }
            let request = String::from_utf8_lossy(&request).to_lowercase();
            let path = request.split(' ').nth(1).unwrap_or_default();
            let (head, body) = answer(path, &request, &files);
            let head = format!(
                "HTTP/1.1 {head}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        });
    }
}

fn answer(path: &str, request: &str, files: &[(String, Arc<Vec<u8>>)]) -> (String, Vec<u8>) {
    if path.starts_with("/announce") {
        let mut body = b"d8:intervali1800e5:peers12:".to_vec();
        for port in PEERS {
            body.extend(HOST.octets());
            body.extend(port.to_be_bytes());
        }
        body.extend(b"6:peers636:");
        for port in PEERS {
            body.extend(HOST6.octets());
            body.extend(port.to_be_bytes());
        }
        body.push(b'e');
        return ("200 OK".into(), body);
    }
    if path == "/list" {
        return ("200 OK".into(), b"198.18.0.0/15\n".to_vec());
    }
    let Some((_, data)) = files.iter().find(|(p, _)| p == path) else {
        return ("404 Not Found".into(), Vec::new());
    };
    let range = request
        .split_once("range: bytes=")
        .and_then(|(_, r)| r.split_once("\r\n"))
        .and_then(|(r, _)| r.split_once('-'));
    let Some((from, to)) = range else {
        return ("200 OK".into(), data.to_vec());
    };
    let from: usize = from.parse().unwrap();
    let to = to
        .parse()
        .map_or(data.len(), |t: usize| data.len().min(t + 1));
    let head = format!(
        "206 Partial Content\r\ncontent-range: bytes {from}-{}/{}",
        to - 1,
        data.len()
    );
    (head, data[from..to].to_vec())
}

/// BEP 15, with the same two peers for everyone.
async fn udp_tracker(socket: UdpSocket, lag: Arc<AtomicU64>) {
    let socket = Arc::new(socket);
    let mut buf = [0; 2048];
    while let Ok((n, from)) = socket.recv_from(&mut buf).await {
        if n < 16 {
            continue;
        }
        let (action, transaction) = (&buf[8..12], &buf[12..16]);
        let mut reply = [action, transaction].concat();
        if action == [0, 0, 0, 0] {
            reply.extend([1; 8]);
        } else {
            // The interval, and the numbers of leechers and seeders.
            reply.extend([0, 0, 7, 8, 0, 0, 0, 0, 0, 0, 0, 2]);
            for port in PEERS {
                reply.extend(HOST.octets());
                reply.extend(port.to_be_bytes());
            }
        }
        send_after(&lag, &socket, reply, from);
    }
}

fn send_after(lag: &AtomicU64, socket: &Arc<UdpSocket>, reply: Vec<u8>, to: SocketAddr) {
    let (wait, socket) = (lag.load(Ordering::Relaxed), socket.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        let _ = socket.send_to(&reply, to).await;
    });
}

/// Tells whoever asks where they are, as RFC 8489 has it.
async fn stun_server(socket: UdpSocket) {
    let mut buf = [0; 2048];
    while let Ok((n, SocketAddr::V4(from))) = socket.recv_from(&mut buf).await {
        if n < 20 {
            continue;
        }
        let key = &buf[4..8];
        let mut reply = [&[1, 1, 0, 12], &buf[4..20], &[0, 0x20, 0, 8, 0, 1]].concat();
        reply.extend(
            from.port()
                .to_be_bytes()
                .iter()
                .zip(key)
                .map(|(a, k)| a ^ k),
        );
        reply.extend(from.ip().octets().iter().zip(key).map(|(a, k)| a ^ k));
        let _ = socket.send_to(&reply, from).await;
    }
}

/// Every name is at the same two addresses, except that the test's own names (`.test`) have
/// only the IPv4 one, so it is certain which is used.
async fn name_server(socket: UdpSocket, lag: Arc<AtomicU64>) {
    let socket = Arc::new(socket);
    let mut buf = [0; 2048];
    while let Ok((n, from)) = socket.recv_from(&mut buf).await {
        let query = &buf[..n];
        // The question: a name of counted labels, then its type and class.
        let mut end = 12;
        while end < n && query[end] != 0 {
            end += usize::from(query[end]) + 1;
        }
        end += 5;
        if end > n {
            continue;
        }
        let address: Vec<u8> = match query[end - 3] {
            1 => HOST.octets().into(),
            28 if !query[12..end].ends_with(b"\x04test\0\0\x1c\0\x01") => HOST6.octets().into(),
            _ => Vec::new(),
        };
        let count = u8::from(!address.is_empty());
        let mut reply = query[..2].to_vec();
        reply.extend([0x81, 0x80, 0, 1, 0, count, 0, 0, 0, 0]);
        reply.extend(&query[12..end]);
        if count == 1 {
            // The same name, type and class; a minute; the address.
            reply.extend([0xc0, 12]);
            reply.extend(&query[end - 4..end]);
            reply.extend([0, 0, 0, 60, 0]);
            reply.push(u8::try_from(address.len()).unwrap());
            reply.extend(address);
        }
        send_after(&lag, &socket, reply, from);
    }
}

/// Send an HTTP request and read the answer to its end.
pub fn exchange(to: &str, request: &str) -> String {
    let timeout = Duration::from_secs(20);
    let mut stream =
        std::net::TcpStream::connect_timeout(&to.parse().unwrap(), timeout).expect("the web UI");
    stream.set_read_timeout(Some(timeout)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    String::from_utf8(answer).unwrap()
}
