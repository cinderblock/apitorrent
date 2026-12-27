use super::*;

fn wg0() -> Interface {
    Interface {
        name: "wg0".into(),
        device: "wg0".into(),
        index: 7,
        up: true,
        loopback: false,
        ipv4: vec!["10.2.0.2".parse().unwrap()],
        ipv6: vec![],
        gateway: None,
        dns: vec!["10.2.0.1".parse().unwrap()],
    }
}

fn to_wg0() -> Binding {
    Binding {
        interface: "wg0".into(),
        dns: vec![],
    }
}

fn net(all: &[Interface]) -> Net {
    Net::with_path(Some(to_wg0()), find(&to_wg0(), all, None))
}

/// This machine's loopback interface, the one every machine has.
fn loopback() -> Net {
    let name = interfaces()
        .into_iter()
        .find(|i| i.loopback && i.up)
        .expect("a loopback interface")
        .name;
    Net::bound(Binding {
        interface: name,
        dns: vec![],
    })
}

#[test]
fn says_why_an_interface_cannot_be_used() {
    let why = |all: &[Interface]| match find(&to_wg0(), all, None) {
        Path::Down { why, .. } => Some(why),
        _ => None,
    };
    assert_eq!(why(&[]), Some(Why::Missing));
    assert_eq!(why(&[Interface { up: false, ..wg0() }]), Some(Why::Off));
    assert_eq!(
        why(&[Interface {
            ipv4: vec![],
            ..wg0()
        }]),
        Some(Why::NoAddress)
    );
    assert_eq!(why(&[wg0()]), None);
    // A name that only starts the same is another interface.
    assert_eq!(
        why(&[Interface {
            name: "wg00".into(),
            device: "wg00".into(),
            ..wg0()
        }]),
        Some(Why::Missing)
    );
}

#[test]
fn only_a_new_way_out_is_a_new_generation() {
    let n = net(&[wg0()]);
    let other_dns = Interface {
        dns: vec!["10.2.0.9".parse().unwrap()],
        ..wg0()
    };
    n.refresh_from(&[other_dns]);
    assert_eq!(n.generation(), 0, "other DNS servers drop nothing");
    // The same name and address on a new device: sockets pinned to the old one are dead.
    n.refresh_from(&[Interface { index: 8, ..wg0() }]);
    assert_eq!(n.generation(), 1);
    n.refresh_from(&[]);
    assert_eq!(n.generation(), 2);
}

#[tokio::test]
async fn down_opens_nothing() {
    let n = net(&[]);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let there = listener.local_addr().unwrap();
    for failed in [
        n.connect(there).await.map(drop),
        n.connect_host("localhost", there.port()).await.map(drop),
        n.udp(false).map(drop),
        n.udp(true).map(drop),
        n.resolve("127.0.0.1", 1).await.map(drop),
        n.listen_on(&["0.0.0.0:1".parse().unwrap()]).map(drop),
    ] {
        let e = failed.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NetworkDown);
        assert!(e.to_string().contains("wg0"), "{e}");
    }
}

/// On standby an interface that is up is as closed as one that is down.
#[tokio::test]
async fn standby_opens_nothing() {
    let n = loopback();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let there = listener.local_addr().unwrap();
    let open = n.connect(there).await.unwrap();
    let before = n.generation();
    n.set_in_use(false);
    assert!(!n.is_up());
    assert!(n.seen().is_up(), "it still says how the interface is");
    assert_eq!(n.hold_from(before, async { 5 }).await, Err(Changed));
    drop(open);
    for failed in [
        n.connect(there).await.map(drop),
        n.udp(false).map(drop),
        n.resolve("127.0.0.1", 1).await.map(drop),
        n.listen_on(&["0.0.0.0:1".parse().unwrap()]).map(drop),
    ] {
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::NetworkDown);
    }
    // Looking at the interfaces again, or another binding, doesn't open it.
    n.refresh();
    n.set(None);
    assert!(n.connect(there).await.is_err());
    n.set_in_use(true);
    n.connect(there).await.unwrap();
}

