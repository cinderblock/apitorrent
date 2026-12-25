//! Port forwarding on the router, so peers outside can connect in: NAT-PMP (RFC 6886)
//! first, since it is quick and exact, then UPnP IGD.
//!
//! [`PortMapper::start`] keeps the forwards in place in the background: it finds the
//! gateway, asks for each port with a lease of [`LEASE`], renews at half the lease, and
//! starts over (after [`RETRY`]) when the router stops answering or refuses. Stopping
//! removes the forwards.
//!
//! Bound to a network interface, only NAT-PMP is used, and only with the router on that
//! interface: the UPnP library opens its own connections, which could leave another way.
//!
//! Nothing here fails the caller: a network without a router that
//! takes part simply has no forwards, which [`Status`] says.

pub mod natpmp;

use apitorrent_text::{Text, text};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use apitorrent_netif::Net;
use tokio::sync::{Notify, watch};

/// How long each forward is asked for. Routers keep the lease even if we go away without
/// removing it, so it stays short.
pub const LEASE: Duration = Duration::from_secs(3600);
/// How long to wait before trying again after no router took the forwards.
pub const RETRY: Duration = Duration::from_secs(300);
/// How long to look for a UPnP gateway.
const UPNP_SEARCH: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Protocol {
    Tcp,
    Udp,
}

/// A port on this machine to forward. The outside port is asked to be the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Request {
    pub protocol: Protocol,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub natpmp: bool,
    pub upnp: bool,
    /// Shown in the router's list of UPnP forwards.
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    NatPmp,
    Upnp,
}

/// A forward in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forward {
    pub protocol: Protocol,
    pub internal: u16,
    pub external: u16,
}

/// Where the forwards stand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// How the forwards were made; `None` while none are in place.
    pub method: Option<Method>,
    pub gateway: Option<IpAddr>,
    pub external_ip: Option<IpAddr>,
    pub forwards: Vec<Forward>,
    /// Why there are none, after the last attempt.
    pub error: Option<Text>,
}

/// Keeps the forwards in place until [`PortMapper::stop`].
#[derive(Debug)]
pub struct PortMapper {
    status: watch::Receiver<Status>,
    stop: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl PortMapper {
    /// Start keeping `requests` forwarded on the network as `net` has it now; after a change
    /// of network, start another. With both methods off it does nothing.
    pub fn start(net: Net, config: Config, requests: Vec<Request>) -> Self {
        let (tx, status) = watch::channel(Status::default());
        let stop = Arc::new(Notify::new());
        let task = tokio::spawn(run(net, config, requests, tx, stop.clone()));
        Self { status, stop, task }
    }

    pub fn status(&self) -> Status {
        self.status.borrow().clone()
    }

    /// Remove the forwards and stop.
    pub async fn stop(self) {
        self.stop.notify_one();
        let _ = self.task.await;
    }
}

/// What is in place, to renew and to remove.
enum Held {
    NatPmp {
        server: SocketAddr,
        granted: Vec<(Protocol, natpmp::Granted)>,
    },
    Upnp {
        gateway: igd_next::aio::Gateway<igd_next::aio::tokio::Tokio>,
        forwards: Vec<Forward>,
    },
}

async fn run(
    net: Net,
    config: Config,
    requests: Vec<Request>,
    tx: watch::Sender<Status>,
    stop: Arc<Notify>,
) {
    if !(config.natpmp || config.upnp) || requests.is_empty() {
        return;
    }
    // The router is this network's: after a change there is no way to it, not even to take
    // the forwards back. Their lease ends them.
    let generation = net.generation();
    let mut held: Option<Held> = None;
    loop {
        let attempt = net
            .hold_from(generation, attempt(&net, &config, &requests))
            .await;
        let wait = match attempt.unwrap_or_else(|changed| Err(Text::raw(changed))) {
            Ok((h, status)) => {
                tracing::info!(
                    method = ?status.method,
                    external = ?status.external_ip,
                    forwards = ?status.forwards,
                    "port forwards in place"
                );
                tx.send_replace(status);
                held = Some(h);
                LEASE / 2
            }
            Err(error) => {
                tracing::info!(%error, "no port forwards");
                if let Some(h) = held.take() {
                    let _ = net.hold_from(generation, release(&net, h)).await;
                }
                tx.send_replace(Status {
                    error: Some(error),
                    ..Status::default()
                });
                RETRY
            }
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = stop.notified() => break,
        }
    }
    if let Some(h) = held {
        let _ = net.hold_from(generation, release(&net, h)).await;
    }
    tx.send_replace(Status::default());
}

/// The router's IPv4 address: the bound interface's, or else the default gateway.
async fn gateway(net: &Net) -> Result<Ipv4Addr, Text> {
    if let Some(link) = net.state().link().map_err(Text::from)? {
        return link.gateway.ok_or_else(|| {
            text!(
                "{interface} has no router to ask",
                interface = link.interface
            )
        });
    }
    tokio::task::spawn_blocking(|| {
        netdev::get_default_gateway()
            .map_err(|e| text!("this machine's network has no router"; e))?
            .ipv4
            .first()
            .copied()
            .ok_or_else(|| text!("the router has no IPv4 address"))
    })
    .await
    .map_err(Text::raw)?
}

/// The address this machine reaches `peer` from.
async fn local_ip_towards(peer: IpAddr) -> Result<IpAddr, Text> {
    let s = tokio::net::UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], 0)))
        .await
        .map_err(Text::from)?;
    s.connect(SocketAddr::new(peer, 9))
        .await
        .map_err(Text::from)?;
    Ok(s.local_addr().map_err(Text::from)?.ip())
}

