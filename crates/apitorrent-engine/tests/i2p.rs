//! Torrents over I2P, through a stand-in for a router, with an ordinary network beside it that
//! writes down whatever reaches it: nothing about a torrent that is only on I2P may.

use std::collections::BTreeSet;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_engine::limits::TorrentLimits;
use apitorrent_engine::lsd::LsdConfig;
use apitorrent_engine::netif::{Binding, Net};
use apitorrent_engine::{
    AddTorrent, ByHand, EntryParams, I2pAddress, I2pConfig, I2pKeys, I2pState, I2pTunnels,
    NetworkMember, NetworkSet, Networks, PeerAddr, PeerInfo, Proxy, ProxyKind, Reached, Session,
    SessionConfig, TorrentHandle, TorrentState, Transport, Via, Way,
};
use apitorrent_i2p::testing::{TestRouter, TestTracker};
use apitorrent_i2p::{DestHash, sam};
use apitorrent_metainfo::{FileSource, Magnet, Sha1Hash, Torrent, TorrentBuilder, Version};
use apitorrent_proxy::testing::TestProxy;
use apitorrent_wire::extended::{ExtensionHandshake, I2pPexMessage, PexFlags, PexMessage, names};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

const PATIENCE: Duration = Duration::from_secs(30);
/// How long to watch for something that must not happen.
const QUIET: Duration = Duration::from_secs(3);

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !ok() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ----- the ordinary network ---------------------------------------------------------------------

/// What reached something, and which.
type Heard = (&'static str, Vec<u8>);

/// Trackers, a web seed, a DHT node, a local discovery group, and a peer, which all write down
/// what they hear.
struct Ordinary {
    heard: Arc<Mutex<Vec<Heard>>>,
    http: SocketAddr,
    udp: SocketAddr,
    websocket: SocketAddr,
    dht: SocketAddr,
    lsd: SocketAddr,
    /// Whoever connects to it is written down, and so is what they say.
    peer: SocketAddr,
}

impl Ordinary {
    async fn start() -> Self {
        let tcp = async || TcpListener::bind("127.0.0.1:0").await.unwrap();
        let udp = async || UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (http, peer) = (tcp().await, tcp().await);
        let websocket = tcp().await;
        let (tracker, lsd) = (udp().await, udp().await);
        let (dht, node) = (udp().await, udp().await);
        let out = Self {
            heard: Arc::default(),
            http: http.local_addr().unwrap(),
            udp: tracker.local_addr().unwrap(),
            websocket: websocket.local_addr().unwrap(),
            dht: dht.local_addr().unwrap(),
            lsd: lsd.local_addr().unwrap(),
            peer: peer.local_addr().unwrap(),
        };
        let SocketAddr::V4(at) = out.peer else {
            unreachable!()
        };
        let mut body = b"d8:intervali1800e5:peers6:".to_vec();
        body.extend_from_slice(&at.ip().octets());
        body.extend_from_slice(&at.port().to_be_bytes());
        body.push(b'e');
        let kind = |request: &[u8]| {
            if request.starts_with(b"GET /announce") {
                "tracker"
            } else {
                "web seed"
            }
        };
        out.listen(http, kind, body);
        out.listen(peer, |_| "peer", Vec::new());
        out.listen(websocket, |_| "websocket tracker", Vec::new());
        out.receive("udp tracker", tracker, |_| None);
        // Whoever we get in by isn't asked for peers, only those it names.
        let SocketAddr::V4(at) = node.local_addr().unwrap() else {
            unreachable!()
        };
        let mut found = b"5:nodes26:mnopqrstuvwxyz123456".to_vec();
        found.extend_from_slice(&at.ip().octets());
        found.extend_from_slice(&at.port().to_be_bytes());
        out.receive("dht", dht, dht_node("abcdefghij0123456789", found));
        out.receive("dht", node, dht_node("mnopqrstuvwxyz123456", Vec::new()));
        out.receive("local discovery", lsd, |_| None);
        out
    }

    /// `answer` is the tracker's.
    fn listen(&self, listener: TcpListener, kind: fn(&[u8]) -> &'static str, answer: Vec<u8>) {
        let heard = self.heard.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (heard, body) = (heard.clone(), answer.clone());
                tokio::spawn(async move {
                    let mut request = vec![0; 4096];
                    let n = stream.read(&mut request).await.unwrap_or(0);
                    request.truncate(n);
                    let kind = kind(&request);
                    heard.lock().unwrap().push((kind, request));
                    if kind == "tracker" {
                        let head =
                            format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len());
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                    }
                });
            }
        });
    }

    fn receive(
        &self,
        kind: &'static str,
        socket: UdpSocket,
        answer: impl Fn(&[u8]) -> Option<Vec<u8>> + Send + 'static,
    ) {
        let heard = self.heard.clone();
        tokio::spawn(async move {
            let mut buf = vec![0; 2048];
            while let Ok((n, from)) = socket.recv_from(&mut buf).await {
                heard.lock().unwrap().push((kind, buf[..n].to_vec()));
                if let Some(answer) = answer(&buf[..n]) {
                    let _ = socket.send_to(&answer, from).await;
                }
            }
        });
    }

    fn trackers(&self) -> [String; 3] {
        [
            format!("http://{}/announce", self.http),
            format!("udp://{}/announce", self.udp),
            format!("ws://{}/", self.websocket),
        ]
    }

    /// Who heard of the torrent, and who heard anything of a kind that only comes about through
    /// a torrent.
    fn heard_of(&self, torrent: &Torrent) -> BTreeSet<&'static str> {
        let hash = torrent.info.info_hashes().primary_short();
        let hex = hash.to_string();
        let heard = self.heard.lock().unwrap();
        let of_it = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(bytes).to_lowercase();
            bytes.windows(20).any(|w| w == hash.as_bytes())
                || unescape(bytes).windows(20).any(|w| w == hash.as_bytes())
                || text.contains(&hex)
                || text.contains(&torrent.info.name)
        };
        heard
            .iter()
            .filter(|(kind, said)| {
                matches!(*kind, "udp tracker" | "websocket tracker" | "peer") || of_it(said)
            })
            .map(|(kind, _)| *kind)
            .collect()
    }
}