#[tokio::test]
async fn a_family_without_an_address_is_refused() {
    let n = net(&[wg0()]);
    let e = n
        .connect("[2001:db8::1]:80".parse().unwrap())
        .await
        .unwrap_err();
    assert!(e.to_string().contains("no IPv6 address"), "{e}");
    assert!(n.udp(true).is_err());
    assert!(n.resolve("2001:db8::1", 80).await.is_err());
    let e = n.connect("127.0.0.1:1".parse().unwrap()).await.unwrap_err();
    assert!(e.to_string().contains("this machine"), "{e}");
}

#[test]
fn listens_only_on_the_interface() {
    let n = net(&[wg0()]);
    let on = |w: &[&str]| {
        let w: Vec<SocketAddr> = w.iter().map(|a| a.parse().unwrap()).collect();
        n.listen_on(&w).unwrap()
    };
    let own: Vec<SocketAddr> = vec!["10.2.0.2:51000".parse().unwrap()];
    assert_eq!(on(&["0.0.0.0:51000", "[::]:51000"]), own);
    assert_eq!(on(&["10.2.0.2:51000"]), own);
    assert!(on(&["192.168.1.5:51000"]).is_empty());
}

#[tokio::test]
async fn work_ends_when_the_network_changes() {
    let n = net(&[wg0()]);
    assert_eq!(n.hold(async { 5 }).await, Ok(5));
    let before = n.generation();
    let held = tokio::spawn({
        let n = n.clone();
        async move { n.hold_from(before, std::future::pending::<()>()).await }
    });
    n.refresh_from(&[]);
    assert_eq!(held.await.unwrap(), Err(Changed));
    assert_eq!(n.hold_from(before, async { 5 }).await, Err(Changed));
}

/// Real sockets, pinned by the system's own calls on whatever system runs this.
#[tokio::test]
async fn a_bound_socket_uses_the_interface_and_no_other() {
    let n = loopback();
    let state = n.state();
    let link = state.link().unwrap().expect("bound");
    assert_eq!(link.v4, Some(Ipv4Addr::LOCALHOST));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // The system takes the connection before it is accepted here.
    let stream = n.connect_host("127.0.0.1", port).await.unwrap();
    let (_, from) = listener.accept().await.unwrap();
    assert_eq!(stream.local_addr().unwrap(), from);
    let udp = n.udp(false).unwrap();
    assert_eq!(udp.local_addr().unwrap().ip(), Ipv4Addr::LOCALHOST);

    // 192.0.2.0/24 is reserved for documentation: nothing answers there, so a socket that
    // isn't held to the loopback interface waits. A held one is refused at once, or its
    // packets never leave; either way it must not connect, and a datagram must not go out
    // from another address.
    let away: SocketAddr = "192.0.2.1:9".parse().unwrap();
    let tried = tokio::time::timeout(Duration::from_secs(2), n.connect(away)).await;
    assert!(!matches!(tried, Ok(Ok(_))));
    if udp.connect(away).await.is_ok() {
        assert_eq!(udp.local_addr().unwrap().ip(), Ipv4Addr::LOCALHOST);
    }
}

/// Every interface that is up can be bound to, and its sockets have its address.
#[tokio::test]
async fn binds_to_each_interface_here() {
    for i in interfaces().into_iter().filter(|i| i.up) {
        let n = Net::bound(Binding {
            interface: i.name.clone(),
            dns: vec![],
        });
        let state = n.state();
        let Ok(Some(link)) = state.link() else {
            continue;
        };
        for v6 in [false, true] {
            if let Some(ip) = link.source(v6) {
                let socket = n.udp(v6).unwrap_or_else(|e| panic!("{i:?}: {e}"));
                assert_eq!(socket.local_addr().unwrap().ip(), ip, "{i:?}");
            }
        }
    }
}

