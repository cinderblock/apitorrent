//! The port, and which connection each of its datagrams is for.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use apitorrent_netif::is_public;
use tokio::sync::{mpsc, oneshot, watch};

use crate::Error;
use crate::stun::{Class, Message, Transaction, request};

/// Connections and offers one hub holds. Callers have lower limits of their own.
const MAX_SEATS: usize = 2_000;

/// Datagrams queued for one connection; more are dropped, as by a full socket buffer.
const QUEUE: usize = 512;

/// Checks of ours that one connection may still have an answer to.
const MAX_TRANSACTIONS: usize = 128;

/// Addresses one connection may hold. It uses one, and may move to another.
const MAX_ADDRESSES: usize = 16;

/// How often a STUN server is asked again, and how often in all.
const STUN_RETRY: Duration = Duration::from_millis(500);
const STUN_TRIES: u32 = 6;

/// How long a connection that is still being made may take until the other side can be told that
/// it won't be.
const GOODBYE: Duration = Duration::from_millis(400);

/// How much longer the port waits for its connections' goodbyes when it closes: each is sent a few
/// times.
const GOODBYES_SENT: Duration = Duration::from_millis(200);

/// A send under way.
pub type Sending<'a> = Pin<Box<dyn Future<Output = io::Result<()>> + Send + 'a>>;

/// How datagrams leave: from the port whose incoming ones go to [`Hub::receive`].
pub trait Port: fmt::Debug + Send + Sync + 'static {
    fn send<'a>(&'a self, datagram: &'a [u8], to: SocketAddr) -> Sending<'a>;

    /// Whether it can send over IPv4 (`false`) or IPv6 (`true`).
    fn carries(&self, v6: bool) -> bool;
}

/// Where the other side may find us, and where we may look for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// Our addresses, to put in an offer or answer. The other side learns these and no
    /// others. With none, it can still be reached, if it is reachable itself.
    pub addresses: Vec<SocketAddr>,
    /// Addresses of the other side that aren't on the internet are fine: it is on this
    /// machine or in its network, and so is whoever introduced it.
    pub local: bool,
}

/// Where a connection may send. Loopback and the local network only with [`Reach::local`].
pub(crate) fn may_try(ip: IpAddr, local: bool) -> bool {
    if is_public(ip) {
        return true;
    }
    local
        && match ip.to_canonical() {
            IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
            IpAddr::V6(ip) => ip == Ipv6Addr::LOCALHOST || ip.is_unique_local(),
        }
}

pub(crate) struct Datagram {
    pub from: SocketAddr,
    pub bytes: Vec<u8>,
    pub at: Instant,
}

type SeatId = u64;

struct Entry {
    queue: mpsc::Sender<Datagram>,
    /// Whether it is more than an offer or an answer: the other side may be sending to us.
    started: bool,
    ufrag: String,
    transactions: VecDeque<Transaction>,
    addresses: Vec<SocketAddr>,
}

/// A question to a STUN server: whom we asked, and who waits.
struct Query {
    server: SocketAddr,
    answer: oneshot::Sender<SocketAddr>,
}

#[derive(Default)]
struct Table {
    closed: bool,
    off: bool,
    next: SeatId,
    seats: HashMap<SeatId, Entry>,
    by_ufrag: HashMap<String, SeatId>,
    by_transaction: HashMap<Transaction, SeatId>,
    /// The connection an address belongs to. DTLS says nothing about whose it is, so an
    /// address has one connection at a time.
    by_address: HashMap<SocketAddr, SeatId>,
    queries: HashMap<Transaction, Query>,
}

impl Table {
    /// Whether anything may be started.
    fn open(&self) -> Result<(), Error> {
        if self.closed || self.off {
            return Err(Error::PortClosed);
        }
        Ok(())
    }

    /// End everything. Dropping an entry drops the queue its connection reads, which ends it.
    fn end(&mut self, how: impl FnOnce(&mut Self)) {
        *self = Self {
            closed: self.closed,
            off: self.off,
            next: self.next,
            ..Self::default()
        };
        how(self);
    }
}

