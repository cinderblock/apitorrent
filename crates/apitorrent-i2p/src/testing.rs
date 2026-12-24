//! A stand-in for an I2P router and the network behind it, for tests: SAM on loopback, and
//! streams between the sessions of its clients. Nothing is encrypted and nothing leaves the
//! machine. It keeps what it was asked, so a test can check what a client told it.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

use crate::name::{DestHash, Destination, encode};
use crate::sam::{Reply, Router};

const PIPE: usize = 64 * 1024;

/// A stream to a [`TestRouter::service`], and who opened it.
pub type Visit = (Destination, DuplexStream);

type Visits = mpsc::UnboundedSender<Visit>;

#[derive(Debug, Default)]
struct Network {
    /// The sessions, by name.
    sessions: HashMap<String, Arc<Client>>,
    /// Services with a name in the address book.
    services: HashMap<String, Visits>,
    /// Whether connecting to nobody takes forever.
    slow: bool,
    log: Vec<String>,
}

#[derive(Debug)]
struct Client {
    destination: Destination,
    visits: Visits,
    waiting: tokio::sync::Mutex<mpsc::UnboundedReceiver<Visit>>,
    /// Changes when the session ends.
    over: watch::Sender<bool>,
}

/// A running stand-in. Stops when dropped.
#[derive(Debug)]
pub struct TestRouter {
    addr: SocketAddr,
    net: Arc<Mutex<Network>>,
    up: watch::Sender<bool>,
}

impl TestRouter {
    pub async fn start() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let out = Self {
            addr: listener.local_addr()?,
            net: Arc::default(),
            up: watch::Sender::new(true),
        };
        out.serve(listener);
        Ok(out)
    }

    /// Where its SAM interface is.
    pub fn router(&self) -> Router {
        Router {
            host: self.addr.ip().to_string(),
            port: self.addr.port(),
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Go away: every connection breaks, and new ones are refused.
    pub fn stop(&self) {
        self.up.send_replace(false);
        lock(&self.net).sessions.clear();
    }

    /// Lose every session, as when it starts again, without a word to those who hold one.
    pub fn forget(&self) {
        for (_, client) in lock(&self.net).sessions.drain() {
            client.over.send_replace(true);
        }
    }

    /// From now on, don't answer whoever connects to somebody who isn't there.
    pub fn keep_waiting(&self) {
        lock(&self.net).slow = true;
    }

    /// Come back, at the same port.
    pub async fn restart(&self) -> io::Result<()> {
        let listener = loop {
            match TcpListener::bind(self.addr).await {
                // The old listener is on its way out.
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                other => break other?,
            }
        };
        self.up.send_replace(true);
        self.serve(listener);
        Ok(())
    }

    /// Put a service in the address book, under a name like `tracker.i2p`. Streams to it come
    /// out of the receiver.
    pub fn service(&self, name: &str) -> mpsc::UnboundedReceiver<Visit> {
        let (tx, rx) = mpsc::unbounded_channel();
        lock(&self.net).services.insert(name.to_owned(), tx);
        rx
    }

    /// Everything it was asked, without the private keys.
    pub fn log(&self) -> Vec<String> {
        lock(&self.net).log.clone()
    }

    /// The destinations that are on the network.
    pub fn online(&self) -> Vec<DestHash> {
        lock(&self.net)
            .sessions
            .values()
            .map(|c| c.destination.hash())
            .collect()
    }

    fn serve(&self, listener: TcpListener) {
        let (net, mut up) = (self.net.clone(), self.up.subscribe());
        tokio::spawn(async move {
            loop {
                let stream = tokio::select! {
                    accepted = listener.accept() => match accepted {
                        Ok((s, _)) => s,
                        Err(_) => return,
                    },
                    () = down(&mut up) => return,
                };
                let (net, mut up) = (net.clone(), up.clone());
                tokio::spawn(async move {
                    tokio::select! {
                        _ = talk(stream, &net) => {}
                        () = down(&mut up) => {}
                    }
                });
            }
        });
    }
}

/// A BitTorrent tracker on the stand-in network: tells everyone about everyone else, whatever the
/// torrent.
#[derive(Debug, Clone, Default)]
pub struct TestTracker {
    requests: Arc<Mutex<Vec<String>>>,
    peers: Arc<Mutex<BTreeSet<DestHash>>>,
}

impl TestTracker {
    /// `name`: its name in the address book, such as `tracker.i2p`.
    pub fn start(router: &TestRouter, name: &str) -> Self {
        let me = Self::default();
        let mut visits = router.service(name);
        let tracker = me.clone();
        tokio::spawn(async move {
            while let Some((from, stream)) = visits.recv().await {
                let tracker = tracker.clone();
                tokio::spawn(async move { tracker.answer(from, stream).await });
            }
        });
        me
    }

    /// The head of each request so far.
    pub fn requests(&self) -> Vec<String> {
        let requests = self.requests.lock();
        requests.unwrap_or_else(PoisonError::into_inner).clone()
    }

    async fn answer(&self, from: Destination, mut stream: DuplexStream) {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            match stream.read_buf(&mut request).await {
                Ok(n) if n > 0 => {}
                _ => return,
            }
        }
        let request = String::from_utf8_lossy(&request).into_owned();
        let them = from.hash();
        let others: Vec<u8> = {
            let mut peers = self.peers.lock().unwrap_or_else(PoisonError::into_inner);
            if request.contains("event=stopped") {
                peers.remove(&them);
            } else {
                peers.insert(them);
            }
            let others = peers.iter().filter(|p| **p != them);
            others.flat_map(|p| p.0).collect()
        };
        let requests = self.requests.lock();
        requests
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        let mut body = format!("d8:intervali60e5:peers{}:", others.len()).into_bytes();
        body.extend_from_slice(&others);
        body.push(b'e');
        let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len());
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.write_all(&body).await;
    }
}

