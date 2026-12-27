//! `UtpSocket` over real loopback UDP: bulk transfers with integrity checks, a lossy and
//! reordering proxy, many concurrent streams, timeouts, resets and port sharing.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_netif::{Binding, Net};
use apitorrent_utp::packet::{self, Header, Packet, PacketType};
use apitorrent_utp::{Config, Transport, UtpSocket, UtpStream};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UdpSocket;

fn localhost() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

fn fast() -> Config {
    Config {
        min_rto: Duration::from_millis(50),
        initial_rto: Duration::from_millis(200),
        connect_timeout: Duration::from_secs(5),
        ..Config::default()
    }
}

fn data(len: usize, seed: u64) -> Vec<u8> {
    let mut v = vec![0u8; len];
    StdRng::seed_from_u64(seed).fill(&mut v[..]);
    v
}

fn digest(b: &[u8]) -> [u8; 20] {
    Sha1::digest(b).into()
}

async fn pair(a: &UtpSocket, b: &UtpSocket, to: SocketAddr) -> (UtpStream, UtpStream) {
    let both = async { tokio::join!(a.connect(to), b.accept()) };
    let (connected, accepted) = tokio::time::timeout(Duration::from_secs(20), both)
        .await
        .expect("no connection");
    (connected.unwrap(), accepted.unwrap().0)
}

/// Write `out` while reading `expect_len` bytes; then shut down and expect EOF.
async fn exchange(stream: UtpStream, out: Vec<u8>, expect_len: usize) -> Vec<u8> {
    let (mut r, mut w) = stream.into_split();
    let writer = tokio::spawn(async move {
        w.write_all(&out).await.unwrap();
        w.shutdown().await.unwrap();
    });
    let mut got = Vec::with_capacity(expect_len);
    r.read_to_end(&mut got).await.unwrap();
    writer.await.unwrap();
    assert_eq!(got.len(), expect_len);
    got
}

async fn bulk(a: &UtpSocket, b: &UtpSocket, to: SocketAddr, len: usize) {
    let (x, y) = pair(a, b, to).await;
    let (to_y, to_x) = (data(len, 1), data(len / 3, 2));
    let (dy, dx) = (digest(&to_y), digest(&to_x));
    let (ly, lx) = (to_y.len(), to_x.len());
    let (got_y, got_x) = tokio::join!(exchange(y, to_x, ly), exchange(x, to_y, lx));
    assert_eq!(digest(&got_y), dy, "data to the acceptor corrupted");
    assert_eq!(digest(&got_x), dx, "data to the initiator corrupted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loopback_bulk_transfer() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(60),
        bulk(&a, &b, b.local_addr(), 8 << 20),
    )
    .await
    .expect("transfer took too long");
}

/// A UDP relay between a client and a server that drops, duplicates, delays and so
/// reorders packets.
struct LossyProxy {
    addr: SocketAddr,
}

impl LossyProxy {
    async fn start(
        server: SocketAddr,
        loss: f64,
        dup: f64,
        max_delay: Duration,
        seed: u64,
    ) -> Self {
        let sock = Arc::new(UdpSocket::bind(localhost()).await.unwrap());
        let addr = sock.local_addr().unwrap();
        tokio::spawn(async move {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut client: Option<SocketAddr> = None;
            let mut buf = vec![0u8; 65_536];
            loop {
                let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                    continue; // Windows reports ICMP errors from earlier sends here
                };
                let to = if from == server {
                    match client {
                        Some(c) => c,
                        None => continue,
                    }
                } else {
                    client = Some(from);
                    server
                };
                if rng.random_bool(loss) {
                    continue;
                }
                let copies = if rng.random_bool(dup) { 2 } else { 1 };
                for _ in 0..copies {
                    let d = buf[..n].to_vec();
                    let delay = max_delay.mul_f64(rng.random());
                    let sock = sock.clone();
                    tokio::spawn(async move {
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        let _ = sock.send_to(&d, to).await;
                    });
                }
            }
        });
        Self { addr }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfer_through_a_lossy_reordering_proxy() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let proxy = LossyProxy::start(b.local_addr(), 0.05, 0.02, Duration::from_millis(15), 7).await;
    tokio::time::timeout(Duration::from_secs(120), bulk(&a, &b, proxy.addr, 3 << 20))
        .await
        .expect("transfer took too long");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::many_single_char_names)]
