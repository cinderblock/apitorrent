//! What the session has open on the network: the peer port, the DHT, LSD, and the router's
//! forwards. It opens when the session starts, and when the network changes (a user binds
//! to an interface, or the interface comes, goes, or gets another address) it all closes
//! and opens again on the new one. While a bound interface is down, nothing is open.
//!
//! Connections and requests under way aren't here: each is dropped by
//! [`Net::hold_from`](apitorrent_netif::Net::hold_from) when its network is gone.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, PoisonError, Weak};
use std::time::{Duration, Instant};

use apitorrent_portmap::{PortMapper, Protocol, Request};
use tokio::net::TcpListener;
use tokio::task::JoinSet;

use crate::session::{self, PeerSockets, Shared};

/// The first wait before trying again to open the ports on a new network, then doubled.
const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_MOST: Duration = Duration::from_secs(30);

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
    /// Why nothing is open although the network is up. It is tried again.
    pub(crate) problem: Option<String>,
    /// The accept loops and LSD, which own their sockets.
    tasks: JoinSet<()>,
}

/// Start serving on the peer port's `sockets`, and open the rest.
pub(crate) async fn open(
    shared: &Arc<Shared>,
    generation: u64,
    (tcp, utp): PeerSockets,
) -> io::Result<()> {
    let config = &shared.config;
    let net = &shared.net;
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
        shared.set_listen_port(first.port());
    }
    tracing::info!(tcp = ?online.listen, utp = ?online.utp, "listening for peers");
    if let Some(mut dht) = config.dht.clone() {
        for bind in [&mut dht.bind_v4, &mut dht.bind_v6] {
            *bind = match *bind {
                Some(wanted) => net.listen_on(&[wanted])?.first().copied(),
                None => None,
            };
        }
        // What the last one learned, rather than what was saved before this session.
        if let Some(saved) = shared.saved_dht() {
            dht.state = apitorrent_dht::PersistedState::from_bytes(&saved).ok();
        }
        if dht.bind_v4.is_some() || dht.bind_v6.is_some() {
            online.dht = Some(
                apitorrent_dht::Dht::start(net, dht)
                    .await
                    .map_err(io::Error::other)?,
            );
        }
    }
    for listener in tcp {
        online
            .tasks
            .spawn(session::accept_loop(listener, generation, shared.clone()));
    }
    for socket in utp.iter().cloned() {
        online
            .tasks
            .spawn(session::utp_accept_loop(socket, generation, shared.clone()));
    }
    shared.dialer.set_utp(utp);
    if let Some(cfg) = config.lsd.clone() {
        match crate::lsd::start(shared, cfg) {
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
        let udp = (!online.utp.is_empty()).then_some(port);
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
    *shared.online() = online;
    Ok(())
}

/// Close everything, and wait until the ports are free.
async fn close(shared: &Arc<Shared>) {
    let mut old = std::mem::take(&mut *shared.online());
    for socket in shared.dialer.set_utp(Vec::new()) {
        socket.close().await;
    }
    old.tasks.shutdown().await;
    if let Some(dht) = old.dht {
        if let Ok(state) = dht.export_state().await {
            shared.save_dht(state);
        }
        dht.shutdown().await;
    }
    if let Some(mapper) = old.port_mapper {
        mapper.stop().await;
    }
}

/// Close what opened of a failed attempt, and keep why it failed for the user to see.
pub(crate) async fn failed(shared: &Arc<Shared>, error: &io::Error) {
    close(shared).await;
    // The old sockets may take a moment to go, or another program has the port.
    tracing::warn!(%error, "could not open the ports on this network; trying again");
    shared.online().problem = Some(error.to_string());
}

/// Follow the network for as long as the session lives. `opened` is the generation the
/// session opened on, or `None` when it still has to open.
pub(crate) async fn follow(weak: Weak<Shared>, mut opened: Option<u64>) {
    let Some((net, mut session)) = weak
        .upgrade()
        .map(|s| (s.net.clone(), s.forced.subscribe()))
    else {
        return;
    };
    // The sender goes with the session.
    let ended = async move { while session.changed().await.is_ok() {} };
    tokio::pin!(ended);
    loop {
        if let Some(generation) = opened {
            tokio::select! {
                () = net.left(generation) => {}
                () = &mut ended => return,
            }
            let Some(shared) = weak.upgrade() else { return };
            close(&shared).await;
            // What was learned about the way in holds for the old network.
            shared.reach.moved(Instant::now());
        }
        let mut wait = RETRY_FIRST;
        loop {
            let state = net.state();
            let generation = state.generation;
            opened = Some(generation);
            if state.link().is_err() {
                tracing::warn!(why = %state.path, "torrent traffic is stopped");
                break;
            }
            let Some(shared) = weak.upgrade() else { return };
            // Force proxy keeps all of this closed until the next start.
            if shared.forced() {
                break;
            }
            let opening = async {
                let sockets = session::bind_peer_port(&shared)?;
                open(&shared, generation, sockets).await
            };
            let Err(error) = opening.await else {
                // Force proxy closed what was open a moment before.
                if shared.forced() {
                    close(&shared).await;
                }
                break;
            };
            failed(&shared, &error).await;
            drop(shared);
            tokio::select! {
                () = tokio::time::sleep(wait) => wait = (wait * 2).min(RETRY_MOST),
                () = net.left(generation) => {}
                () = &mut ended => return,
            }
        }
    }
}

impl Shared {
    /// What is open now.
    pub(crate) fn online(&self) -> std::sync::MutexGuard<'_, Online> {
        self.online.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