fn lock(net: &Mutex<Network>) -> MutexGuard<'_, Network> {
    net.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Until the router stops, or is dropped.
async fn down(up: &mut watch::Receiver<bool>) {
    let _ = up.wait_for(|up| !*up).await;
}

/// Ends a session when its connection goes.
struct Registered<'a>(&'a Mutex<Network>, String);

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        if let Some(c) = lock(self.0).sessions.remove(&self.1) {
            c.over.send_replace(true);
        }
    }
}

async fn talk(stream: TcpStream, net: &Mutex<Network>) -> io::Result<()> {
    let mut io = BufReader::new(stream);
    while let Some(line) = read_line(&mut io).await? {
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let r = Reply::parse(&line).ok_or_else(bad)?;
        let get = |name: &str| r.get(name).unwrap_or_default().to_owned();
        let note = match r.get("DESTINATION") {
            Some(d) if r.topic == "SESSION" => line.replace(d, "(keys)"),
            _ => line.clone(),
        };
        lock(net).log.push(note);
        match (r.topic, r.kind) {
            ("HELLO", "VERSION") => write(&mut io, "HELLO REPLY RESULT=OK VERSION=3.1").await?,
            ("DEST", "GENERATE") => {
                let keys = new_keys();
                let public = Destination::from_prefix(&keys).map_err(|_| bad())?;
                let reply = format!(
                    "DEST REPLY PUB={} PRIV={}",
                    public.to_base64(),
                    encode(&keys)
                );
                write(&mut io, &reply).await?;
            }
            ("SESSION", "CREATE") => {
                let Ok(keys) = get("DESTINATION").parse::<crate::sam::Keys>() else {
                    write(&mut io, "SESSION STATUS RESULT=INVALID_KEY").await?;
                    return Ok(());
                };
                let (visits, waiting) = mpsc::unbounded_channel();
                let client = Arc::new(Client {
                    destination: keys.destination().clone(),
                    visits,
                    waiting: tokio::sync::Mutex::new(waiting),
                    over: watch::Sender::new(false),
                });
                let taken = {
                    let mut net = lock(net);
                    let taken = net
                        .sessions
                        .values()
                        .any(|c| c.destination == client.destination);
                    if !taken {
                        net.sessions.insert(get("ID"), client);
                    }
                    taken
                };
                if taken {
                    write(&mut io, "SESSION STATUS RESULT=DUPLICATED_DEST").await?;
                    return Ok(());
                }
                let _session = Registered(net, get("ID"));
                let reply = format!("SESSION STATUS RESULT=OK DESTINATION={}", keys.secret());
                write(&mut io, &reply).await?;
                // It lasts as long as the connection.
                while read_line(&mut io).await?.is_some() {}
                return Ok(());
            }
            ("STREAM", kind @ ("CONNECT" | "ACCEPT")) => {
                let client = lock(net).sessions.get(&get("ID")).cloned();
                let Some(client) = client else {
                    write(&mut io, "STREAM STATUS RESULT=INVALID_ID").await?;
                    return Ok(());
                };
                let mut over = client.over.subscribe();
                let stream = async {
                    if kind == "CONNECT" {
                        connect(&mut io, net, &client, &get("DESTINATION")).await
                    } else {
                        accept(&mut io, &client).await
                    }
                };
                tokio::select! {
                    done = stream => return done,
                    _ = over.wait_for(|over| *over) => return Ok(()),
                }
            }
            _ => return Err(bad()),
        }
    }
    Ok(())
}