/// Dropping a connection says goodbye, then takes what is still on its way, so nothing is
/// left for the system to answer. One that is cut short is reset.
#[tokio::test]
async fn a_dropped_connection_waits_for_the_other_side() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let n = loopback();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut pairs = Vec::new();
    for _ in 0..2 {
        let stream = n.connect_host("127.0.0.1", port).await.unwrap();
        let there = listener.accept().await.unwrap().0;
        pairs.push((stream, there));
    }
    let mut pairs = pairs.into_iter();

    let (mut here, mut there) = pairs.next().unwrap();
    here.write_all(b"last words").await.unwrap();
    drop(here);
    let mut heard = Vec::new();
    there.read_to_end(&mut heard).await.unwrap();
    assert_eq!(heard, b"last words");
    // More than the buffers hold, so it only ends if someone reads it.
    there.write_all(&vec![7; 32 << 20]).await.unwrap();
    there.shutdown().await.unwrap();

    let (here, mut there) = pairs.next().unwrap();
    drop(here);
    // The network changes before the other side has closed. On Linux it still gets to: the
    // system would answer for a socket that is gone.
    n.set(None);
    let ended = async {
        while there.write_all(&[7; 1024]).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let reset = tokio::time::timeout(Duration::from_secs(5), ended).await;
    assert_eq!(reset.is_err(), cfg!(target_os = "linux"));
}

/// Giving up on a connection while it opens, as a request does that isn't wanted any more.
#[tokio::test]
async fn an_abandoned_connection_is_closed_not_forgotten() {
    use tokio::io::AsyncReadExt as _;

    let n = loopback();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut connecting = Box::pin(n.connect(listener.local_addr().unwrap()));
    // Asked once, so the attempt has begun.
    let begun = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(connecting.as_mut().poll(cx).is_pending())
    });
    assert!(begun.await);
    drop(connecting);
    let accepted = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await;
    let (mut there, _) = accepted.expect("it never connected").unwrap();
    // An orderly end rather than a reset.
    assert_eq!(there.read(&mut [0; 8]).await.unwrap(), 0);
}

#[tokio::test]
async fn a_dropped_udp_socket_takes_late_answers() {
    let port_of = |n: &Net| n.udp(false).unwrap().local_addr().unwrap().port();
    let taken = |port| std::net::UdpSocket::bind(("127.0.0.1", port)).is_err();
    assert!(taken(port_of(&loopback())));
    assert!(!taken(port_of(&Net::unbound())), "nothing holds this one");
}

/// The peer port opens again at once after a change, though its old socket stays a little.
#[tokio::test]
async fn a_dropped_udp_socket_makes_room_for_a_new_one() {
    let n = loopback();
    let at = n.udp(false).unwrap().local_addr().unwrap();
    for _ in 0..3 {
        let again = n.udp_at(at).unwrap();
        assert_eq!(again.local_addr().unwrap(), at);
        assert!(n.udp_at(at).is_err(), "one in use doesn't make room");
    }
}

#[tokio::test]
async fn a_stopped_net_stays_closed() {
    let n = loopback();
    let generation = n.generation();
    n.stop();
    assert_ne!(n.generation(), generation, "what is under way is dropped");
    n.set_in_use(true);
    n.refresh();
    assert_eq!(n.path(), Path::Standby);
    assert!(n.udp(false).is_err());
    assert!(n.seen().is_up());
}

/// A name whose first address leads nowhere is reached by its other family.
#[tokio::test]
async fn the_other_family_is_tried_too() {
    let n = loopback();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    // Nothing listens on the first, or this machine has no IPv6.
    let addrs = [
        SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port),
        SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
    ];
    let wait = Duration::from_secs(5);
    let stream = n.connect_any(&addrs, wait).await.unwrap();
    assert_eq!(stream.peer_addr().unwrap(), addrs[1]);
    assert!(n.connect_any(&addrs[..1], wait).await.is_err());
    assert!(n.connect_any(&[], wait).await.is_err());
}