type Allowed = Box<dyn Fn(IpAddr) -> bool + Send + Sync>;

struct Inner {
    port: Arc<dyn Port>,
    allowed: Allowed,
    table: Mutex<Table>,
    leaving: watch::Sender<bool>,
    goodbye: Duration,
}

/// The WebRTC connections of one UDP port. Clones are the same hub.
#[derive(Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

impl fmt::Debug for Hub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hub")
            .field("port", &self.inner.port)
            .field("connections", &self.table().seats.len())
            .finish_non_exhaustive()
    }
}

impl Hub {
    /// `allowed` is asked about every address before anything is sent to it, and about every
    /// datagram's: a blocklist, which may change while the hub is in use.
    pub fn new(
        port: Arc<dyn Port>,
        allowed: impl Fn(IpAddr) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self::with_goodbye(port, allowed, GOODBYE)
    }

    /// [`new`](Self::new), where a connection that is still being made may take `goodbye` until the
    /// other side can be told that it won't be. By default that is short, so that closing the port
    /// is quick, and a slow machine may not make it.
    pub fn with_goodbye(
        port: Arc<dyn Port>,
        allowed: impl Fn(IpAddr) -> bool + Send + Sync + 'static,
        goodbye: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                port,
                allowed: Box::new(allowed),
                table: Mutex::default(),
                leaving: watch::Sender::new(false),
                goodbye,
            }),
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        self.inner
            .table
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn allows(&self, ip: IpAddr) -> bool {
        (self.inner.allowed)(ip.to_canonical())
    }

    pub(crate) fn goodbye(&self) -> Duration {
        self.inner.goodbye
    }

    pub(crate) fn carries(&self, v6: bool) -> bool {
        self.inner.port.carries(v6)
    }

    /// Connections open, being made, and offered.
    pub fn len(&self) -> usize {
        self.table().seats.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// End every connection, now and from now on.
    pub fn close(&self) {
        self.table().end(|t| t.closed = true);
    }

    /// [`close`](Self::close), once the other sides were told, so that they don't go on sending to
    /// a port nobody has. Takes a moment at most.
    pub async fn leave(&self) {
        {
            let mut table = self.table();
            table.closed = true;
            table.seats.retain(|_, entry| entry.started);
        }
        // Each connection says goodbye and gives up its place.
        self.inner.leaving.send_replace(true);
        let all_gone = async {
            while !self.is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let _ = tokio::time::timeout(self.goodbye() + GOODBYES_SENT, all_gone).await;
        self.close();
    }

    /// Wait until the port is about to close (see [`leave`](Self::leave)).
    pub(crate) async fn left(&self) {
        let mut leaving = self.inner.leaving.subscribe();
        // The sender is ours too, so it isn't gone.
        let _ = leaving.wait_for(|leaving| *leaving).await;
    }

    /// Turned off, every connection ends, every offer is taken back, and nothing is sent or
    /// started until it is turned on again. It starts on.
    pub fn set_on(&self, on: bool) {
        let mut table = self.table();
        if on {
            table.off = false;
        } else {
            table.end(|t| t.off = true);
        }
    }

    /// Take a datagram that arrived on the port. Returns whether it was one of ours.
    pub fn receive(&self, bytes: Vec<u8>, from: SocketAddr) -> bool {
        let from = canonical(from);
        let mut table = self.table();
        let seat = if let Some(message) = Message::parse(&bytes) {
            match message.class {
                Class::Request => message
                    .receiver()
                    .and_then(|ufrag| table.by_ufrag.get(ufrag))
                    .copied(),
                Class::Answer => {
                    if let Some(query) = table.queries.get(&message.transaction) {
                        if query.server == from
                            && let Some(address) = message.mapped_address()
                            && let Some(query) = table.queries.remove(&message.transaction)
                        {
                            let _ = query.answer.send(address);
                        }
                        return true;
                    }
                    table.by_transaction.get(&message.transaction).copied()
                }
            }
        } else if is_dtls(&bytes) {
            table.by_address.get(&from).copied()
        } else {
            return false;
        };
        if let Some(entry) = seat.and_then(|id| table.seats.get(&id))
            && from.port() != 0
            && self.allows(from.ip())
        {
            let at = Instant::now();
            let _ = entry.queue.try_send(Datagram { from, bytes, at });
        }
        true
    }

    pub(crate) fn seat(&self, ufrag: &str) -> Result<(Seat, mpsc::Receiver<Datagram>), Error> {
        let (queue, datagrams) = mpsc::channel(QUEUE);
        let mut table = self.table();
        table.open()?;
        if table.seats.len() >= MAX_SEATS || table.by_ufrag.contains_key(ufrag) {
            return Err(Error::TooMany);
        }
        let id = table.next;
        table.next += 1;
        table.by_ufrag.insert(ufrag.to_owned(), id);
        table.seats.insert(
            id,
            Entry {
                queue,
                started: false,
                ufrag: ufrag.to_owned(),
                transactions: VecDeque::new(),
                addresses: Vec::new(),
            },
        );
        drop(table);
        let hub = self.clone();
        Ok((Seat { hub, id }, datagrams))
    }

    /// Ask a STUN server what address our port has out there.
    pub async fn ask(&self, server: SocketAddr) -> Result<SocketAddr, Error> {
        let server = canonical(server);
        let (answer, mut answered) = oneshot::channel();
        let transaction: Transaction = rand::random();
        {
            let mut table = self.table();
            table.open()?;
            table.queries.insert(transaction, Query { server, answer });
        }
        let _forget = Forget(self, transaction);
        for _ in 0..STUN_TRIES {
            if !self.table().queries.contains_key(&transaction) {
                return Err(Error::PortClosed);
            }
            self.inner.port.send(&request(transaction), server).await?;
            match tokio::time::timeout(STUN_RETRY, &mut answered).await {
                Ok(Ok(address)) => return Ok(canonical(address)),
                Ok(Err(_)) => return Err(Error::PortClosed),
                Err(_) => {}
            }
        }
        Err(Error::Timeout)
    }
}

/// Removes a query that nobody waits for any more.
struct Forget<'a>(&'a Hub, Transaction);

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        self.0.table().queries.remove(&self.1);
    }
}