async fn connect(
    io: &mut BufReader<TcpStream>,
    net: &Mutex<Network>,
    client: &Client,
    to: &str,
) -> io::Result<()> {
    let visits = {
        let net = lock(net);
        net.services.get(to).cloned().or_else(|| {
            net.sessions
                .values()
                .find(|c| c.destination.hash().to_string() == to)
                .map(|c| c.visits.clone())
        })
    };
    let (mut ours, theirs) = tokio::io::duplex(PIPE);
    let reached = visits.is_some_and(|v| v.send((client.destination.clone(), theirs)).is_ok());
    if !reached && lock(net).slow {
        return io.fill_buf().await.map(drop);
    }
    if !reached {
        return write(
            io,
            "STREAM STATUS RESULT=CANT_REACH_PEER MESSAGE=\"no such peer\"",
        )
        .await;
    }
    // Whether or not somebody accepts it yet.
    write(io, "STREAM STATUS RESULT=OK").await?;
    tokio::io::copy_bidirectional(io, &mut ours).await.map(drop)
}

async fn accept(io: &mut BufReader<TcpStream>, client: &Client) -> io::Result<()> {
    write(io, "STREAM STATUS RESULT=OK").await?;
    let next = async { client.waiting.lock().await.recv().await };
    let (from, mut stream) = tokio::select! {
        next = next => next.ok_or(io::ErrorKind::BrokenPipe)?,
        // The client stopped waiting.
        _ = io.fill_buf() => return Ok(()),
    };
    write(io, &from.to_base64()).await?;
    tokio::io::copy_bidirectional(io, &mut stream)
        .await
        .map(drop)
}

async fn write(io: &mut BufReader<TcpStream>, line: &str) -> io::Result<()> {
    io.write_all(format!("{line}\n").as_bytes()).await
}

/// `None` at the end.
async fn read_line(io: &mut BufReader<TcpStream>) -> io::Result<Option<String>> {
    let mut line = String::new();
    let n = io.read_line(&mut line).await?;
    Ok((n > 0).then(|| line.trim_end().to_owned()))
}