/// Make (or renew) every forward: NAT-PMP, then UPnP.
async fn attempt(net: &Net, config: &Config, requests: &[Request]) -> Result<(Held, Status), Text> {
    let mut errors = Vec::new();
    if config.natpmp {
        match try_natpmp(net, requests).await {
            Ok(r) => return Ok(r),
            Err(e) => errors.push(text!("NAT-PMP: {why}", why = e)),
        }
    }
    if config.upnp && net.is_bound() {
        errors.push(text!("UPnP isn't used while bound to a network interface"));
    } else if config.upnp {
        match try_upnp(config, requests).await {
            Ok(r) => return Ok(r),
            Err(e) => errors.push(text!("UPnP: {why}", why = e)),
        }
    }
    Err(apitorrent_text::in_a_row(errors))
}

async fn try_natpmp(net: &Net, requests: &[Request]) -> Result<(Held, Status), Text> {
    let gateway = gateway(net).await?;
    let server = SocketAddr::from((gateway, natpmp::PORT));
    let external = natpmp::external_address(net, server)
        .await
        .map_err(Text::from)?;
    let lease = u32::try_from(LEASE.as_secs()).unwrap_or(u32::MAX);
    let mut granted = Vec::new();
    for r in requests {
        let g = natpmp::map(net, server, r.protocol, r.port, r.port, lease)
            .await
            .map_err(|e| text!("port {port} ({protocol}) couldn\'t be forwarded", port = r.port, protocol = format!("{:?}", r.protocol).to_uppercase(); e))?;
        granted.push((r.protocol, g));
    }
    let status = Status {
        method: Some(Method::NatPmp),
        gateway: Some(gateway.into()),
        external_ip: Some(external.into()),
        forwards: granted
            .iter()
            .map(|(protocol, g)| Forward {
                protocol: *protocol,
                internal: g.internal,
                external: g.external,
            })
            .collect(),
        error: None,
    };
    Ok((Held::NatPmp { server, granted }, status))
}

async fn try_upnp(config: &Config, requests: &[Request]) -> Result<(Held, Status), Text> {
    use igd_next::PortMappingProtocol as P;
    let mut search = igd_next::SearchOptions::default();
    search.timeout = Some(UPNP_SEARCH);
    let gateway = igd_next::aio::tokio::search_gateway(search)
        .await
        .map_err(Text::raw)?;
    let local = local_ip_towards(gateway.addr.ip()).await?;
    let lease = u32::try_from(LEASE.as_secs()).unwrap_or(u32::MAX);
    let mut forwards = Vec::new();
    for r in requests {
        let protocol = match r.protocol {
            Protocol::Tcp => P::TCP,
            Protocol::Udp => P::UDP,
        };
        gateway
            .add_port(
                protocol,
                r.port,
                SocketAddr::new(local, r.port),
                lease,
                &config.description,
            )
            .await
            .map_err(|e| text!("port {port} ({protocol}) couldn\'t be forwarded", port = r.port, protocol = format!("{:?}", r.protocol).to_uppercase(); e))?;
        forwards.push(Forward {
            protocol: r.protocol,
            internal: r.port,
            external: r.port,
        });
    }
    let external_ip = gateway.get_external_ip().await.ok();
    let status = Status {
        method: Some(Method::Upnp),
        gateway: Some(gateway.addr.ip()),
        external_ip,
        forwards: forwards.clone(),
        error: None,
    };
    Ok((Held::Upnp { gateway, forwards }, status))
}

/// Remove forwards made earlier. Failures only log: the lease ends them anyway.
async fn release(net: &Net, held: Held) {
    match held {
        Held::NatPmp { server, granted } => {
            for (protocol, g) in granted {
                if let Err(e) = natpmp::map(net, server, protocol, g.internal, 0, 0).await {
                    tracing::debug!(error = %e, port = g.internal, "NAT-PMP removal failed");
                }
            }
        }
        Held::Upnp { gateway, forwards } => {
            for f in forwards {
                let protocol = match f.protocol {
                    Protocol::Tcp => igd_next::PortMappingProtocol::TCP,
                    Protocol::Udp => igd_next::PortMappingProtocol::UDP,
                };
                if let Err(e) = gateway.remove_port(protocol, f.external).await {
                    tracing::debug!(error = %e, port = f.external, "UPnP removal failed");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn off_does_nothing() {
        let m = PortMapper::start(
            Net::unbound(),
            Config {
                natpmp: false,
                upnp: false,
                description: "test".into(),
            },
            vec![Request {
                protocol: Protocol::Tcp,
                port: 1,
            }],
        );
        m.stop().await;
    }
}