/// Answers a DHT query with this node's ID, and what it found.
fn dht_node(id: &'static str, found: Vec<u8>) -> impl Fn(&[u8]) -> Option<Vec<u8>> {
    move |query| {
        let at = query.windows(3).position(|w| w == b"1:t")? + 3;
        let len = usize::from(query.get(at)?.checked_sub(b'0')?);
        let transaction = query.get(at..at + 2 + len)?;
        let mut answer = format!("d1:rd2:id20:{id}").into_bytes();
        answer.extend_from_slice(&found);
        answer.extend_from_slice(b"e1:t");
        answer.extend_from_slice(transaction);
        answer.extend_from_slice(b"1:y1:re");
        Some(answer)
    }
}

fn unescape(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some((&b, after)) = rest.split_first() {
        let code = after.get(..2).and_then(|h| std::str::from_utf8(h).ok());
        let code = code.and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(code) = code.filter(|_| b == b'%') {
            out.push(code);
            rest = &after[2..];
        } else {
            out.push(b);
            rest = after;
        }
    }
    out
}

// ----- I2P --------------------------------------------------------------------------------------

const TRACKER: &str = "http://tracker.i2p/announce";

/// Keys kept for the next session.
#[derive(Debug, Default)]
struct Kept(Mutex<Vec<(I2pAddress, String)>>);

impl I2pKeys for Kept {
    fn load(&self, of: I2pAddress) -> io::Result<Option<String>> {
        let kept = self.0.lock().unwrap();
        let found = kept.iter().find(|(which, _)| *which == of);
        Ok(found.map(|(_, keys)| keys.clone()))
    }

    fn save(&self, of: I2pAddress, keys: &str) -> io::Result<()> {
        self.0.lock().unwrap().push((of, keys.to_owned()));
        Ok(())
    }
}

fn i2p(router: &TestRouter) -> I2pConfig {
    I2pConfig {
        router: router.router(),
        tunnels: I2pTunnels::default(),
        way: Way::default(),
        proxy: None,
    }
}

/// A session that would use everything the ordinary network has.
async fn session(world: &Ordinary, router: &TestRouter) -> Session {
    session_with(world, router, Arc::new(Kept::default())).await
}

async fn session_with(world: &Ordinary, router: &TestRouter, keys: Arc<dyn I2pKeys>) -> Session {
    Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        lsd: Some(LsdConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            target: world.lsd,
            group: None,
        }),
        dht: Some(apitorrent_dht::DhtConfig {
            bind_v4: Some("127.0.0.1:0".parse().unwrap()),
            bind_v6: None,
            bootstrap: vec![world.dht.to_string()],
            ..apitorrent_dht::DhtConfig::default()
        }),
        pex_interval: Duration::from_secs(1),
        i2p: Some(i2p(router)),
        i2p_keys: keys,
        ..SessionConfig::default()
    })
    .await
    .unwrap()
}

struct Sample {
    torrent: Arc<Torrent>,
    data: Vec<u8>,
}

