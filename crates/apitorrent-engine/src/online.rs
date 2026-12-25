//! What the session has open on an uplink: the peer port, the DHT, LSD, and the router's
//! forwards. It opens when the uplink is first used, and when its network changes (the
//! interface comes, goes, or gets another address, or nothing uses it any more) it all closes
//! and opens again on the new one. While the interface is down or on standby, nothing is open.
//!
//! Connections and requests under way aren't here: each is dropped by
//! [`Net::hold_from`](apitorrent_netif::Net::hold_from) when its network is gone.

use apitorrent_text::Text;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use apitorrent_portmap::{PortMapper, Protocol, Request};
use apitorrent_rtc::Hub;
use apitorrent_utp::UtpSocket;
use tokio::net::TcpListener;
use tokio::task::JoinSet;

use crate::session::{self, CameIn, PeerSockets, Shared};
use crate::uplink::Uplink;
use crate::webrtc::{PeerPort, Sockets};

/// The first wait before trying again to open the ports on a new network, then doubled.
const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_MOST: Duration = Duration::from_secs(30);

/// How often [`follow_sources`] looks, and how often while there is no way out.
const LOOK_EVERY: Duration = Duration::from_secs(5);
const LOOK_EVERY_OFFLINE: Duration = Duration::from_secs(1);

/// Everything open now. The default is nothing.
#[derive(Debug, Default)]
pub(crate) struct Online {
    /// The TCP listeners' addresses, in the order configured.
    pub(crate) listen: Vec<SocketAddr>,
    /// The uTP sockets' addresses. The dialer has the sockets.
    pub(crate) utp: Vec<SocketAddr>,
    pub(crate) lsd: Option<SocketAddr>,
    pub(crate) dht: Option<apitorrent_dht::Dht>,
    pub(crate) port_mapper: Option<PortMapper>,
    /// WebRTC connections, on the peer port. Opened by the first one ([`hub`]).
    pub(crate) rtc: Option<Hub>,
    /// Why nothing is open although the network is up. It is tried again.
    pub(crate) problem: Option<Text>,
    /// The accept loops and LSD, which own their sockets.
    tasks: JoinSet<()>,
}

/// Start serving on the peer port's `sockets`, and open the rest.
pub(crate) async fn open(
    shared: &Arc<Shared>,
    uplink: &Arc<Uplink>,
    generation: u64,
    (tcp, utp): PeerSockets,
) -> io::Result<()> {
    let config = &shared.config;
    let net = &uplink.net;
    // What is learned of our public address from here on is about these.
    uplink.sources();
    let way = CameIn {
        uplink: uplink.clone(),
        generation,
    };
    let mut online = Online {
        listen: tcp
            .iter()
            .map(TcpListener::local_addr)
            .collect::<io::Result<_>>()?,
        utp: utp
            .iter()
            .map(apitorrent_utp::UtpSocket::local_addr)
            .collect(),
        ..Online::default()
    };
    if let Some(first) = online.listen.first() {
        uplink.set_port(first.port());
    }
    tracing::info!(
        interface = uplink.interface.as_deref().unwrap_or("any"),
        tcp = ?online.listen,
        utp = ?online.utp,
        "listening for peers"
    );
    if let Some(mut dht) = config.dht.clone() {
        for bind in [&mut dht.bind_v4, &mut dht.bind_v6] {
            *bind = match *bind {
                Some(wanted) => net.listen_on(&[wanted])?.first().copied(),
                None => None,
            };
        }
        // What the last one learned, rather than what was saved before this session. The saved
        // state is one node's, so only the first uplink's carries it on.
        if let Some(saved) = uplink.saved_dht() {
            dht.state = apitorrent_dht::PersistedState::from_bytes(&saved).ok();
        } else if uplink.id != 0 {
            dht.state = None;
        }
        if dht.bind_v4.is_some() || dht.bind_v6.is_some() {
            online.dht = Some(start_dht(shared, uplink, dht).await?);
        }
    }
    for listener in tcp {
        online
            .tasks
            .spawn(session::accept_loop(listener, way.clone(), shared.clone()));
    }
    for socket in utp.iter().cloned() {
        online.tasks.spawn(session::utp_accept_loop(
            socket,
            way.clone(),
            shared.clone(),
        ));
    }
    uplink.dialer.set_utp(utp);
    if let Some(cfg) = config.lsd.clone() {
        match crate::lsd::start(shared, uplink, cfg) {
            Ok(Some((addr, service))) => {
                online.lsd = Some(addr);
                online.tasks.spawn(service);
            }
            Ok(None) => {}
            // A VPN interface may not do multicast, and has no local peers to find anyway.
            Err(e) if net.is_bound() => tracing::info!(error = %e, "LSD is off on this interface"),
            Err(e) => return Err(e),
        }
    }
    if let Some(cfg) = config.port_mapping.clone()
        && let Some(port) = online.listen.first().map(SocketAddr::port)
    {
        let udp = (!online.utp.is_empty() || shared.webrtc()).then_some(port);
        let dht = online.dht.as_ref().and_then(session::dht_port);
        let requests = std::iter::once(Request {
            protocol: Protocol::Tcp,
            port,
        })
        .chain(udp.into_iter().chain(dht).map(|port| Request {
            protocol: Protocol::Udp,
            port,
        }))
        .collect();
        online.port_mapper = Some(PortMapper::start(net.clone(), cfg, requests));
    }
    *uplink.online() = online;
    Ok(())
}