async fn many_concurrent_streams() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let server = b.clone();
    let accepts = tokio::spawn(async move {
        let mut tasks = Vec::new();
        for _ in 0..64 {
            let (mut s, _) = server.accept().await.unwrap();
            tasks.push(tokio::spawn(async move {
                // Echo the digest of what was sent, then close.
                let mut got = Vec::new();
                let (mut r, mut w) = {
                    let mut len = [0u8; 4];
                    s.read_exact(&mut len).await.unwrap();
                    let len = u32::from_be_bytes(len) as usize;
                    got.resize(len, 0);
                    s.read_exact(&mut got).await.unwrap();
                    s.into_split()
                };
                w.write_all(&digest(&got)).await.unwrap();
                w.shutdown().await.unwrap();
                let mut rest = Vec::new();
                r.read_to_end(&mut rest).await.unwrap();
                assert!(rest.is_empty());
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
    });
    let mut clients = Vec::new();
    for i in 0..64u64 {
        let a = a.clone();
        let to = b.local_addr();
        clients.push(tokio::spawn(async move {
            let mut s = a.connect(to).await.unwrap();
            let payload = data(50_000 + usize::try_from(i).unwrap() * 997, i);
            s.write_all(&u32::try_from(payload.len()).unwrap().to_be_bytes())
                .await
                .unwrap();
            s.write_all(&payload).await.unwrap();
            let mut d = [0u8; 20];
            s.read_exact(&mut d).await.unwrap();
            assert_eq!(d, digest(&payload));
            s.shutdown().await.unwrap();
            let mut rest = Vec::new();
            s.read_to_end(&mut rest).await.unwrap();
        }));
    }
    tokio::time::timeout(Duration::from_secs(60), async {
        for c in clients {
            c.await.unwrap();
        }
        accepts.await.unwrap();
    })
    .await
    .expect("streams took too long");
}

#[tokio::test]
async fn connect_to_a_silent_port_times_out() {
    let silent = UdpSocket::bind(localhost()).await.unwrap();
    let cfg = Config {
        connect_timeout: Duration::from_millis(1500),
        initial_rto: Duration::from_millis(200),
        ..fast()
    };
    let a = UtpSocket::bind_with_config(localhost(), cfg).await.unwrap();
    let start = std::time::Instant::now();
    let err = a.connect(silent.local_addr().unwrap()).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
    assert!(start.elapsed() >= Duration::from_millis(1400));
    // Several SYNs arrived, all with the same connection id and sequence number.
    let mut buf = [0u8; 100];
    let mut syns = Vec::new();
    while let Ok(Ok((n, _))) =
        tokio::time::timeout(Duration::from_millis(50), silent.recv_from(&mut buf)).await
    {
        let p = Packet::decode(&buf[..n]).unwrap();
        assert_eq!(p.header.ty, PacketType::Syn);
        syns.push((p.header.connection_id, p.header.seq_nr));
    }
    assert!(syns.len() >= 3, "{syns:?}");
    assert!(syns.windows(2).all(|w| w[0] == w[1]));
}

#[tokio::test]
async fn a_full_backlog_refuses() {
    let cfg = Config {
        accept_backlog: 1,
        ..fast()
    };
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), cfg).await.unwrap();
    // Nobody accepts: the first connection fills the backlog, the second is refused.
    let _first = a.connect(b.local_addr()).await.unwrap();
    let err = a.connect(b.local_addr()).await.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused);
}

/// A hand-driven peer: raw UDP, speaking uTP packet by packet.
struct RawPeer {
    sock: UdpSocket,
}