/// A torrent that lists everything there is to use: trackers and a web seed on the ordinary
/// network, and a tracker on I2P.
fn sample(world: &Ordinary, name: &str, trackers: &[&str]) -> Sample {
    let data: Vec<u8> = (0..400_000u32)
        .map(|i| u8::try_from((i * 7 + i / 255) % 251).unwrap())
        .collect();
    let mut b = TorrentBuilder::new(name, Version::V1)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&[], data.clone()))
        .web_seed(format!("http://{}/{name}", world.http));
    for t in trackers
        .iter()
        .map(|t| (*t).to_owned())
        .chain(world.trackers())
    {
        b = b.tracker_tier(vec![t]);
    }
    let torrent = Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap());
    Sample { torrent, data }
}

impl Sample {
    async fn seed(&self, on: &Session, via: Via) -> TorrentHandle {
        let dir = tempfile::tempdir().unwrap().keep();
        std::fs::write(dir.join(&self.torrent.info.name), &self.data).unwrap();
        let handle = on
            .add_torrent(AddTorrent {
                via,
                ..AddTorrent::new(self.torrent.clone(), dir)
            })
            .unwrap();
        handle.wait_finished().await;
        handle
    }

    fn fetch(&self, on: &Session, via: Via) -> TorrentHandle {
        let dir = tempfile::tempdir().unwrap().keep();
        on.add_torrent(AddTorrent {
            via,
            ..AddTorrent::new(self.torrent.clone(), dir)
        })
        .unwrap()
    }
}

fn address(state: &I2pState) -> Option<DestHash> {
    match state {
        I2pState::Up { address } => Some(address.parse().unwrap()),
        _ => None,
    }
}

async fn alone(s: &Session) -> DestHash {
    eventually("on I2P", || address(&s.i2p().alone).is_some()).await;
    address(&s.i2p().alone).unwrap()
}

