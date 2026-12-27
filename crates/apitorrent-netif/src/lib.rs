//! Sockets and name lookups for torrent traffic, which the user may bind to one network
//! interface: a VPN, usually.
//!
//! A [`Net`] is unbound, and then the system routes as it likes, or bound to an interface.
//! Bound, every socket it opens is both pinned to the device and bound to the interface's
//! own address, and names are looked up by asking DNS servers through the interface.
//!
//! **It fails closed.** While the interface is missing, down, or without an address, every
//! call here fails, and there is no other path. The engine looks at the interfaces every
//! [`WATCH_EVERY`], which is only how soon it notices: a pinned socket can't send once its
//! interface is gone, whatever this crate believes.
//!
//! A change of interface or address starts a new *generation*. Work from an earlier one is
//! abandoned ([`Net::hold`]), so a connection made before the change doesn't outlive it,
//! except to say goodbye.
//!
//! **Sockets aren't left to the system**, which would finish them over any interface:
//! [`Connection`] and [`Datagrams`] stay until the other side is done.

mod address;
mod connection;
mod dns;
mod gather;
mod halves;
mod interface;
mod pin;

use apitorrent_text::{Text, text};
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::{TcpSocket, TcpStream, UdpSocket};
use tokio::sync::watch;

pub use address::is_public;
pub use connection::{Connection, Datagrams, LateAnswer};
pub use halves::{ReceiveHalf, SendHalf};
pub use interface::{Interface, V6, interfaces, with_networks};

/// How often to look at the interfaces (see [`Net::refresh_from`]).
pub const WATCH_EVERY: Duration = Duration::from_secs(2);

/// How long one family's addresses have before the other's are tried too (RFC 8305).
const HEAD_START: Duration = Duration::from_millis(250);

/// What to bind to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// The interface's name (see [`Interface::name`]).
    pub interface: String,
    /// DNS servers to ask through it. Empty: the ones the system has for the interface.
    pub dns: Vec<IpAddr>,
}

/// An interface in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub interface: String,
    pub device: String,
    pub index: u32,
    pub loopback: bool,
    /// The address connections come from, per family. A family without one isn't used.
    pub v4: Option<Ipv4Addr>,
    pub v6: Option<Ipv6Addr>,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<IpAddr>,
}

impl Link {
    /// The address connections to one family come from.
    pub fn source(&self, v6: bool) -> Option<IpAddr> {
        if v6 {
            self.v6.map(IpAddr::V6)
        } else {
            self.v4.map(IpAddr::V4)
        }
    }

    /// The DNS servers that can be asked: those in a family the interface has an address in.
    pub fn dns_servers(&self) -> impl Iterator<Item = IpAddr> + '_ {
        self.dns
            .iter()
            .copied()
            .filter(|s| self.source(s.is_ipv6()).is_some())
    }

    /// Whether this is the same way out as `other`: the same device and addresses.
    fn same_way(&self, other: &Link) -> bool {
        (&self.device, self.index, self.v4, self.v6)
            == (&other.device, other.index, other.v4, other.v6)
    }
}

/// Why a bound interface can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// No interface has the name.
    Missing,
    /// It is there but turned off or disconnected.
    Off,
    /// It has no address to send from.
    NoAddress,
}

/// Where traffic goes right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Path {
    /// Not bound: the system decides.
    Any,
    Up(Link),
    Down {
        interface: String,
        why: Why,
    },
    /// Nothing may use it now, whatever the interface does (see [`Net::set_in_use`]).
    Standby,
    /// Another network, inside something else's connections (see [`Net::overlay`]).
    Overlay,
}

impl Path {
    /// Whether traffic can go this way.
    pub fn is_up(&self) -> bool {
        matches!(self, Path::Any | Path::Up(_) | Path::Overlay)
    }

    /// Whether this is the same way out as `other`.
    fn same_way(&self, other: &Path) -> bool {
        match (self, other) {
            (Path::Up(a), Path::Up(b)) => a.same_way(b),
            (a, b) => a == b,
        }
    }
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Path::Any => f.write_str("any interface"),
            Path::Up(l) => write!(f, "{} is up", l.interface),
            Path::Standby => f.write_str("this network interface isn't used now"),
            Path::Overlay => f.write_str("only peers of another network are reached this way"),
            Path::Down { interface, why } => match why {
                Why::Missing => write!(f, "there is no network interface {interface}"),
                Why::Off => write!(f, "the network interface {interface} is down"),
                Why::NoAddress => write!(f, "the network interface {interface} has no address"),
            },
        }
    }
}