impl RawPeer {
    async fn recv(&self) -> (Header, Vec<u8>) {
        let mut buf = [0u8; 2048];
        let (n, _) = tokio::time::timeout(Duration::from_secs(5), self.sock.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let p = Packet::decode(&buf[..n]).unwrap();
        (p.header, p.payload.to_vec())
    }

    async fn send(&self, h: Header, payload: &[u8], to: SocketAddr) {
        let mut out = Vec::new();
        packet::encode(&h, None, payload, &mut out);
        self.sock.send_to(&out, to).await.unwrap();
    }
}

#[tokio::test]
async fn a_reset_fails_the_stream() {
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let peer = RawPeer {
        sock: UdpSocket::bind(localhost()).await.unwrap(),
    };
    let to = b.local_addr();
    let syn = Header {
        ty: PacketType::Syn,
        connection_id: 1000,
        timestamp: 1,
        timestamp_diff: 0,
        wnd_size: 1 << 20,
        seq_nr: 77,
        ack_nr: 0,
    };
    peer.send(syn, &[], to).await;
    let (stream, _) = b.accept().await.unwrap();
    let (state, _) = peer.recv().await;
    assert_eq!(state.ty, PacketType::State);
    assert_eq!(state.connection_id, 1000);
    assert_eq!(state.ack_nr, 77);
    // Data from the initiator (with its send id, 1001), then a reset.
    let data = Header {
        ty: PacketType::Data,
        connection_id: 1001,
        seq_nr: 78,
        ack_nr: state.seq_nr.wrapping_sub(1),
        ..syn
    };
    peer.send(data, b"hello", to).await;
    let (ack, _) = peer.recv().await;
    assert_eq!((ack.ty, ack.ack_nr), (PacketType::State, 78));
    let mut stream = stream;
    let mut got = [0u8; 5];
    stream.read_exact(&mut got).await.unwrap();
    assert_eq!(&got, b"hello");
    let reset = Header {
        ty: PacketType::Reset,
        seq_nr: 79,
        ..data
    };
    peer.send(reset, &[], to).await;
    let mut buf = [0u8; 8];
    let err = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf))
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::ConnectionReset);
}

/// A peer that restarted on the same port may pick an id we still hold a connection for.
#[tokio::test]
async fn a_new_syn_replaces_the_connection_that_had_its_id() {
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let peer = RawPeer {
        sock: UdpSocket::bind(localhost()).await.unwrap(),
    };
    let to = b.local_addr();
    let syn = Header {
        ty: PacketType::Syn,
        connection_id: 1000,
        timestamp: 1,
        timestamp_diff: 0,
        wnd_size: 1 << 20,
        seq_nr: 77,
        ack_nr: 0,
    };
    let five = Duration::from_secs(5);
    let accept = async || tokio::time::timeout(five, b.accept()).await;
    let answered = async |seq: u16| {
        let (h, _) = peer.recv().await;
        assert_eq!(
            (h.ty, h.connection_id, h.ack_nr),
            (PacketType::State, 1000, seq)
        );
    };
    peer.send(syn, &[], to).await;
    let (mut old, _) = accept().await.unwrap().unwrap();
    answered(77).await;
    // The same SYN again gets the same answer, and no second connection.
    peer.send(syn, &[], to).await;
    answered(77).await;

    let reader = tokio::spawn(async move { old.read(&mut [0; 8]).await });
    let again = Header { seq_nr: 500, ..syn };
    peer.send(again, &[], to).await;
    let (mut new, _) = accept().await.expect("a connection").unwrap();
    answered(500).await;
    let ended = tokio::time::timeout(five, reader).await.unwrap().unwrap();
    assert_eq!(
        ended.unwrap_err().kind(),
        std::io::ErrorKind::ConnectionReset
    );
    let data = Header {
        ty: PacketType::Data,
        connection_id: 1001,
        seq_nr: 501,
        ..syn
    };
    peer.send(data, b"hello", to).await;
    let mut got = [0; 5];
    tokio::time::timeout(five, new.read_exact(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&got, b"hello");
}

#[tokio::test]
async fn a_syn_with_the_id_of_a_connection_we_opened_is_refused() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let peer = RawPeer {
        sock: UdpSocket::bind(localhost()).await.unwrap(),
    };
    let (to, at) = (a.local_addr(), peer.sock.local_addr().unwrap());
    let connecting = tokio::spawn(async move { a.connect(at).await });
    let (ours, _) = peer.recv().await;
    assert_eq!(ours.ty, PacketType::Syn);
    let id = ours.connection_id.wrapping_sub(1);
    let syn = Header {
        connection_id: id,
        seq_nr: ours.seq_nr.wrapping_add(9),
        ack_nr: 0,
        ..ours
    };
    peer.send(syn, &[], to).await;
    let answer = loop {
        let (h, _) = peer.recv().await;
        // Our own SYN may be sent again meanwhile.
        if h.ty != PacketType::Syn {
            break h;
        }
    };
    assert_eq!((answer.ty, answer.connection_id), (PacketType::Reset, id));
    // Ours goes on.
    let state = Header {
        ty: PacketType::State,
        seq_nr: 1,
        ack_nr: ours.seq_nr,
        ..ours
    };
    peer.send(state, &[], to).await;
    connecting.await.unwrap().unwrap();
}