/// The uplink's WebRTC connections, on the UDP side of its peer port. `None` while the port
/// isn't open, or WebRTC is off.
pub(crate) fn hub(shared: &Arc<Shared>, uplink: &Uplink) -> Option<Hub> {
    let mut online = uplink.online();
    // Whoever turns it off says so there first, and looks at `rtc` then.
    if !uplink.rtc.trackers.is_on() || online.listen.is_empty() {
        return None;
    }
    if let Some(hub) = &online.rtc {
        return Some(hub.clone());
    }
    let with_utp = uplink.dialer.sockets();
    let mut own = Vec::new();
    if with_utp.is_empty() {
        for addr in &online.listen {
            match uplink.net.udp_at(*addr) {
                Ok(socket) => own.push((*addr, Arc::new(socket))),
                Err(error) => {
                    tracing::warn!(%addr, %error, "WebRTC is off here: could not bind");
                }
            }
        }
        if own.is_empty() {
            return None;
        }
    }
    let sockets = if with_utp.is_empty() {
        let weak = own.iter().map(|(addr, s)| (*addr, Arc::downgrade(s)));
        Sockets::Own(weak.collect())
    } else {
        Sockets::Utp(with_utp.clone())
    };
    let port = PeerPort {
        sockets,
        reach: uplink.reach.clone(),
    };
    let weak = Arc::downgrade(shared);
    let hub = Hub::new(Arc::new(port), move |ip| {
        weak.upgrade()
            .is_some_and(|s| !s.filter.is_blocked(&ip.into()))
    });
    for mut datagrams in with_utp.iter().filter_map(UtpSocket::take_unrecognized) {
        let hub = hub.clone();
        online.tasks.spawn(async move {
            while let Some((bytes, from)) = datagrams.recv().await {
                hub.receive(bytes, from);
            }
        });
    }
    for (_, socket) in own {
        online.tasks.spawn(receive(socket, hub.clone()));
    }
    online.rtc = Some(hub.clone());
    Some(hub)
}

/// Pass on what arrives on a socket that only WebRTC uses.
async fn receive(socket: Arc<apitorrent_netif::Datagrams>, hub: Hub) {
    let mut buf = vec![0; 2048];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((n, from)) => {
                hub.receive(buf[..n].to_vec(), from);
            }
            // Windows reports an earlier send that nobody took.
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
            Err(error) => {
                tracing::warn!(%error, "WebRTC stopped: could not receive");
                return;
            }
        }
    }
}

/// Start the DHT node. Its port may be taken by our own on another uplink ("any interface" and
/// a single one can't share a port on every system): then it gets a free one.
async fn start_dht(
    shared: &Shared,
    uplink: &Uplink,
    mut config: apitorrent_dht::DhtConfig,
) -> io::Result<apitorrent_dht::Dht> {
    use apitorrent_dht::{Dht, DhtError};
    let error = match Dht::start(&uplink.net, config.clone()).await {
        Ok(dht) => return Ok(dht),
        Err(e) => e,
    };
    let taken = |e: &DhtError| matches!(e, DhtError::Bind { source, .. } if source.kind() == io::ErrorKind::AddrInUse);
    let other = |o: &Arc<Uplink>| o.id != uplink.id && o.dht().is_some();
    if !taken(&error) || !shared.uplinks().iter().any(other) {
        return Err(io::Error::other(error));
    }
    for bind in [&mut config.bind_v4, &mut config.bind_v6]
        .into_iter()
        .flatten()
    {
        bind.set_port(0);
    }
    Dht::start(&uplink.net, config)
        .await
        .map_err(io::Error::other)
}