fn canonical(addr: SocketAddr) -> SocketAddr {
    SocketAddr::new(addr.ip().to_canonical(), addr.port())
}

/// DTLS 1.2 records, the version we insist on: one of its content types, and the version that
/// 1.0 (in a first hello) and 1.2 both start with.
fn is_dtls(bytes: &[u8]) -> bool {
    matches!(bytes, [20..=23, 0xfe, ..])
}

/// A connection's place in the hub, given up when dropped.
pub(crate) struct Seat {
    hub: Hub,
    id: SeatId,
}

impl fmt::Debug for Seat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Seat").field(&self.id).finish()
    }
}

impl Seat {
    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    /// Both sides know of each other now, and may send.
    pub fn start(&self) {
        if let Some(entry) = self.hub.table().seats.get_mut(&self.id) {
            entry.started = true;
        }
    }

    /// Make an address this connection's, which has just proved it is. `false` when it is
    /// another's, or this one has too many.
    pub fn claim(&self, address: SocketAddr) -> bool {
        let mut table = self.hub.table();
        if let Some(owner) = table.by_address.get(&address) {
            return *owner == self.id;
        }
        let Some(entry) = table.seats.get_mut(&self.id) else {
            return false;
        };
        if entry.addresses.len() >= MAX_ADDRESSES {
            return false;
        }
        entry.addresses.push(address);
        table.by_address.insert(address, self.id);
        true
    }