/// Every peer it has until it is finished: two that have everything part.
async fn peers_until_finished(what: &str, t: &TorrentHandle) -> Vec<PeerInfo> {
    let mut seen: Vec<PeerInfo> = Vec::new();
    // Slow enough to be seen, at first.
    let limits = |download_rate| TorrentLimits {
        download_rate,
        ..TorrentLimits::default()
    };
    t.set_limits(0, limits(100_000)).await;
    let end = tokio::time::Instant::now() + PATIENCE;
    while t.stats().state != TorrentState::Seeding {
        assert!(tokio::time::Instant::now() < end, "timed out: {what}");
        for p in t.peers().await {
            if seen.iter().all(|s| s.addr != p.addr) {
                seen.push(p);
            }
        }
        if !seen.is_empty() {
            t.set_limits(0, limits(0)).await;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    seen
}

async fn finished(what: &str, t: &TorrentHandle) {
    tokio::time::timeout(PATIENCE, t.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("timed out: {what}: {:?}", t.stats()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_torrent_on_i2p_is_nowhere_else() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let tracker = TestTracker::start(&router, "tracker.i2p");
    let (a, b) = (
        session(&world, &router).await,
        session(&world, &router).await,
    );
    let hidden = sample(&world, "hidden.bin", &[TRACKER]);
    let seed = hidden.seed(&a, Via::I2p).await;
    let leech = hidden.fetch(&b, Via::I2p);
    // An IP address from anywhere else is no use either.
    leech.add_peers([world.peer]).await;
    let answers = leech.add_peers_by_hand(0, [world.peer]).await.unwrap();
    assert!(matches!(answers[..], [ByHand::OtherNetwork]), "{answers:?}");
    let peers = peers_until_finished("the download over I2P", &leech).await;
    assert!(!peers.is_empty());
    for p in &peers {
        assert_eq!(p.transport, Transport::I2p);
        assert!(p.addr.to_string().ends_with(".b32.i2p"), "{}", p.addr);
        assert!(p.encrypted);
    }
    // The trackers it doesn't use say so.
    let trackers = leech.trackers().await;
    let used: Vec<_> = trackers.iter().filter(|t| !t.unused).collect();
    assert_eq!(trackers.len(), 4);
    assert_eq!(used.len(), 1);
    assert_eq!(used[0].url, TRACKER);

    // What the tracker on I2P hears isn't us either.
    let requests = tracker.requests();
    for r in &requests {
        let plain = String::from_utf8_lossy(&unescape(r.as_bytes())).into_owned();
        // Its I2P address is random letters, and can have a "-AT" in it.
        assert!(plain.contains("peer_id="), "{plain}");
        assert!(
            !plain.contains("peer_id=-AT"),
            "our client's peer id: {plain}"
        );
        assert!(!plain.to_lowercase().contains("apitorrent"), "{plain}");
        assert!(!plain.contains("127.0.0.1"), "{plain}");
        assert!(r.contains(".i2p&") || r.contains(".i2p HTTP"), "{r}");
        for s in [&a, &b] {
            assert!(!r.contains(&format!("port={}", s.listen_port())), "{r}");
        }
    }

    // Nobody who asks at the ordinary ports learns that it is here.
    let hash = hidden.torrent.info.info_hashes().primary_short();
    assert_eq!(knock(a.listen_addr(), hash).await, 0);

    // Before the ordinary torrent below starts: whatever reaches some of these counts, whichever
    // torrent it is about.
    let of_hidden = world.heard_of(&hidden.torrent);
    assert_eq!(of_hidden, BTreeSet::new(), "before the comparison");

    // A torrent on the ordinary network, for comparison: all of it was there to be used.
    let open = sample(&world, "open.bin", &[]);
    let plain = open.fetch(&b, Via::Internet);
    plain.add_peers([world.peer]).await;
    let all = BTreeSet::from([
        "tracker",
        "udp tracker",
        "websocket tracker",
        "web seed",
        "dht",
        "local discovery",
        "peer",
    ]);
    // On a busy machine the DHT's first query can go unanswered. It asks again after 30 s.
    let deadline = tokio::time::Instant::now() + 2 * PATIENCE;
    loop {
        let heard = world.heard_of(&open.torrent);
        if heard == all {
            break;
        }
        let late = tokio::time::Instant::now() >= deadline;
        assert!(
            !late,
            "of the ordinary torrent, only these heard: {heard:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_ne!(knock(b.listen_addr(), hash_of(&open)).await, 0);
    // Goodbyes too.
    seed.shutdown().await;
    leech.shutdown().await;
    eventually("the tracker on I2P hears `stopped`", || {
        let requests = tracker.requests();
        requests
            .iter()
            .filter(|r| r.contains("event=stopped"))
            .count()
            == 2
    })
    .await;
    let bytes = |kind: &str| {
        let heard = world.heard.lock().unwrap();
        let of = heard.iter().filter(|(k, _)| *k == kind);
        of.flat_map(|(_, b)| unescape(b)).collect::<Vec<u8>>()
    };
    for kind in all {
        let said = bytes(kind);
        assert!(
            !said.windows(20).any(|w| w == hash.as_bytes()),
            "{kind} heard of it"
        );
    }
}

fn hash_of(s: &Sample) -> Sha1Hash {
    s.torrent.info.info_hashes().primary_short()
}

/// Ask for a torrent at an ordinary peer port. How much comes back.
async fn knock(at: SocketAddr, hash: Sha1Hash) -> usize {
    let mut stream = TcpStream::connect(at).await.unwrap();
    stream.write_all(&handshake(hash)).await.unwrap();
    let mut buf = [0; 68];
    match tokio::time::timeout(QUIET, stream.read(&mut buf)).await {
        Ok(Ok(n)) => n,
        _ => 0,
    }
}

fn handshake(hash: Sha1Hash) -> Vec<u8> {
    let mut out = b"\x13BitTorrent protocol\0\0\0\0\0\x10\0\x05".to_vec();
    out.extend_from_slice(hash.as_bytes());
    out.extend_from_slice(b"01234567890123456789");
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn when_the_router_goes_away_it_waits_and_says_why() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    TestTracker::start(&router, "tracker.i2p");
    let keys = Arc::new(Kept::default());
    let a = session_with(&world, &router, keys.clone()).await;
    let b = session(&world, &router).await;
    let hidden = sample(&world, "hidden.bin", &[TRACKER]);
    hidden.seed(&a, Via::I2p).await;
    let us = alone(&a).await;
    router.stop();
    eventually("it says that the router is gone", || {
        matches!(a.i2p().alone, I2pState::Problem(_))
    })
    .await;
    // Added while there is no way to I2P.
    let leech = hidden.fetch(&b, Via::I2p);
    tokio::time::sleep(QUIET).await;
    assert_eq!(leech.stats().pieces_have, 0);
    assert_eq!(leech.stats().peers, 0);
    assert_eq!(world.heard_of(&hidden.torrent), BTreeSet::new());
    router.restart().await.unwrap();
    finished("the download, once the router is back", &leech).await;
    assert_eq!(alone(&a).await, us, "at the address it had");
    assert_eq!(world.heard_of(&hidden.torrent), BTreeSet::new());

    // The next session is the same peer too. Turned off, it is nobody.
    drop(leech);
    let sessions = || router.online().len();
    a.set_i2p(None);
    eventually("off", || a.i2p().alone == I2pState::Off).await;
    eventually("off the network", || sessions() == 1).await;
    let again = session_with(&world, &router, keys).await;
    assert_eq!(again.i2p().alone, I2pState::Unused, "nothing needs it yet");
    hidden.seed(&again, Via::I2p).await;
    assert_eq!(alone(&again).await, us);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_magnet_link_over_i2p() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let tracker = TestTracker::start(&router, "tracker.i2p");
    let (a, b) = (
        session(&world, &router).await,
        session(&world, &router).await,
    );
    let hidden = sample(&world, "hidden.bin", &[TRACKER]);
    hidden.seed(&a, Via::I2p).await;
    // Or the link asks first, and isn't to ask again for a minute.
    eventually("the tracker knows the seed", || {
        !tracker.requests().is_empty()
    })
    .await;
    let uri = format!(
        "magnet:?xt=urn:btih:{}&tr={}&tr={}&x.pe={}",
        hash_of(&hidden),
        TRACKER,
        world.trackers()[0],
        world.peer
    );
    let mut fetch = b.fetch_metadata(&Magnet::parse(&uri).unwrap(), None, Via::I2p);
    let fetched = tokio::time::timeout(PATIENCE, fetch.wait())
        .await
        .expect("the metadata arrives")
        .unwrap();
    assert_eq!(fetched.info[..], hidden.torrent.info.raw().unwrap()[..]);
    let from = PeerAddr::from(alone(&a).await);
    assert!(fetched.peers.contains(&from), "{:?}", fetched.peers);
    assert_eq!(world.heard_of(&hidden.torrent), BTreeSet::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mixed_torrent_is_in_both_places_at_an_address_of_its_own() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    TestTracker::start(&router, "tracker.i2p");
    let (a, b) = (
        session(&world, &router).await,
        session(&world, &router).await,
    );
    let hidden = sample(&world, "hidden.bin", &[TRACKER]);
    hidden.seed(&a, Via::I2p).await;
    let alone = alone(&a).await;
    assert_eq!(a.i2p().mixed, I2pState::Unused);

    let mixed = sample(&world, "mixed.bin", &[TRACKER]);
    let seed = mixed.seed(&a, Via::Both).await;
    let leech = mixed.fetch(&b, Via::I2p);
    let there = peers_until_finished("the download over I2P from the mixed one", &leech).await;
    eventually("trackers on both sides hear of it", || {
        world.heard_of(&mixed.torrent).contains("tracker")
    })
    .await;
    let other = address(&a.i2p().mixed).unwrap();
    assert_ne!(other, alone);
    let there: Vec<_> = there.into_iter().map(|p| p.addr).collect();
    assert_eq!(there, [PeerAddr::from(other)]);

    // Another entry has it over I2P only: it goes by the address that is given away already.
    // It stays there when the other one stops: at the one that isn't, whoever saw the torrent
    // on the ordinary network could link that address to us.
    seed.add_entry(EntryParams {
        via: Via::I2p,
        ..EntryParams::new(1)
    })
    .await;
    seed.pause_entry(0).await;
    leech.pause().await;
    let c = session(&world, &router).await;
    let late = mixed.fetch(&c, Via::I2p);
    late.add_peers([other, alone]).await;
    let there = peers_until_finished("the download from the other entry", &late).await;
    let there: Vec<_> = there.into_iter().map(|p| p.addr).collect();
    assert_eq!(there, [PeerAddr::from(other)]);

    // Taken off I2P, nothing of it stays there.
    seed.remove_entry(1).await;
    seed.resume_entry(0).await;
    seed.set_via(0, Via::Internet).await;
    let used = seed.trackers().await;
    let used: Vec<_> = used.iter().filter(|t| !t.unused).collect();
    assert!(used.iter().all(|t| t.url != TRACKER), "{used:?}");
    late.pause().await;

    // Only on I2P from now on, it still isn't where nobody knows us.
    seed.set_via(0, Via::I2p).await;
    let d = session(&world, &router).await;
    let last = mixed.fetch(&d, Via::I2p);
    last.add_peers([other, alone]).await;
    let there = peers_until_finished("the download after the move", &last).await;
    let there: Vec<_> = there.into_iter().map(|p| p.addr).collect();
    assert_eq!(there, [PeerAddr::from(other)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn moved_to_i2p_it_drops_what_it_was_asking_for() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = session(&world, &router).await;
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/announce", slow.local_addr().unwrap());
    let t = sample(&world, "open.bin", &[&url]).fetch(&s, Via::Internet);
    let request = asked(&slow).await;
    t.set_via(0, Via::I2p).await;
    hung_up(request).await;
}

/// The next request to a tracker that never answers. Goodbyes are still sent after a move, so
/// they don't count.
async fn asked(tracker: &TcpListener) -> TcpStream {
    loop {
        let (mut request, _) = tokio::time::timeout(PATIENCE, tracker.accept())
            .await
            .expect("a request")
            .unwrap();
        let mut said = [0; 4096];
        let n = request.read(&mut said).await.unwrap();
        assert_ne!(n, 0);
        if !String::from_utf8_lossy(&said[..n]).contains("event=stopped") {
            return request;
        }
    }
}

async fn hung_up(mut request: TcpStream) {
    let closed = tokio::time::timeout(QUIET, request.read(&mut [0; 4096])).await;
    assert!(
        matches!(closed.expect("it is still waiting"), Ok(0) | Err(_)),
        "it said more"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_magnet_link_drops_what_it_was_asking_for() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let (a, b) = (
        session(&world, &router).await,
        session(&world, &router).await,
    );
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let open = sample(&world, "open.bin", &[]);
    let link = |more: &str| {
        let (hash, tracker) = (hash_of(&open), slow.local_addr().unwrap());
        let uri = format!("magnet:?xt=urn:btih:{hash}&tr=http://{tracker}/announce{more}");
        Magnet::parse(&uri).unwrap()
    };

    // While it is being fetched.
    let fetch = b.fetch_metadata(&link(""), None, Via::Internet);
    let request = asked(&slow).await;
    let announce = fetch.announce_handle();
    drop(fetch);
    announce.moved(Via::I2pApart);
    hung_up(request).await;

    // Once it is a torrent, which carries on with the request.
    open.seed(&a, Via::Internet).await;
    let peer = format!("&x.pe={}", a.listen_addr());
    let mut fetch = b.fetch_metadata(&link(&peer), None, Via::Internet);
    let request = asked(&slow).await;
    let fetched = tokio::time::timeout(PATIENCE, fetch.wait())
        .await
        .expect("the metadata arrives")
        .unwrap();
    let dir = tempfile::tempdir().unwrap().keep();
    let t = b
        .add_torrent(AddTorrent {
            tracker_session: Some(fetched.trackers),
            ..AddTorrent::new(open.torrent.clone(), dir)
        })
        .unwrap();
    t.set_via(0, Via::I2p).await;
    hung_up(request).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_router_that_forgets_us_is_told_again() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    TestTracker::start(&router, "tracker.i2p");
    let s = session(&world, &router).await;
    sample(&world, "hidden.bin", &[TRACKER])
        .seed(&s, Via::I2p)
        .await;
    let us = alone(&s).await;
    router.forget();
    eventually("back on the network", || router.online() == [us]).await;
    assert_eq!(alone(&s).await, us);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn made_up_peers_on_i2p_hold_up_nobody_else() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = session(&world, &router).await;
    let (one, two) = (
        sample(&world, "one.bin", &[]),
        sample(&world, "two.bin", &[]),
    );
    let (liar, honest) = (Puppet::new(&router).await, Puppet::new(&router).await);
    let t = one.fetch(&s, Via::I2p);
    t.add_peers([liar.address()]).await;
    let (mut stream, _, ext) = liar.meet(hash_of(&one)).await;
    let pex = ext.id_of(names::I2P_PEX).unwrap();
    router.keep_waiting();
    let tried = || connects(&router);
    let before = tried();
    for n in 0..20 {
        let lies = I2pPexMessage {
            added: (0..100)
                .map(|m| ([[n, m]; 16].concat().try_into().unwrap(), PexFlags(0)))
                .collect(),
            dropped: Vec::new(),
        };
        say(&mut stream, pex, &lies.encode()).await;
    }
    eventually("it tries some", || tried() - before == 16).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(tried() - before, 16, "at a time");
    let other = two.fetch(&s, Via::I2p);
    other.add_peers([honest.address()]).await;
    tokio::time::timeout(PATIENCE, honest.meet(hash_of(&two)))
        .await
        .expect("another torrent connects");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_one_address_waits_for_does_not_show_at_the_other() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = session(&world, &router).await;
    router.keep_waiting();
    // The third torrent finds no room, and the one at the other address does.
    for (n, via, expected) in [
        (0, Via::I2p, 16),
        (1, Via::I2p, 32),
        (2, Via::I2p, 32),
        (3, Via::Both, 48),
    ] {
        let t = sample(&world, &format!("{n}.bin"), &[]).fetch(&s, via);
        t.add_peers((0..20).map(|m| nobody([n, m]))).await;
        eventually("it tries them", || connects(&router) == expected).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(connects(&router), expected, "torrent {n}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peers_on_i2p_that_are_gone_make_room_for_others() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = session(&world, &router).await;
    s.set_connection_limits(0, 0, 0);
    let one = sample(&world, "one.bin", &[]);
    let honest = Puppet::new(&router).await;
    let t = one.fetch(&s, Via::I2p);
    t.add_peers((0..1000u16).map(|n| nobody(n.to_be_bytes())))
        .await;
    eventually("it tries them all", || connects(&router) >= 1000).await;
    // The last of them may still be on their way.
    tokio::time::sleep(Duration::from_millis(500)).await;
    t.add_peers([honest.address()]).await;
    tokio::time::timeout(PATIENCE, honest.meet(hash_of(&one)))
        .await
        .expect("it connects to one that is there");
}

/// A made-up peer on I2P.
fn nobody(n: [u8; 2]) -> PeerAddr {
    DestHash([n; 16].concat().try_into().unwrap()).into()
}

/// How many connections the router was asked for.
fn connects(router: &TestRouter) -> usize {
    let connects = |l: &&String| l.starts_with("STREAM CONNECT");
    router.log().iter().filter(connects).count()
}

/// A peer on I2P that is played by hand.
struct Puppet {
    session: sam::Session,
    _control: sam::Control,
}

impl Puppet {
    async fn new(router: &TestRouter) -> Self {
        let way = Net::unbound().into();
        let keys = sam::generate_keys(&way, &router.router()).await.unwrap();
        let tunnels = I2pTunnels::default();
        let (session, control) = sam::Session::create(&way, &router.router(), &keys, tunnels)
            .await
            .unwrap();
        Self {
            session,
            _control: control,
        }
    }

    fn address(&self) -> PeerAddr {
        self.session.destination().hash().into()
    }

    /// Take a connection, and answer its handshakes. Returns what the other side said.
    async fn meet(&self, hash: Sha1Hash) -> (sam::Stream, Vec<u8>, ExtensionHandshake) {
        let listening = self.session.listen().await.unwrap();
        let (mut stream, _) = listening.accept().await.unwrap();
        let mut theirs = vec![0; 68];
        stream.read_exact(&mut theirs).await.unwrap();
        stream.write_all(&handshake(hash)).await.unwrap();
        let mut ours = ExtensionHandshake::default();
        ours.extensions.insert(names::I2P_PEX.to_owned(), 5);
        ours.extensions.insert(names::UT_PEX.to_owned(), 6);
        say(&mut stream, 0, &ours.encode()).await;
        loop {
            if let Some((0, payload)) = next_extended(&mut stream).await {
                let theirs_ext = ExtensionHandshake::decode(&payload).unwrap();
                return (stream, theirs, theirs_ext);
            }
        }
    }
}

async fn say(stream: &mut sam::Stream, id: u8, payload: &[u8]) {
    let len = u32::try_from(payload.len() + 2).unwrap();
    let mut out = len.to_be_bytes().to_vec();
    out.extend_from_slice(&[20, id]);
    out.extend_from_slice(payload);
    stream.write_all(&out).await.unwrap();
}

/// The next message, if it is an extension's.
async fn next_extended(stream: &mut sam::Stream) -> Option<(u8, Vec<u8>)> {
    let len = tokio::time::timeout(PATIENCE, stream.read_u32())
        .await
        .expect("a message")
        .unwrap();
    let mut body = vec![0; len as usize];
    stream.read_exact(&mut body).await.unwrap();
    (body.first() == Some(&20)).then(|| (body[1], body[2..].to_vec()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn peers_on_i2p_learn_nothing_and_cannot_send_us_elsewhere() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = session(&world, &router).await;
    let hidden = sample(&world, "hidden.bin", &[]);
    let hash = hash_of(&hidden);
    // In both places, so it could connect to an ordinary peer if somebody talked it into it.
    let t = hidden.fetch(&s, Via::Both);
    let (one, two) = (Puppet::new(&router).await, Puppet::new(&router).await);
    let answers = t.add_peers_by_hand(0, vec![one.address(), two.address()]);
    assert_eq!(answers.await.unwrap().len(), 2);
    let ((mut first, said, ext), (mut second, ..)) = tokio::join!(one.meet(hash), two.meet(hash));

    assert_eq!(&said[28..48], hash.as_bytes());
    assert!(!said[48..].starts_with(b"-AT"), "our client's peer id");
    assert_eq!(said[27] & 0x01, 0, "no DHT");
    assert_eq!(ext.client, None);
    assert_eq!(ext.listen_port, None);
    assert_eq!(ext.your_ip, None);
    assert_eq!(ext.id_of(names::UT_PEX), None);
    assert_eq!(ext.id_of(names::UT_HOLEPUNCH), None);
    let pex = ext
        .id_of(names::I2P_PEX)
        .expect("peer exchange of I2P's own");

    // Each hears of the other, and of nobody with an IP address.
    let PeerAddr::I2p(other) = two.address() else {
        unreachable!()
    };
    loop {
        match next_extended(&mut first).await {
            Some((5, payload)) => {
                let got = I2pPexMessage::decode(&payload).unwrap();
                if got.added.iter().any(|(a, _)| *a == other.0) {
                    break;
                }
            }
            Some((6, _)) => panic!("addresses of the ordinary network, to a peer on I2P"),
            _ => {}
        }
    }

    // One names a peer there, and the other a trap here.
    let three = Puppet::new(&router).await;
    let PeerAddr::I2p(third) = three.address() else {
        unreachable!()
    };
    let trap = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lure = PexMessage {
        added: vec![(trap.local_addr().unwrap(), PexFlags(0))],
        dropped: Vec::new(),
    };
    say(&mut second, 2, &lure.encode()).await;
    let good = I2pPexMessage {
        added: vec![(third.0, PexFlags(0))],
        dropped: Vec::new(),
    };
    say(&mut second, pex, &good.encode()).await;
    tokio::time::timeout(PATIENCE, three.meet(hash))
        .await
        .expect("it connects to the peer it was told of");
    let walked_in = tokio::time::timeout(QUIET, trap.accept()).await;
    assert!(walked_in.is_err(), "it connected to an IP address");
}

// ----- the way to the router --------------------------------------------------------------------

/// This machine, by a name the engine doesn't read as ours, and the system does.
const ELSEWHERE: &str = if cfg!(windows) { "localhost." } else { "127.1" };

/// The router, as one that isn't on this machine.
fn elsewhere(router: &TestRouter) -> I2pConfig {
    let mut config = i2p(router);
    ELSEWHERE.clone_into(&mut config.router.host);
    config
}

fn missing() -> Binding {
    Binding {
        interface: "no-such-interface".to_owned(),
        dns: Vec::new(),
    }
}

async fn refused(s: &Session) -> String {
    let mut why = String::new();
    eventually("the router to be out of reach", || match s.i2p().alone {
        I2pState::Problem(detail) => {
            why = detail.to_string();
            true
        }
        _ => false,
    })
    .await;
    why
}

/// A session with a torrent on I2P, which has a router it can't use yet.
async fn waiting(world: &Ordinary, router: &TestRouter) -> Session {
    let s = session(world, router).await;
    s.set_i2p(None);
    sample(world, "waiting.bin", &[]).fetch(&s, Via::I2p);
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_router_is_reached_through_the_proxy_and_never_around_it() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = waiting(&world, &router).await;
    let socks = TestProxy::socks5(Some(("me", "secret"))).await.unwrap();
    let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = dead.local_addr().unwrap().port();
    drop(dead);

    let gone = Proxy::new(ProxyKind::Socks5, "127.0.0.1", port);
    s.set_i2p(Some(I2pConfig {
        proxy: Some((gone, Way::AsTorrents)),
        ..elsewhere(&router)
    }));
    refused(&s).await;
    let (proxy, _) = s.i2p_config().unwrap().proxy.unwrap();
    assert!(matches!(proxy.health.get(), Reached::No(_)));
    assert!(router.log().is_empty(), "it went around the proxy");

    s.set_i2p(Some(I2pConfig {
        proxy: Some((socks.proxy(), Way::Direct)),
        ..elsewhere(&router)
    }));
    alone(&s).await;
    let asked = socks.requests();
    let want = format!("CONNECT {ELSEWHERE}:{}", router.addr().port());
    assert!(
        !asked.is_empty() && asked.iter().all(|r| *r == want),
        "{asked:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_router_is_reached_over_the_network_it_was_given() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = waiting(&world, &router).await;
    let via = |way| {
        Some(I2pConfig {
            way,
            ..elsewhere(&router)
        })
    };

    // One of its own, which isn't there. The torrents' would have worked.
    s.set_i2p(via(Way::Own(missing())));
    let why = refused(&s).await;
    assert!(why.contains("no-such-interface"), "{why}");

    // The torrents', which isn't there either.
    s.set_networks(Networks {
        server: NetworkSet {
            members: vec![NetworkMember {
                binding: missing(),
                backup: false,
                port: None,
            }],
            ..NetworkSet::default()
        },
        ..Networks::default()
    })
    .unwrap();
    s.set_i2p(None);
    eventually("I2P to be off", || s.i2p().alone == I2pState::Off).await;
    s.set_i2p(via(Way::AsTorrents));
    refused(&s).await;
    assert!(router.log().is_empty(), "it went another way");

    s.set_i2p(via(Way::Direct));
    alone(&s).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_router_on_this_machine_needs_no_way() {
    let world = Ordinary::start().await;
    let router = TestRouter::start().await.unwrap();
    let s = waiting(&world, &router).await;
    let with = |port| {
        Some(I2pConfig {
            way: Way::Own(missing()),
            proxy: Some((
                Proxy::new(ProxyKind::Socks5, "127.0.0.1", port),
                Way::Own(missing()),
            )),
            ..i2p(&router)
        })
    };
    s.set_i2p(with(1));
    alone(&s).await;
    // What makes no difference doesn't interrupt it.
    let before = router.log().len();
    s.set_i2p(with(2));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let created = router.log()[before..]
        .iter()
        .filter(|l| l.starts_with("SESSION CREATE"))
        .count();
    assert_eq!(created, 0);
    alone(&s).await;
}