/// A [`Path`], numbered: a new way out gets a new generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub generation: u64,
    pub path: Path,
}

impl State {
    /// The link to use: `None` when unbound, an error while the interface is down, and always
    /// for an overlay, which has no sockets of its own.
    pub fn link(&self) -> io::Result<Option<&Link>> {
        match &self.path {
            Path::Any => Ok(None),
            Path::Up(l) => Ok(Some(l)),
            down @ (Path::Down { .. } | Path::Standby | Path::Overlay) => {
                Err(io::Error::new(io::ErrorKind::NetworkDown, down.to_string()))
            }
        }
    }
}

/// The network changed under a piece of work, which was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Changed;

impl fmt::Display for Changed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the network interface changed")
    }
}

impl std::error::Error for Changed {}

impl From<Changed> for io::Error {
    fn from(c: Changed) -> Self {
        io::Error::new(io::ErrorKind::NetworkDown, c)
    }
}

/// What the user and the session want of a [`Net`].
struct Wanted {
    binding: Option<Binding>,
    in_use: bool,
    /// For good: see [`Net::stop`].
    stopped: bool,
}

struct Inner {
    wanted: Mutex<Wanted>,
    /// The interface as it is, also while on standby.
    seen: watch::Sender<Path>,
    state: watch::Sender<State>,
    /// The resolver, and the generation and servers it was made for.
    resolver: Mutex<Option<(u64, Vec<IpAddr>, dns::LinkResolver)>>,
}

/// Where torrent traffic goes. Clones share one binding.
#[derive(Clone)]
pub struct Net {
    inner: Arc<Inner>,
}

impl fmt::Debug for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Net")
            .field(&*self.inner.state.borrow())
            .finish()
    }
}

/// Whether both are one: two bound to the same interface aren't.
impl PartialEq for Net {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for Net {}

impl Default for Net {
    fn default() -> Self {
        Self::unbound()
    }
}

impl Net {
    pub fn unbound() -> Self {
        Self::with_path(None, Path::Any)
    }

    /// For a network that isn't reached through sockets of ours, but inside the connections of
    /// something else: a router for I2P, say. It has generations and a standby like any other,
    /// but **every socket and name lookup here is refused**, up or not. So work that belongs on
    /// that network can't end up on the ordinary one.
    pub fn overlay() -> Self {
        Self::with_path(None, Path::Overlay)
    }

    /// Bound to an interface, as it is now. Reads the system's tables.
    pub fn bound(binding: Binding) -> Self {
        let path = find(&binding, &interfaces(), None);
        Self::with_path(Some(binding), path)
    }

    fn with_path(binding: Option<Binding>, path: Path) -> Self {
        Self {
            inner: Arc::new(Inner {
                wanted: Mutex::new(Wanted {
                    binding,
                    in_use: true,
                    stopped: false,
                }),
                seen: watch::Sender::new(path.clone()),
                state: watch::Sender::new(State {
                    generation: 0,
                    path,
                }),
                resolver: Mutex::new(None),
            }),
        }
    }

    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.inner
            .wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Bind to another interface, or to none. In force when it returns. Reads the system's
    /// tables.
    pub fn set(&self, binding: Option<Binding>) {
        if self.wanted().binding != binding {
            self.set_from(binding, &interfaces());
        }
    }

    /// [`set`](Self::set), given the machine's interfaces.
    pub fn set_from(&self, binding: Option<Binding>, all: &[Interface]) {
        let mut wanted = self.wanted();
        wanted.binding = binding;
        self.look(&wanted, all);
    }

    /// Look at the interface again. Reads the system's tables.
    pub fn refresh(&self) {
        self.refresh_from(&interfaces());
    }

    /// [`refresh`](Self::refresh), given the machine's interfaces.
    pub fn refresh_from(&self, all: &[Interface]) {
        let wanted = self.wanted();
        self.look(&wanted, all);
    }

    /// Put it on standby, or in use again. On standby every call here fails, as while the
    /// interface is down, but [`seen`](Self::seen) still says how the interface is. In force
    /// when it returns.
    pub fn set_in_use(&self, in_use: bool) {
        let mut wanted = self.wanted();
        wanted.in_use = in_use;
        self.apply(&wanted);
    }

    /// Put it on standby for good, whatever is asked of it later. For the end of the program:
    /// what is under way is dropped and nothing new begins, while the sockets stay for what is
    /// still to arrive (see [`Datagrams`] and [`Connection`]).
    pub fn stop(&self) {
        let mut wanted = self.wanted();
        wanted.stopped = true;
        self.apply(&wanted);
    }