/// One connection's send id can be another's receive id, and a reset may carry either.
#[tokio::test]
async fn a_reset_ends_only_the_connection_it_is_about() {
    let five = Duration::from_secs(5);
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let to = b.local_addr();
    let (peer, syn, mut old, old_seq, mut new, new_seq) = loop {
        let peer = RawPeer {
            sock: UdpSocket::bind(localhost()).await.unwrap(),
        };
        let syn = Header {
            ty: PacketType::Syn,
            connection_id: 1001,
            timestamp: 1,
            timestamp_diff: 0,
            wnd_size: 1 << 20,
            seq_nr: 77,
            ack_nr: 0,
        };
        peer.send(syn, &[], to).await;
        let (old, _) = b.accept().await.unwrap();
        let old_seq = peer.recv().await.0.seq_nr;
        let syn = Header {
            connection_id: 1000,
            ..syn
        };
        peer.send(syn, &[], to).await;
        let (new, _) = b.accept().await.unwrap();
        let new_seq = peer.recv().await.0.seq_nr;
        // They start at random numbers, which have to differ.
        if old_seq.wrapping_sub(new_seq).wrapping_add(10) > 20 {
            break (peer, syn, old, old_seq, new, new_seq);
        }
    };
    let reset = Header {
        ty: PacketType::Reset,
        connection_id: 1001,
        seq_nr: 9999,
        ack_nr: old_seq,
        ..syn
    };
    // One for each packet that was under way, as a peer that restarted would send.
    for _ in 0..8 {
        peer.send(reset, &[], to).await;
    }
    let mut buf = [0; 5];
    let ended = tokio::time::timeout(five, old.read(&mut buf)).await;
    let kind = ended.unwrap().unwrap_err().kind();
    assert_eq!(kind, std::io::ErrorKind::ConnectionReset);
    drop(old);
    peer.send(reset, &[], to).await;

    let data = Header {
        ty: PacketType::Data,
        connection_id: 1001,
        seq_nr: 78,
        ack_nr: new_seq.wrapping_sub(1),
        ..syn
    };
    peer.send(data, b"hello", to).await;
    let read = tokio::time::timeout(five, new.read_exact(&mut buf)).await;
    read.unwrap().unwrap();
    assert_eq!(&buf, b"hello");

    let reset = Header {
        ack_nr: new_seq,
        ..reset
    };
    peer.send(reset, &[], to).await;
    let ended = tokio::time::timeout(five, new.read(&mut buf)).await;
    let kind = ended.unwrap().unwrap_err().kind();
    assert_eq!(kind, std::io::ErrorKind::ConnectionReset);
}

#[tokio::test]
async fn packets_for_unknown_connections_get_a_reset() {
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    stray_gets_a_reset(b.local_addr()).await;
}

/// A peer that missed the goodbye goes on sending. On a network interface the port stays a
/// little, and still tells it.
#[tokio::test]
async fn so_do_packets_that_come_after_closing() {
    let loopback = apitorrent_netif::interfaces()
        .into_iter()
        .find(|i| i.loopback && i.up)
        .expect("a loopback interface");
    let net = Net::bound(Binding {
        interface: loopback.name,
        dns: vec![],
    });
    let b = UtpSocket::bind_on(&net, localhost(), fast()).unwrap();
    let addr = b.local_addr();
    b.close().await;
    stray_gets_a_reset(addr).await;
    // Not in the way of the next one.
    UtpSocket::bind_on(&net, addr, fast()).unwrap();
}

