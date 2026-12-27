//! Two hubs over real sockets on this machine.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_rtc::{Answer, Channel, Error, Hub, Port, Reach, Sending, TheirOffer};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UdpSocket;

const LIMIT: Duration = Duration::from_secs(20);

/// Time for a goodbye that no busy machine runs out of.
const PATIENT: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct Udp {
    socket: UdpSocket,
    /// Loses one datagram in this many.
    loses: Option<u32>,
    /// Loses everything until then.
    dead_until: Mutex<Option<Instant>>,
    count: AtomicU32,
    sent: AtomicUsize,
}

impl Port for Udp {
    fn send<'a>(&'a self, datagram: &'a [u8], to: SocketAddr) -> Sending<'a> {
        let n = self.count.fetch_add(1, Ordering::Relaxed);
        self.sent.fetch_add(1, Ordering::Relaxed);
        let dead_until = *self
            .dead_until
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.loses.is_some_and(|every| n % every == every - 1)
            || dead_until.is_some_and(|end| Instant::now() < end)
        {
            return Box::pin(std::future::ready(Ok(())));
        }
        Box::pin(async move { self.socket.send_to(datagram, to).await.map(drop) })
    }

    fn carries(&self, v6: bool) -> bool {
        self.socket.local_addr().unwrap().is_ipv6() == v6
    }
}

struct End {
    hub: Hub,
    port: Arc<Udp>,
    reach: Reach,
}

async fn end_with(
    loses: Option<u32>,
    allowed: impl Fn(IpAddr) -> bool + Send + Sync + 'static,
) -> End {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let port = Arc::new(Udp {
        socket,
        loses,
        dead_until: Mutex::new(None),
        count: AtomicU32::new(0),
        sent: AtomicUsize::new(0),
    });
    let hub = Hub::with_goodbye(port.clone(), allowed, PATIENT);
    tokio::spawn({
        let (hub, port) = (hub.clone(), port.clone());
        async move {
            let mut buf = vec![0; 65536];
            loop {
                // Windows reports an unreachable peer here; it says nothing of this socket.
                if let Ok((n, from)) = port.socket.recv_from(&mut buf).await {
                    assert!(hub.receive(buf[..n].to_vec(), from));
                }
            }
        }
    });
    let reach = Reach {
        addresses: vec![addr],
        local: true,
    };
    End { hub, port, reach }
}

async fn end() -> End {
    end_with(None, |_| true).await
}

fn answer(end: &End, offer: &str) -> (String, Answer) {
    let offer = TheirOffer::read(offer).unwrap();
    end.hub.answer(offer, &end.reach).unwrap()
}

async fn connect(a: &End, b: &End) -> (Channel, Channel) {
    let (offer, offered) = a.hub.offer(&a.reach).unwrap();
    let (answer, answering) = answer(b, &offer);
    let (at_a, at_b) = tokio::join!(offered.accept(&answer, LIMIT), answering.connect(LIMIT));
    (at_a.unwrap(), at_b.unwrap())
}

fn pattern(len: usize, seed: usize) -> Vec<u8> {
    (0..len)
        .map(|n| u8::try_from((n * 31 + n / 251 + seed) % 256).unwrap())
        .collect()
}