    /// Update the path from the system. The caller holds the lock, so an older look can't
    /// replace a newer one.
    fn look(&self, wanted: &Wanted, all: &[Interface]) {
        let now = self.seen();
        let path = match &wanted.binding {
            _ if now == Path::Overlay => now,
            None => Path::Any,
            Some(b) => {
                let before = match &now {
                    Path::Up(l) if l.interface == b.interface => Some(l),
                    _ => None,
                };
                find(b, all, before)
            }
        };
        self.inner.seen.send_if_modified(|seen| {
            let changed = *seen != path;
            seen.clone_from(&path);
            changed
        });
        self.apply(wanted);
    }

    /// Use the interface as it was last seen, or don't. The caller holds the lock.
    fn apply(&self, wanted: &Wanted) {
        let path = if wanted.in_use && !wanted.stopped {
            self.seen()
        } else {
            Path::Standby
        };
        self.inner.state.send_if_modified(|s| {
            if s.path == path {
                return false;
            }
            if !s.path.same_way(&path) {
                s.generation += 1;
                tracing::info!(from = %s.path, to = %path, "the network path changed");
            }
            s.path = path;
            true
        });
    }

    /// Start a new generation on the same path: everything made before is dropped.
    pub fn renew(&self) {
        self.inner.state.send_modify(|s| s.generation += 1);
    }

    /// The interface as it is, also while this is on standby.
    pub fn seen(&self) -> Path {
        self.inner.seen.borrow().clone()
    }

    pub fn state(&self) -> State {
        self.inner.state.borrow().clone()
    }

    pub fn path(&self) -> Path {
        self.inner.state.borrow().path.clone()
    }

    pub fn generation(&self) -> u64 {
        self.inner.state.borrow().generation
    }

    /// Follow the state.
    pub fn subscribe(&self) -> watch::Receiver<State> {
        self.inner.state.subscribe()
    }

    /// Whether an interface is set, up or not.
    pub fn is_bound(&self) -> bool {
        self.wanted().binding.is_some()
    }

    /// Run `work`, unless the network changes first: then it is dropped, with whatever
    /// connections it holds.
    pub async fn hold<F: Future>(&self, work: F) -> Result<F::Output, Changed> {
        self.hold_from(self.generation(), work).await
    }

    /// [`hold`](Self::hold) for work that began in `generation`.
    pub async fn hold_from<F: Future>(
        &self,
        generation: u64,
        work: F,
    ) -> Result<F::Output, Changed> {
        tokio::select! {
            // A change first, so work that finished after one doesn't count.
            biased;
            () = self.left(generation) => Err(Changed),
            out = work => Ok(out),
        }
    }

    /// Wait until the interface can be used. Unbound, that is always.
    pub async fn up(&self) {
        // The sender lives in `self`, so this only ends when it is up.
        let _ = self
            .subscribe()
            .wait_for(|s| s.path.is_up())
            .await
            .map(drop);
    }

    /// Whether the interface can be used now, or none is set.
    pub fn is_up(&self) -> bool {
        self.inner.state.borrow().path.is_up()
    }

    /// Wait until `generation` is over.
    pub async fn left(&self, generation: u64) {
        let mut state = self.subscribe();
        // The sender lives in `self`, so this only ends on a change.
        let _ = state
            .wait_for(|s| s.generation != generation)
            .await
            .map(drop);
    }

    /// Pin a socket that isn't bound to an address yet. Does nothing when unbound.
    pub fn pin(&self, socket: &Socket, v6: bool) -> io::Result<()> {
        match self.state().link()? {
            Some(l) => pin::pin(socket, v6, l),
            None => Ok(()),
        }
    }

    /// Pin a connection a listener of this network accepted. (Linux does so itself, and
    /// refuses to have it done twice.)
    pub fn accepted(&self, stream: &TcpStream) -> io::Result<()> {
        if cfg!(target_os = "linux") {
            return Ok(());
        }
        let v6 = stream.local_addr()?.is_ipv6();
        self.pin(&socket2::SockRef::from(stream), v6)
    }

    /// The addresses to listen on, for a listener configured to use `wanted`. Bound, that
    /// is the interface's own address in each family `wanted` covers; an address `wanted`
    /// names that isn't the interface's is left out.
    pub fn listen_on(&self, wanted: &[SocketAddr]) -> io::Result<Vec<SocketAddr>> {
        let state = self.state();
        let Some(link) = state.link()? else {
            return Ok(wanted.to_vec());
        };
        let mut out: Vec<SocketAddr> = Vec::new();
        for w in wanted {
            let Some(ip) = link.source(w.is_ipv6()) else {
                continue;
            };
            let addr = SocketAddr::new(ip, w.port());
            if (w.ip().is_unspecified() || w.ip() == ip) && !out.contains(&addr) {
                out.push(addr);
            }
        }
        Ok(out)
    }