async fn stray_gets_a_reset(from: SocketAddr) {
    let peer = RawPeer {
        sock: UdpSocket::bind(localhost()).await.unwrap(),
    };
    let stray = Header {
        ty: PacketType::Data,
        connection_id: 4242,
        timestamp: 1,
        timestamp_diff: 0,
        wnd_size: 1 << 20,
        seq_nr: 5,
        ack_nr: 9,
    };
    peer.send(stray, b"?", from).await;
    let (h, _) = peer.recv().await;
    assert_eq!(
        (h.ty, h.connection_id, h.ack_nr),
        (PacketType::Reset, 4242, 5)
    );
}

#[tokio::test]
async fn garbage_datagrams_are_ignored() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let junk = UdpSocket::bind(localhost()).await.unwrap();
    let mut rng = StdRng::seed_from_u64(3);
    for _ in 0..2000 {
        let mut d = vec![0u8; rng.random_range(0..200)];
        rng.fill(&mut d[..]);
        if let Some(first) = d.first_mut() {
            // Make about half of them look like uTP, so they reach the parser.
            if rng.random_bool(0.5) {
                *first = (rng.random_range(0..5u8) << 4) | 1;
            }
        }
        let _ = junk.send_to(&d, b.local_addr()).await;
    }
    bulk(&a, &b, b.local_addr(), 100_000).await;
}

#[tokio::test]
async fn dht_shares_a_bound_port() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let mut other = b.take_unrecognized().unwrap();
    assert!(b.take_unrecognized().is_none());
    let dht = UdpSocket::bind(localhost()).await.unwrap();
    let ping = b"d1:ad2:id20:abcdefghij0123456789e1:q4:ping1:t2:aa1:y1:qe";
    dht.send_to(ping, b.local_addr()).await.unwrap();
    let (got, from) = tokio::time::timeout(Duration::from_secs(5), other.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got, ping);
    assert_eq!(from, dht.local_addr().unwrap());
    b.send_to(b"d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re", from)
        .await
        .unwrap();
    let mut buf = [0u8; 128];
    let (n, _) = dht.recv_from(&mut buf).await.unwrap();
    assert!(buf[..n].starts_with(b"d1:r"));
    // uTP on the same port still works.
    bulk(&a, &b, b.local_addr(), 200_000).await;
}

struct Shared(Arc<UdpSocket>);

impl Transport for Shared {
    fn poll_send_to(
        &self,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
        target: SocketAddr,
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.0.poll_send_to(cx, buf, target)
    }
}

/// A socket owned by "the DHT", which hands uTP datagrams to the uTP socket.
async fn externally_owned() -> UtpSocket {
    let udp = Arc::new(UdpSocket::bind(localhost()).await.unwrap());
    let addr = udp.local_addr().unwrap();
    let utp = UtpSocket::with_transport(Arc::new(Shared(udp.clone())), addr, fast());
    let feeder = utp.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65_536];
        loop {
            if let Ok((n, from)) = udp.recv_from(&mut buf).await {
                feeder.handle_datagram(&buf[..n], from);
            }
        }
    });
    utp
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn utp_over_an_external_transport() {
    let a = externally_owned().await;
    let b = externally_owned().await;
    assert!(!b.handle_datagram(b"d1:q4:pinge", localhost()));
    bulk(&a, &b, b.local_addr(), 1 << 20).await;
}

#[tokio::test]
async fn dropping_streams_closes_them_gracefully() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let (mut x, mut y) = pair(&a, &b, b.local_addr()).await;
    x.write_all(&data(300_000, 9)).await.unwrap();
    drop(x); // with data still queued
    let mut got = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), y.read_to_end(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(digest(&got), digest(&data(300_000, 9)));
}

#[tokio::test]
async fn a_stats_handle_outlives_the_stream_but_not_the_connection() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let (x, mut y) = pair(&a, &b, b.local_addr()).await;
    let handle = x.stats_handle();
    let mut x: Box<dyn tokio::io::AsyncWrite + Send + Unpin> = Box::new(x);
    x.write_all(&data(100_000, 10)).await.unwrap();
    let mut got = vec![0; 100_000];
    y.read_exact(&mut got).await.unwrap();
    assert!(handle.stats().unwrap().packets_sent > 50);
    drop(x);
    // The peer sees the close while the handle is still held, and then it reads nothing.
    let gone = async {
        assert_eq!(y.read(&mut got).await.unwrap(), 0);
        drop(y);
        while handle.stats().is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), gone)
        .await
        .expect("the connection stayed");
}