    /// Send a datagram of this connection. The answer to a check comes back to it. Nothing goes
    /// once the hub has ended it, not even a goodbye.
    pub async fn send(&self, bytes: &[u8], to: SocketAddr) {
        if !self.hub.allows(to.ip()) {
            return;
        }
        let asks = Message::parse(bytes).filter(|m| m.class == Class::Request);
        {
            let mut table = self.hub.table();
            let Some(entry) = table.seats.get_mut(&self.id) else {
                return;
            };
            if let Some(message) = asks
                && !entry.transactions.contains(&message.transaction)
            {
                entry.transactions.push_back(message.transaction);
                let old = (entry.transactions.len() > MAX_TRANSACTIONS)
                    .then(|| entry.transactions.pop_front())
                    .flatten();
                if let Some(old) = old {
                    table.by_transaction.remove(&old);
                }
                table.by_transaction.insert(message.transaction, self.id);
            }
        }
        // A datagram that can't leave is as good as lost on the way, and ICE notices.
        if let Err(error) = self.hub.inner.port.send(bytes, to).await {
            tracing::trace!(%error, "WebRTC datagram not sent");
        }
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut table = self.hub.table();
        let Some(entry) = table.seats.remove(&self.id) else {
            return;
        };
        table.by_ufrag.remove(&entry.ufrag);
        for transaction in &entry.transactions {
            table.by_transaction.remove(transaction);
        }
        for address in &entry.addresses {
            table.by_address.remove(address);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stun::tests::message;

    /// Keeps what is sent.
    #[derive(Debug, Default)]
    struct Kept(Mutex<Vec<(Vec<u8>, SocketAddr)>>);

    impl Port for Kept {
        fn send<'a>(&'a self, datagram: &'a [u8], to: SocketAddr) -> Sending<'a> {
            self.0.lock().unwrap().push((datagram.to_vec(), to));
            Box::pin(std::future::ready(Ok(())))
        }

        fn carries(&self, v6: bool) -> bool {
            !v6
        }
    }

    const PEER: &str = "198.51.100.7:5000";

    fn hub() -> (Hub, Arc<Kept>) {
        let port = Arc::new(Kept::default());
        let blocked: IpAddr = "203.0.113.66".parse().unwrap();
        (Hub::new(port.clone(), move |ip| ip != blocked), port)
    }

    fn check_for(name: &str) -> Vec<u8> {
        message(1, &[(6, format!("{name}:them").as_bytes())])
    }

    const HELLO: [u8; 3] = [22, 0xfe, 0xfd];

    #[test]
    fn only_public_addresses_are_tried_unless_local_ones_may_be() {
        for (ip, public, local) in [
            ("1.1.1.1", true, true),
            ("2606:4700::1", true, true),
            ("192.168.1.1", false, true),
            ("127.0.0.1", false, true),
            ("::ffff:10.0.0.1", false, true),
            ("::1", false, true),
            ("fd00::1", false, true),
            ("100.64.0.1", false, false),
            ("239.1.1.1", false, false),
            ("ff02::1", false, false),
            ("0.0.0.0", false, false),
        ] {
            let addr = ip.parse().unwrap();
            assert_eq!(may_try(addr, false), public, "{ip}");
            assert_eq!(may_try(addr, true), local, "{ip}");
        }
    }

    #[test]
    fn a_check_goes_to_the_one_it_names() {
        let (hub, _) = hub();
        let (_a, mut to_a) = hub.seat("aaaa").unwrap();
        let (_b, mut to_b) = hub.seat("bbbb").unwrap();
        let from = PEER.parse().unwrap();
        assert!(hub.receive(check_for("bbbb"), from));
        assert_eq!(to_b.try_recv().unwrap().from, from);
        assert!(to_a.try_recv().is_err());
        // Nobody's, but not another protocol's either.
        assert!(hub.receive(check_for("cccc"), from));
        assert!(!hub.receive(b"d1:ad2:id20:".to_vec(), from));
        assert!(hub.seat("aaaa").is_err());
    }

    #[test]
    fn an_address_has_one_connection() {
        let (hub, _) = hub();
        let (a, mut to_a) = hub.seat("aaaa").unwrap();
        let (b, mut to_b) = hub.seat("bbbb").unwrap();
        let from = PEER.parse().unwrap();
        assert!(hub.receive(HELLO.to_vec(), from));
        assert!(to_a.try_recv().is_err());
        assert!(a.claim(from));
        assert!(a.claim(from));
        assert!(!b.claim(from));
        assert!(hub.receive(HELLO.to_vec(), from));
        assert!(to_a.try_recv().is_ok());
        assert!(to_b.try_recv().is_err());
        drop(a);
        assert!(b.claim(from));
        assert_eq!(hub.len(), 1);
    }

    #[test]
    fn blocked_addresses_are_not_heard() {
        let (hub, _) = hub();
        let (_a, mut to_a) = hub.seat("aaaa").unwrap();
        for from in ["203.0.113.66:5000", "[::ffff:203.0.113.66]:5000"] {
            assert!(hub.receive(check_for("aaaa"), from.parse().unwrap()));
            assert!(to_a.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn answers_come_back_to_the_asker_and_blocked_addresses_get_nothing() {
        let (hub, port) = hub();
        let (a, mut to_a) = hub.seat("aaaa").unwrap();
        a.send(&request([1; 12]), "203.0.113.66:1".parse().unwrap())
            .await;
        assert!(port.0.lock().unwrap().is_empty());
        a.send(&request([7; 12]), PEER.parse().unwrap()).await;
        assert!(hub.receive(message(0x0101, &[]), PEER.parse().unwrap()));
        assert!(to_a.try_recv().is_ok());
        drop(a);
        let table = hub.table();
        assert!(table.by_transaction.is_empty() && table.by_ufrag.is_empty());
    }

    #[tokio::test]
    async fn asks_a_server_for_our_address() {
        let (hub, port) = hub();
        let server: SocketAddr = PEER.parse().unwrap();
        let asking = tokio::spawn({
            let hub = hub.clone();
            async move { hub.ask(server).await }
        });
        let asked = loop {
            tokio::task::yield_now().await;
            if let Some((bytes, _)) = port.0.lock().unwrap().first() {
                break bytes.clone();
            }
        };
        let mapped: &[u8] = &[0, 1, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43];
        let mut answer = message(0x0101, &[(0x20, mapped)]);
        answer[8..20].copy_from_slice(&asked[8..20]);
        // Only the server's own answer counts.
        assert!(hub.receive(answer.clone(), "198.51.100.8:5000".parse().unwrap()));
        assert!(hub.receive(answer, server));
        let got = asking.await.unwrap().unwrap();
        assert_eq!(got, "192.0.2.1:32853".parse().unwrap());
        assert!(hub.table().queries.is_empty());
    }

    #[tokio::test]
    async fn off_nothing_is_sent_or_started() {
        let (hub, port) = hub();
        let (a, mut to_a) = hub.seat("aaaa").unwrap();
        let to: SocketAddr = PEER.parse().unwrap();
        a.send(&HELLO, to).await;
        let asking = tokio::spawn({
            let hub = hub.clone();
            async move { hub.ask(to).await }
        });
        while port.0.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await;
        }
        hub.set_on(false);
        assert!(matches!(
            to_a.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        a.send(&HELLO, to).await;
        a.send(&request([1; 12]), to).await;
        assert!(matches!(asking.await.unwrap(), Err(Error::PortClosed)));
        assert!(matches!(hub.ask(to).await, Err(Error::PortClosed)));
        assert!(matches!(hub.seat("bbbb"), Err(Error::PortClosed)));
        assert_eq!(port.0.lock().unwrap().len(), 2);
        hub.set_on(true);
        assert!(hub.seat("bbbb").is_ok());
    }

    #[test]
    fn closing_ends_everything() {
        let (hub, _) = hub();
        let (_a, mut to_a) = hub.seat("aaaa").unwrap();
        hub.close();
        assert!(matches!(
            to_a.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        assert!(matches!(hub.seat("bbbb"), Err(Error::PortClosed)));
    }
}