    /// Open a TCP connection.
    pub async fn connect(&self, to: SocketAddr) -> io::Result<Connection> {
        let state = self.state();
        let Some(link) = state.link()? else {
            return TcpStream::connect(to).await.map(Connection::unbound);
        };
        // `::ffff:1.2.3.4` is an IPv4 address, and goes out as one.
        let to = SocketAddr::new(to.ip().to_canonical(), to.port());
        let local = source(link, to.is_ipv6())?;
        if to.ip().is_loopback() && !link.loopback {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                text!(
                    "{ip} is this machine, which can't be reached through {interface}",
                    ip = to.ip(),
                    interface = link.interface
                ),
            ));
        }
        let socket = open(SocketAddr::new(local, 0), Type::STREAM, Some(link))?;
        let connecting = Connection::open(self, TcpSocket::from_std_stream(socket.into()), to);
        self.hold_from(state.generation, connecting).await?
    }

    /// Open a TCP connection to a name, trying its addresses in turn.
    pub async fn connect_host(&self, host: &str, port: u16) -> io::Result<Connection> {
        let mut failed = None;
        for addr in self.resolve(host, port).await? {
            match self.connect(addr).await {
                Ok(s) => return Ok(s),
                Err(e) => failed = Some(e),
            }
        }
        Err(failed.unwrap_or_else(|| no_address(host)))
    }

    /// Open a TCP connection to one of `addrs`, a name's addresses: those of the first one's
    /// family in turn, and the other family's beside them after [`HEAD_START`]. Each address
    /// gets its family's share of `within`.
    pub async fn connect_any(
        &self,
        addrs: &[SocketAddr],
        within: Duration,
    ) -> io::Result<Connection> {
        let first = addrs.first().is_some_and(SocketAddr::is_ipv6);
        let (one, other): (Vec<SocketAddr>, Vec<SocketAddr>) =
            addrs.iter().partition(|a| a.is_ipv6() == first);
        let nothing = other.is_empty();
        let one = self.connect_in_turn(one, within);
        let other = async {
            tokio::time::sleep(HEAD_START).await;
            self.connect_in_turn(other, within).await
        };
        if nothing {
            return one.await;
        }
        tokio::pin!(one, other);
        tokio::select! {
            done = &mut one => match done {
                Err(e) => other.await.map_err(|_| e),
                done => done,
            },
            done = &mut other => match done {
                Err(_) => one.await,
                done => done,
            },
        }
    }

    async fn connect_in_turn(
        &self,
        addrs: Vec<SocketAddr>,
        within: Duration,
    ) -> io::Result<Connection> {
        let each = within / u32::try_from(addrs.len().max(1)).unwrap_or(u32::MAX);
        let mut failed = io::Error::from(io::ErrorKind::AddrNotAvailable);
        for addr in addrs {
            match tokio::time::timeout(each, self.connect(addr)).await {
                Ok(Ok(connection)) => return Ok(connection),
                Ok(Err(e)) => failed = e,
                Err(_) => failed = io::ErrorKind::TimedOut.into(),
            }
        }
        Err(failed)
    }

    /// A UDP socket for talking to one family, on a port the system picks.
    pub fn udp(&self, v6: bool) -> io::Result<Datagrams> {
        self.udp_on(v6, 0)
    }

    /// [`udp`](Self::udp) on a port of the caller's choice.
    pub fn udp_on(&self, v6: bool, port: u16) -> io::Result<Datagrams> {
        let state = self.state();
        let link = state.link()?;
        let local = match link {
            Some(l) => source(l, v6)?,
            None if v6 => Ipv6Addr::UNSPECIFIED.into(),
            None => Ipv4Addr::UNSPECIFIED.into(),
        };
        open_udp(SocketAddr::new(local, port), link)
    }

    /// A UDP socket bound to `local`, an address from [`listen_on`](Self::listen_on).
    pub fn udp_at(&self, local: SocketAddr) -> io::Result<Datagrams> {
        open_udp(local, self.state().link()?)
    }

    /// The addresses of `host`, in the order to try them. Bound, only the families the
    /// interface has an address in, and given up when the network changes.
    pub async fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        if is_i2p_host(host) {
            return Err(io::Error::other(only_over_i2p()));
        }
        let state = self.state();
        let Some(link) = state.link()? else {
            return Ok(tokio::net::lookup_host((host, port)).await?.collect());
        };
        let ips = if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
            vec![ip.to_canonical()]
        } else {
            let resolver = self.resolver(state.generation, link)?;
            self.hold_from(state.generation, Box::pin(resolver.lookup(host)))
                .await??
        };
        let out: Vec<SocketAddr> = ips
            .into_iter()
            .filter(|ip| link.source(ip.is_ipv6()).is_some())
            .map(|ip| SocketAddr::new(ip, port))
            .collect();
        if out.is_empty() {
            return Err(no_address(host));
        }
        Ok(out)
    }

    /// The resolver for the link, made once per generation and list of servers.
    fn resolver(&self, generation: u64, link: &Link) -> io::Result<dns::LinkResolver> {
        let mut slot = self
            .inner
            .resolver
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((g, servers, r)) = &*slot
            && *g == generation
            && *servers == link.dns
        {
            return Ok(r.clone());
        }
        // It gets this link alone rather than `self`, which holds it: a resolver with
        // `self` in it would keep both alive for ever.
        let fixed = Net::with_path(None, Path::Up(link.clone()));
        let made = dns::LinkResolver::new(fixed, link)?;
        *slot = Some((generation, link.dns.clone(), made.clone()));
        Ok(made)
    }
}