/// A relay that forwards everything, except that once armed it drops the server's ACKs
/// (`State` packets) until the client retransmits a data or FIN packet.
struct AckHoldingProxy {
    addr: SocketAddr,
    armed: Arc<std::sync::atomic::AtomicBool>,
}

impl AckHoldingProxy {
    async fn start(server: SocketAddr) -> Self {
        use std::sync::atomic::Ordering;
        let sock = Arc::new(UdpSocket::bind(localhost()).await.unwrap());
        let addr = sock.local_addr().unwrap();
        let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = armed.clone();
        tokio::spawn(async move {
            let mut client: Option<SocketAddr> = None;
            let mut sent = std::collections::HashSet::new();
            let mut buf = vec![0u8; 65_536];
            loop {
                let Ok((n, from)) = sock.recv_from(&mut buf).await else {
                    continue;
                };
                let Ok(p) = Packet::decode(&buf[..n]) else {
                    continue;
                };
                let to = if from == server {
                    if flag.load(Ordering::SeqCst) && p.header.ty == PacketType::State {
                        continue;
                    }
                    match client {
                        Some(c) => c,
                        None => continue,
                    }
                } else {
                    client = Some(from);
                    if flag.load(Ordering::SeqCst)
                        && matches!(p.header.ty, PacketType::Data | PacketType::Fin)
                        && !sent.insert(p.header.seq_nr)
                    {
                        flag.store(false, Ordering::SeqCst); // a retransmission: let ACKs through
                    }
                    server
                };
                let _ = sock.send_to(&buf[..n], to).await;
            }
        });
        Self { addr, armed }
    }
}

/// The server has closed its side and read the client's last data and FIN, but its ACKs
/// for them were lost. Dropping the stream must not forget the connection at once: the
/// client's retransmission would get a reset, and the client's shutdown would fail
/// although every byte was delivered. (Found as a reset in
/// `transfer_through_a_lossy_reordering_proxy` on Linux CI.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_stream_lingers_for_lost_final_acks() {
    let a = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let b = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let proxy = AckHoldingProxy::start(b.local_addr()).await;
    let (mut client, mut server) = pair(&a, &b, proxy.addr).await;
    let run = async {
        // The server finishes sending first, and the client sees its end of stream.
        server.shutdown().await.unwrap();
        let mut rest = Vec::new();
        client.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
        // From here, the server's ACKs are lost until the client retransmits.
        proxy.armed.store(true, std::sync::atomic::Ordering::SeqCst);
        let writer = tokio::spawn(async move {
            client.write_all(b"last words").await?;
            client.shutdown().await
        });
        let mut got = Vec::new();
        server.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"last words");
        drop(server);
        writer.await.unwrap()
    };
    tokio::time::timeout(Duration::from_secs(20), run)
        .await
        .expect("close took too long")
        .expect("the client's shutdown failed");
}

/// One connection of [`libtorrent_style_peer_with_parallel_connections`]'s peer.
struct LtConn {
    /// The id we send our SYN with; the server sends to us with it.
    recv_id: u16,
    /// Our next sequence number.
    seq_nr: u16,
    /// The server's last packet received in order; `None` before its SYN ACK.
    ack_nr: Option<u16>,
    /// Packets received past a gap: sequence number and payload length.
    out_of_order: std::collections::BTreeMap<u16, usize>,
    received: usize,
    /// Our `have` message's sequence number, once sent.
    have_seq: Option<u16>,
    have_acked: bool,
}

impl LtConn {
    /// The selective-ACK bitmask the way libtorrent sizes it: just enough bytes for the
    /// furthest packet held, not a multiple of 4.
    fn mask(&self) -> Option<Vec<u8>> {
        let base = self.ack_nr?.wrapping_add(2);
        let last = usize::from(self.out_of_order.keys().last()?.wrapping_sub(base));
        let mut mask = vec![0u8; last / 8 + 1];
        for s in self.out_of_order.keys() {
            let i = usize::from(s.wrapping_sub(base));
            mask[i / 8] |= 1 << (i % 8);
        }
        Some(mask)
    }