/// Open a new session's uplink. Returns the generation it opened on, for [`follow`]. An error
/// only when no interface is set: with one, the user needs the web UI to pick another, so the
/// session starts without it.
pub(crate) async fn open_first(
    shared: &Arc<Shared>,
    uplink: &Arc<Uplink>,
) -> io::Result<Option<u64>> {
    let network = uplink.net.state();
    if network.link().is_err() {
        tracing::warn!(why = %network.path, "torrent traffic waits for the network interface");
        return Ok(Some(network.generation));
    }
    let opening = async {
        let sockets = session::bind_peer_port(shared, uplink)?;
        open(shared, uplink, network.generation, sockets).await
    };
    match opening.await {
        Ok(()) => Ok(Some(network.generation)),
        Err(error) if uplink.interface.is_some() => {
            failed(uplink, &error).await;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Close everything, and wait until the ports are free.
async fn close(uplink: &Uplink) {
    let mut old = std::mem::take(&mut *uplink.online());
    if let Some(hub) = old.rtc.take() {
        hub.leave().await;
    }
    for socket in uplink.dialer.set_utp(Vec::new()) {
        socket.close().await;
    }
    old.tasks.shutdown().await;
    uplink.set_holds_port(false);
    if let Some(dht) = old.dht {
        if let Ok(state) = dht.export_state().await {
            uplink.save_dht(state);
        }
        dht.shutdown().await;
    }
    if let Some(mapper) = old.port_mapper {
        mapper.stop().await;
    }
}

/// Close what opened of a failed attempt, and keep why it failed for the user to see.
async fn failed(uplink: &Uplink, error: &io::Error) {
    close(uplink).await;
    // The old sockets may take a moment to go, or another program has the port.
    tracing::warn!(%error, "could not open the ports on this network; trying again");
    uplink.online().problem = Some(Text::from(error));
}

/// Notice when packets start to leave from another address on an uplink that is on any
/// interface, which nothing else tells. Those who use what is known of our public address look
/// too, but between two of them a network may come and go, or be the first one there is, and
/// what was learned there must not pass for the next one's. Never returns.
async fn follow_sources(uplink: &Uplink) {
    if uplink.net.is_bound() || uplink.is_overlay() {
        std::future::pending::<()>().await;
    }
    loop {
        let online = uplink.sources().iter().any(Option::is_some);
        let wait = if online {
            LOOK_EVERY
        } else {
            LOOK_EVERY_OFFLINE
        };
        tokio::time::sleep(wait).await;
    }
}

/// Follow an uplink's network for as long as the session lives. `opened` is the generation it
/// opened on, or `None` when it still has to open.
pub(crate) async fn follow(weak: Weak<Shared>, uplink: Arc<Uplink>, mut opened: Option<u64>) {
    let net = uplink.net.clone();
    let Some(mut session) = weak.upgrade().map(|s| s.forced.subscribe()) else {
        return;
    };
    // The sender goes with the session.
    let ended = async move { while session.changed().await.is_ok() {} };
    tokio::pin!(ended);
    loop {
        if let Some(generation) = opened {
            tokio::select! {
                () = net.left(generation) => {}
                () = follow_sources(&uplink) => {}
                () = &mut ended => return,
            }
            close(&uplink).await;
            // What was learned about the way in holds for the old network.
            uplink.reach.moved(Instant::now());
        }
        let mut wait = RETRY_FIRST;
        loop {
            let state = net.state();
            let generation = state.generation;
            opened = Some(generation);
            if state.link().is_err() {
                if state.path != apitorrent_netif::Path::Standby {
                    tracing::warn!(why = %state.path, "no torrent traffic goes this way");
                }
                break;
            }
            let Some(shared) = weak.upgrade() else { return };
            // Force proxy keeps all of this closed until the next start.
            if shared.forced() {
                break;
            }
            let opening = async {
                let sockets = session::bind_peer_port(&shared, &uplink)?;
                open(&shared, &uplink, generation, sockets).await
            };
            let Err(error) = opening.await else {
                // Force proxy closed what was open a moment before.
                if shared.forced() {
                    close(&uplink).await;
                }
                break;
            };
            failed(&uplink, &error).await;
            drop(shared);
            tokio::select! {
                () = tokio::time::sleep(wait) => wait = (wait * 2).min(RETRY_MOST),
                () = net.left(generation) => {}
                () = &mut ended => return,
            }
        }
    }
}