/// Why an I2P name gets no connection on the ordinary network.
pub fn only_over_i2p() -> Text {
    text!("an I2P address, which can only be reached over I2P")
}

/// Whether a host name is an I2P name. Only an I2P router can look those up. A DNS server
/// couldn't, and would learn what somebody here is after, so none is ever asked, and nor is a
/// proxy.
pub fn is_i2p_host(host: &str) -> bool {
    const SUFFIX: &str = ".i2p";
    let host = host.strip_suffix('.').unwrap_or(host);
    let at = host.len().checked_sub(SUFFIX.len());
    at.and_then(|at| host.get(at..))
        .is_some_and(|end| end.eq_ignore_ascii_case(SUFFIX))
}

fn no_address(host: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        text!("{host} has no address that can be reached", host),
    )
}

/// The address to send from to one family, or why there is none.
fn source(link: &Link, v6: bool) -> io::Result<IpAddr> {
    link.source(v6).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            text!(
                "the network interface {interface} has no {v4} address",
                interface = link.interface,
                v4 = if v6 { "IPv6" } else { "IPv4" }
            ),
        )
    })
}

/// A non-blocking socket pinned to `link` (when bound) and bound to `local`. IPv6 sockets
/// are IPv6-only, the same on every system.
fn open(local: SocketAddr, kind: Type, link: Option<&Link>) -> io::Result<Socket> {
    let protocol = if kind == Type::STREAM {
        Protocol::TCP
    } else {
        Protocol::UDP
    };
    let socket = Socket::new(Domain::for_address(local), kind, Some(protocol))?;
    if local.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    if let Some(l) = link {
        pin::pin(&socket, local.is_ipv6(), l)?;
    }
    socket.set_nonblocking(true)?;
    socket.bind(&local.into())?;
    Ok(socket)
}

/// [`open`] for UDP. A socket dropped a moment ago makes room for it.
fn open_udp(local: SocketAddr, link: Option<&Link>) -> io::Result<Datagrams> {
    let socket = match open(local, Type::DGRAM, link) {
        Err(e) if e.kind() == io::ErrorKind::AddrInUse && connection::release(local.port()) => {
            open(local, Type::DGRAM, link)?
        }
        opened => opened?,
    };
    UdpSocket::from_std(socket.into()).map(|s| Datagrams::new(s, link.is_some()))
}

/// Where `binding` leads, given the machine's interfaces. `before`: the link in use, whose
/// addresses are kept while they last.
fn find(binding: &Binding, all: &[Interface], before: Option<&Link>) -> Path {
    let down = |why| Path::Down {
        interface: binding.interface.clone(),
        why,
    };
    let Some(i) = all.iter().find(|i| i.is(&binding.interface)) else {
        return down(Why::Missing);
    };
    if !i.up {
        return down(Why::Off);
    }
    let v4 = i.pick_v4(before.and_then(|l| l.v4));
    let v6 = i.pick_v6(before.and_then(|l| l.v6));
    if v4.is_none() && v6.is_none() {
        return down(Why::NoAddress);
    }
    Path::Up(Link {
        interface: binding.interface.clone(),
        device: i.device.clone(),
        index: i.index,
        loopback: i.loopback,
        v4,
        v6,
        gateway: i.gateway,
        dns: if binding.dns.is_empty() {
            i.dns.clone()
        } else {
            binding.dns.clone()
        },
    })
}

#[cfg(test)]
mod tests;