    /// A packet to the server, carrying a selective ACK whenever packets are held.
    fn packet(&self, ty: PacketType, seq_nr: u16, payload: &[u8]) -> Vec<u8> {
        let h = Header {
            ty,
            connection_id: self.recv_id.wrapping_add(1),
            timestamp: 1,
            timestamp_diff: 0,
            wnd_size: 1 << 20,
            seq_nr,
            ack_nr: self.ack_nr.unwrap_or(0),
        };
        let mut out = Vec::new();
        packet::encode(&h, None, &[], &mut out);
        if let Some(mask) = self.mask() {
            out[1] = packet::EXT_SELECTIVE_ACK;
            out.extend_from_slice(&[0, u8::try_from(mask.len()).unwrap()]);
            out.extend_from_slice(&mask);
        }
        out.extend_from_slice(payload);
        out
    }
}

/// How qBittorrent (libtorrent 2.1.3) downloads from us, from a router capture of a
/// benchmark seed (2026-12-07): four uTP connections at once from one port, selective
/// ACKs sized to the packets held (2, 3, 5 or 11 bytes rather than a multiple of 4), and
/// a 9-byte `have` message sent as DATA with a selective ACK on it. Each connection here
/// is missing its first data packet, so everything the peer sends carries a mask. The
/// server must read those packets: they hold the ACKs it needs to resend the gap, and
/// the peer's data. When it dropped them, every connection stalled with no FIN or reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn libtorrent_style_peer_with_parallel_connections() {
    const CONNS: u16 = 4;
    // Four full packets each, so the masks stay one byte long.
    const LEN: usize = 4 * (1400 - packet::HEADER_LEN);
    // A BitTorrent `have` for piece 0x1ea, as in the capture.
    const HAVE: [u8; 9] = [0, 0, 0, 5, 4, 0, 0, 1, 0xea];

    let server = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    let to = server.local_addr();
    let accepts = {
        let server = server.clone();
        tokio::spawn(async move {
            let mut tasks = Vec::new();
            for _ in 0..CONNS {
                let (mut s, _) = server.accept().await.unwrap();
                tasks.push(tokio::spawn(async move {
                    s.write_all(&data(LEN, 5)).await.unwrap();
                    let mut have = [0u8; 9];
                    s.read_exact(&mut have).await.unwrap();
                    assert_eq!(have, HAVE);
                    s
                }));
            }
            let mut streams = Vec::new();
            for t in tasks {
                streams.push(t.await.unwrap());
            }
            streams
        })
    };

    let sock = UdpSocket::bind(localhost()).await.unwrap();
    let mut conns: Vec<LtConn> = (0..CONNS)
        .map(|i| LtConn {
            recv_id: 4727 + i * 1000,
            seq_nr: 28_000 + i * 3,
            ack_nr: None,
            out_of_order: std::collections::BTreeMap::new(),
            received: 0,
            have_seq: None,
            have_acked: false,
        })
        .collect();
    for c in &mut conns {
        let syn = Header {
            ty: PacketType::Syn,
            connection_id: c.recv_id,
            timestamp: 1,
            timestamp_diff: 0,
            wnd_size: 1 << 20,
            seq_nr: c.seq_nr,
            ack_nr: 0,
        };
        let mut out = Vec::new();
        packet::encode(&syn, None, &[], &mut out);
        sock.send_to(&out, to).await.unwrap();
        c.seq_nr = c.seq_nr.wrapping_add(1);
    }

    let peer = async {
        let mut buf = [0u8; 2048];
        while !conns.iter().all(|c| c.received == LEN && c.have_acked) {
            let got =
                tokio::time::timeout(Duration::from_millis(100), sock.recv_from(&mut buf)).await;
            let Ok(Ok((n, _))) = got else {
                // libtorrent resends an unacknowledged packet with its current mask.
                for c in &conns {
                    if let (Some(seq), false) = (c.have_seq, c.have_acked) {
                        sock.send_to(&c.packet(PacketType::Data, seq, &HAVE), to)
                            .await
                            .unwrap();
                    }
                }
                continue;
            };
            let p = Packet::decode(&buf[..n]).unwrap();
            let h = p.header;
            let Some(c) = conns.iter_mut().find(|c| c.recv_id == h.connection_id) else {
                continue;
            };
            if c.have_seq.is_some_and(|s| packet::seq::le(s, h.ack_nr)) {
                c.have_acked = true;
            }
            let Some(mut ack_nr) = c.ack_nr else {
                if h.ty == PacketType::State {
                    // The SYN ACK carries the server's first sequence number.
                    c.ack_nr = Some(h.seq_nr.wrapping_sub(1));
                    sock.send_to(&c.packet(PacketType::State, c.seq_nr, &[]), to)
                        .await
                        .unwrap();
                }
                continue;
            };
            if h.ty != PacketType::Data {
                continue;
            }
            if h.seq_nr == ack_nr.wrapping_add(1) && !c.have_acked {
                // Keep the gap open until our `have` is through.
                continue;
            }
            if packet::seq::lt(ack_nr, h.seq_nr) {
                c.out_of_order.insert(h.seq_nr, p.payload.len());
            }
            while let Some(len) = c.out_of_order.remove(&ack_nr.wrapping_add(1)) {
                ack_nr = ack_nr.wrapping_add(1);
                c.received += len;
            }
            c.ack_nr = Some(ack_nr);
            sock.send_to(&c.packet(PacketType::State, c.seq_nr, &[]), to)
                .await
                .unwrap();
            if c.have_seq.is_none() {
                c.have_seq = Some(c.seq_nr);
                sock.send_to(&c.packet(PacketType::Data, c.seq_nr, &HAVE), to)
                    .await
                    .unwrap();
                c.seq_nr = c.seq_nr.wrapping_add(1);
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), peer)
        .await
        .expect("the connections stalled");
    let streams = tokio::time::timeout(Duration::from_secs(5), accepts)
        .await
        .expect("the server never read the `have` messages")
        .unwrap();
    assert_eq!(streams.len(), usize::from(CONNS));
}