/// A destination with an Ed25519 key, as routers make them, and private keys after it. They
/// don't match, since nothing here signs or encrypts.
fn new_keys() -> Vec<u8> {
    let mut out = Vec::with_capacity(391 + 256 + 32);
    out.extend(rand::random::<[[u8; 32]; 12]>().concat());
    out.extend([5, 0, 4, 0, 7, 0, 4]);
    out.extend([0; 256]);
    out.extend(rand::random::<[u8; 32]>());
    out
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    use apitorrent_netif::Net;

    use super::*;
    use crate::sam::{Control, Keys, Refusal, SamError, Session, To, Tunnels, generate_keys};

    async fn session(r: &TestRouter) -> (Session, Control) {
        let way = Net::unbound().into();
        let keys = generate_keys(&way, &r.router()).await.unwrap();
        Session::create(&way, &r.router(), &keys, Tunnels::default())
            .await
            .unwrap()
    }

    fn refusal(e: SamError) -> Refusal {
        match e {
            SamError::Refused { why, .. } => why,
            e => panic!("not refused: {e:?}"),
        }
    }

    #[tokio::test]
    async fn streams_between_two_sessions() {
        let r = TestRouter::start().await.unwrap();
        let (a, _a) = session(&r).await;
        let (b, _b) = session(&r).await;
        let listening = b.listen().await.unwrap();
        let to = To::Hash(b.destination().hash());
        let mut out = a.connect(&to).await.unwrap();
        out.write_all(b"hello").await.unwrap();
        let (mut stream, from) = listening.accept().await.unwrap();
        assert_eq!(from, a.destination().hash());
        let mut got = [0; 5];
        stream.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello");
        stream.write_all(b"back").await.unwrap();
        stream.shutdown().await.unwrap();
        let mut got = Vec::new();
        out.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"back");
        let nobody = To::Hash(DestHash([1; 32]));
        let e = a.connect(&nobody).await.unwrap_err();
        assert_eq!(refusal(e), Refusal::CantReachPeer);
    }

    #[tokio::test]
    async fn localhost_is_this_machine() {
        let r = TestRouter::start().await.unwrap();
        let router = Router {
            host: "LocalHost".to_owned(),
            ..r.router()
        };
        generate_keys(&Net::unbound().into(), &router)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_session_ends_with_the_router_and_keeps_its_address() {
        let r = TestRouter::start().await.unwrap();
        let (way, router, tunnels) = (Net::unbound().into(), r.router(), Tunnels::default());
        let keys = generate_keys(&way, &router).await.unwrap();
        let again: Keys = keys.secret().parse().unwrap();
        assert_eq!(again, keys);
        assert!(!format!("{keys:?}").contains(&keys.secret()[..20]));
        let (first, mut control) = Session::create(&way, &router, &keys, tunnels)
            .await
            .unwrap();
        let e = Session::create(&way, &router, &again, tunnels)
            .await
            .unwrap_err();
        assert_eq!(refusal(e), Refusal::DuplicatedDest);
        let waiting = first.listen().await.unwrap();
        r.stop();
        control.ended().await;
        assert!(waiting.accept().await.is_err());
        let e = first.listen().await.unwrap_err();
        assert!(matches!(e, SamError::Unreachable { .. }), "{e:?}");
        r.restart().await.unwrap();
        let e = first.listen().await.unwrap_err();
        assert_eq!(refusal(e), Refusal::InvalidId);
        let (second, _control) = Session::create(&way, &router, &again, tunnels)
            .await
            .unwrap();
        assert_eq!(second.destination(), first.destination());
        assert_eq!(r.online(), [second.destination().hash()]);
        assert!(r.log().iter().all(|l| !l.contains(keys.secret())));
    }

    #[tokio::test]
    async fn services_have_names() {
        let r = TestRouter::start().await.unwrap();
        let mut visits = r.service("tracker.i2p");
        let (a, _a) = session(&r).await;
        let mut out = a.connect(&To::name("Tracker.i2p").unwrap()).await.unwrap();
        out.write_all(b"?").await.unwrap();
        let (from, mut stream) = visits.recv().await.unwrap();
        assert_eq!(&from, a.destination());
        assert_eq!(stream.read_u8().await.unwrap(), b'?');
    }

    #[tokio::test]
    async fn something_else_at_the_port() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let router = Router {
            host: "127.0.0.1".to_owned(),
            port: l.local_addr().unwrap().port(),
        };
        tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            let _ = s.read(&mut [0; 64]).await;
        });
        let e = generate_keys(&Net::unbound().into(), &router)
            .await
            .unwrap_err();
        assert!(matches!(e, SamError::NotSam(_)), "{e:?}");
    }
}