/// Send `len` bytes both ways at once and check them.
async fn exchange(a: Channel, b: Channel, len: usize) {
    let side = |channel: Channel, ours: Vec<u8>, theirs: Vec<u8>| async move {
        let (mut read, mut write) = tokio::io::split(channel.stream);
        let mut got = vec![0; len];
        let (w, r) = tokio::join!(write.write_all(&ours), read.read_exact(&mut got));
        w.unwrap();
        r.unwrap();
        assert!(got == theirs);
        (read, write)
    };
    let (one, two) = (pattern(len, 1), pattern(len, 2));
    let (left, right) = tokio::join!(side(a, one.clone(), two.clone()), side(b, two, one));
    // One side goes, and the other hears of it.
    drop(left);
    let (mut read, _write) = right;
    let end = tokio::time::timeout(LIMIT, read.read(&mut [0; 1]))
        .await
        .unwrap();
    assert_eq!(end.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn carries_bytes_both_ways() {
    let (a, b) = (end().await, end().await);
    let (at_a, at_b) = connect(&a, &b).await;
    assert_eq!(at_a.remote, b.reach.addresses[0]);
    assert_eq!(at_b.remote, a.reach.addresses[0]);
    exchange(at_a, at_b, 8 << 20).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(a.hub.is_empty() && b.hub.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn carries_bytes_over_a_bad_line() {
    let (a, b) = (
        end_with(Some(29), |_| true).await,
        end_with(Some(31), |_| true).await,
    );
    let (at_a, at_b) = connect(&a, &b).await;
    exchange(at_a, at_b, 300_000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_side_without_an_address_connects() {
    let (mut a, b) = (end().await, end().await);
    a.reach.addresses.clear();
    let (at_a, at_b) = connect(&a, &b).await;
    exchange(at_a, at_b, 10_000).await;
    let (at_b, at_a) = connect(&b, &a).await;
    exchange(at_a, at_b, 10_000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_that_stops_holds_the_sender_back() {
    let (a, b) = (end().await, end().await);
    let (at_a, mut at_b) = connect(&a, &b).await;
    let sent = Arc::new(AtomicUsize::new(0));
    let len = 8 << 20;
    let sending = tokio::spawn({
        let sent = sent.clone();
        async move {
            let mut stream = at_a.stream;
            for chunk in pattern(len, 3).chunks(16 * 1024) {
                stream.write_all(chunk).await.unwrap();
                sent.fetch_add(chunk.len(), Ordering::Relaxed);
            }
            stream
        }
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(sent.load(Ordering::Relaxed) < 4 << 20);
    let mut got = vec![0; len];
    tokio::time::timeout(Duration::from_secs(60), at_b.stream.read_exact(&mut got))
        .await
        .unwrap()
        .unwrap();
    assert!(got == pattern(len, 3));
    drop(sending.await.unwrap());
}

/// With more to send than the other side takes, a connection still ends when its owner does.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_connection_ends_with_everything_unsent() {
    let (a, b) = (end().await, end().await);
    let (at_a, _at_b) = connect(&a, &b).await;
    let mut stream = at_a.stream;
    let chunk = [7; 16 * 1024];
    // Until nothing more goes in: nobody reads at the other end.
    let more = Duration::from_secs(2);
    while let Ok(wrote) = tokio::time::timeout(more, stream.write_all(&chunk)).await {
        wrote.unwrap();
    }
    drop(stream);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !a.hub.is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("it ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_never_opens_is_gone_in_time() {
    let (a, b) = (end().await, end().await);
    let (offer, offered) = a.hub.offer(&a.reach).unwrap();
    let (answer, answering) = answer(&b, &offer);
    // Nobody is there to answer.
    drop(answering);
    let short = Duration::from_millis(700);
    let got = offered.accept(&answer, short).await;
    assert!(matches!(got, Err(Error::Timeout)), "{got:?}");
    assert!(a.hub.is_empty() && b.hub.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_goes_to_an_address_that_is_refused() {
    let short = Duration::from_millis(700);
    // By the hub's rule, and because it isn't on the internet.
    for (allowed, local) in [(false, true), (true, false)] {
        let mut a = end_with(None, move |_| allowed).await;
        a.reach.local = local;
        let b = end().await;
        let (offer, offered) = b.hub.offer(&b.reach).unwrap();
        let (answer, answering) = answer(&a, &offer);
        // Not even in answer to the checks that come from there.
        let (theirs, ours) = tokio::join!(offered.accept(&answer, short), answering.connect(short));
        assert!(matches!(theirs, Err(Error::Timeout)));
        assert!(matches!(ours, Err(Error::Timeout)));
        assert!(b.port.sent.load(Ordering::Relaxed) > 0);
        assert_eq!(a.port.sent.load(Ordering::Relaxed), 0);
    }
}

/// Whoever isn't told goes on sending until it gives the connection up as lost, much later.
#[tokio::test(flavor = "multi_thread")]
async fn a_side_that_leaves_says_so() {
    let (a, b) = (end().await, end().await);
    let (_here, mut there) = connect(&a, &b).await;
    a.hub.leave().await;
    assert!(a.hub.is_empty());
    let ended = tokio::time::timeout(Duration::from_secs(3), there.stream.read(&mut [0; 8])).await;
    assert!(matches!(ended.expect("nobody told it"), Ok(0) | Err(_)));
}

/// DTLS doesn't repeat a goodbye that got lost, so we do.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_goodbye_is_said_again() {
    let (a, b) = (end().await, end().await);
    let (here, mut there) = connect(&a, &b).await;
    *a.port.dead_until.lock().unwrap() = Some(Instant::now() + Duration::from_millis(75));
    drop(here);
    let ended = tokio::time::timeout(Duration::from_secs(4), there.stream.read(&mut [0; 8])).await;
    assert!(matches!(ended.expect("nobody told it"), Ok(0) | Err(_)));
}

/// The other side may have the keys before we do, and SCTP refuses to close while it opens.
/// Whenever we go, it hears of it.
#[tokio::test(flavor = "multi_thread")]
async fn it_says_so_while_connecting_too() {
    for port_goes in [true, false] {
        for after in (5..=100).step_by(5).map(Duration::from_millis) {
            let (a, b) = (end().await, end().await);
            let (offer, offered) = a.hub.offer(&a.reach).unwrap();
            let (answer, answering) = answer(&b, &offer);
            let there = tokio::spawn(answering.connect(LIMIT));
            let here = tokio::spawn(async move { offered.accept(&answer, LIMIT).await });
            // A busy machine may take longer than `after` to start it, and one that never started
            // has nothing to say.
            let started = async {
                while a.port.sent.load(Ordering::Relaxed) == 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            tokio::time::timeout(LIMIT, started).await.unwrap();
            tokio::time::sleep(after).await;
            if port_goes {
                a.hub.leave().await;
                assert!(a.hub.is_empty());
            } else {
                // Nobody wants the connection any more. The port stays.
                here.abort();
                drop(here.await);
            }
            let ended = async {
                let Ok(mut channel) = there.await.unwrap() else {
                    return;
                };
                while matches!(channel.stream.read(&mut [0; 8]).await, Ok(1..)) {}
            };
            // Untold, it would go on for `LIMIT`.
            let ended = tokio::time::timeout(LIMIT * 3 / 4, ended).await;
            assert!(ended.is_ok(), "{after:?}, port goes: {port_goes}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_port_ends_its_connections() {
    let (a, b) = (end().await, end().await);
    let (mut at_a, _at_b) = connect(&a, &b).await;
    a.hub.close();
    let end = tokio::time::timeout(LIMIT, at_a.stream.read(&mut [0; 1]))
        .await
        .unwrap();
    assert_eq!(end.unwrap(), 0);
    assert!(matches!(a.hub.offer(&a.reach), Err(Error::PortClosed)));
}

#[test]
fn an_offer_names_only_the_addresses_it_was_given() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let a = end().await;
        let reach = Reach {
            addresses: vec!["198.51.100.4:6881".parse().unwrap()],
            local: false,
        };
        let (offer, _offered) = a.hub.offer(&reach).unwrap();
        let candidates: Vec<_> = offer
            .lines()
            .filter(|l| l.starts_with("a=candidate"))
            .collect();
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].contains(" 198.51.100.4 6881 "));
        for hidden in ["192.0.2.1", "2001:db8", "raddr", "192.168.", "10."] {
            assert!(!offer.contains(hidden), "{hidden}");
        }
    });
}