/// Whoever isn't told goes on sending to the closed port until its patience ends.
#[tokio::test]
async fn closing_tells_the_peers() {
    let (socket, peer) = (
        UtpSocket::bind(localhost()).await.unwrap(),
        UtpSocket::bind(localhost()).await.unwrap(),
    );
    let (_here, mut there) = pair(&socket, &peer, peer.local_addr()).await;
    socket.close().await;
    let ended = tokio::time::timeout(Duration::from_secs(1), there.read(&mut [0; 8])).await;
    let error = ended.expect("nobody told it").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
}

/// Closing frees the port at once, with a transfer under way and another handle left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_socket_frees_its_port() {
    tokio::time::timeout(Duration::from_secs(60), close_and_bind_again())
        .await
        .expect("stuck");
}

async fn close_and_bind_again() {
    let peer = UtpSocket::bind_with_config(localhost(), fast())
        .await
        .unwrap();
    // Below the range the system hands out from, or anyone asking for a free port could get
    // this one while it is closed.
    let mut socket = loop {
        let addr = SocketAddr::new(localhost().ip(), rand::random_range(20_000..30_000));
        if let Ok(s) = UtpSocket::bind_with_config(addr, fast()).await {
            break s;
        }
    };
    let addr = socket.local_addr();
    for _ in 0..50 {
        let (mut here, mut there) = pair(&socket, &peer, peer.local_addr()).await;
        // It never ends by itself.
        let writer =
            tokio::spawn(async move { while there.write_all(&[3; 4096]).await.is_ok() {} });
        let mut start = [0; 1000];
        here.read_exact(&mut start).await.unwrap();
        let other = socket.clone();
        socket.close().await;
        socket = UtpSocket::bind_with_config(addr, fast())
            .await
            .expect("the port is free");
        assert!(here.read_to_end(&mut Vec::new()).await.is_err());
        assert!(other.send_to(b"hello", peer.local_addr()).await.is_err());
        assert!(other.connect(peer.local_addr()).await.is_err());
        writer.abort();
    }
}