#[test]
fn i2p_hosts_end_in_i2p() {
    for yes in ["tracker2.postman.i2p", "A.I2P", "x.b32.i2p", "x.i2p."] {
        assert!(is_i2p_host(yes), "{yes}");
    }
    for no in [
        "i2p",
        "example.com",
        "x.i2p.example.com",
        "noti2p",
        "",
        "\u{f1}i2p",
    ] {
        assert!(!is_i2p_host(no), "{no}");
    }
}

#[tokio::test]
async fn i2p_names_are_never_looked_up() {
    for net in [Net::unbound(), net(&[wg0()])] {
        let e = net.resolve("Tracker.I2P", 80).await.unwrap_err();
        assert_eq!(e.to_string(), only_over_i2p().to_string());
        let e = net.connect_host("a.b32.i2p.", 80).await.unwrap_err();
        assert_eq!(e.to_string(), only_over_i2p().to_string());
    }
}

/// Whatever is meant for another network can't end up on the ordinary one.
#[tokio::test]
async fn an_overlay_opens_nothing_here() {
    let n = Net::overlay();
    assert!(n.is_up());
    let there = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 9);
    let wait = Duration::from_secs(5);
    let socket = Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
    // Nor once the system's interfaces are looked at again.
    for _ in 0..2 {
        assert!(n.resolve("localhost", 80).await.is_err());
        assert!(n.connect_host("localhost", 80).await.is_err());
        let e = n.connect_any(&[there], wait).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NetworkDown);
        assert!(n.pin(&socket, false).is_err());
        n.refresh();
    }
}

/// Data that stops short of what a fast connection waits for is still read soon.
#[tokio::test]
async fn a_fast_connection_doesnt_keep_the_last_bytes_waiting() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut from = Connection::unbound(
        TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap(),
    );
    let (mut to, _) = listener.accept().await.unwrap();
    to.set_nodelay(true).unwrap();
    let (tell, mut told) = tokio::sync::mpsc::channel(1);
    let sending = tokio::spawn(async move {
        for size in [40_000_000, 1, 3_000, 40_000_000, 7] {
            to.write_all(&vec![1; size]).await.unwrap();
            // Only once it has arrived, so that nothing follows to push it along.
            told.recv().await.unwrap();
        }
    });
    let mut buf = vec![0; 64 * 1024];
    for size in [40_000_000, 1, 3_000, 40_000_000, 7] {
        let mut left = size;
        while left > 0 {
            let n = tokio::time::timeout(Duration::from_secs(1), from.read(&mut buf))
                .await
                .expect("it is woken for what has come")
                .unwrap();
            assert!(n > 0 && n <= left);
            left -= n;
        }
        tell.send(()).await.unwrap();
    }
    sending.await.unwrap();
    assert_eq!(from.read(&mut buf).await.unwrap(), 0, "and for the end");
}

/// Resting, a socket keeps what arrives, and waiting again finds it.
#[tokio::test]
async fn a_resting_socket_keeps_what_arrives() {
    let net = Net::unbound();
    let (send, mut receive) = net
        .udp_at("127.0.0.1:0".parse().unwrap())
        .unwrap()
        .into_halves()
        .unwrap();
    let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    send.send_to(b"where I am", other.local_addr().unwrap())
        .await
        .unwrap();
    let mut buf = [0; 100];
    let (_, here) = other.recv_from(&mut buf).await.unwrap();
    for round in 0..3u8 {
        if round > 0 {
            receive.rest();
        }
        other.send_to(&[round], here).await.unwrap();
        if round == 1 {
            // Read without waiting, still at rest.
            let n = loop {
                match receive.try_recv_from(&mut buf) {
                    Ok((n, _)) => break n,
                    Err(e) => assert_eq!(e.kind(), io::ErrorKind::WouldBlock),
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            };
            assert_eq!(buf[..n], [round]);
            continue;
        }
        let n = loop {
            tokio::time::timeout(Duration::from_secs(1), receive.readable())
                .await
                .expect("it is woken")
                .unwrap();
            if let Ok((n, _)) = receive.try_recv_from(&mut buf) {
                break n;
            }
        };
        assert_eq!(buf[..n], [round]);
    }
}
