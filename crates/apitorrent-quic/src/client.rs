//! The side that asks.

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use apitorrent_client::trust::{provider, verifier};
use apitorrent_client::{SpkiHash, Trust};
use apitorrent_text::{Text, text};
use bytes::Bytes;
use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use noq::crypto::rustls::QuicClientConfig;
use noq::{
    ClientConfig, Connection, Endpoint, EndpointConfig, PathId, ReadError, RecvStream, TokioRuntime,
};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::{ALPN, Ask, HEAD, NOT_NEEDED, Said, hear, say, socket, transport};

/// How long connecting may take.
const TO_CONNECT: Duration = Duration::from_secs(5);
/// When one address of a name doesn't answer by then, the next is tried too.
const LATE: Duration = Duration::from_millis(300);
/// A connection that nobody uses is closed after this long.
const UNUSED: Duration = Duration::from_mins(1);
/// The most that is taken from a piece at once.
const CHUNK: usize = 64 * 1024;

/// Pieces of an answer: where they belong, and what is in them.
type Pieces = mpsc::UnboundedSender<(u64, RecvStream)>;

/// The way to one server over UDP. It connects when it is first asked, and all requests share
/// the connection.
#[derive(Debug)]
pub struct Line {
    host: String,
    live: tokio::sync::Mutex<Option<Arc<Live>>>,
}

#[derive(Debug)]
struct Live {
    connection: Connection,
    requests: Requests,
    /// It is open for as long as this is.
    _endpoint: Endpoint,
}

/// The requests whose answers are on their way.
#[derive(Debug, Clone, Default)]
struct Requests(Arc<Mutex<HashMap<u64, Pieces>>>);

impl Requests {
    fn all(&self) -> MutexGuard<'_, HashMap<u64, Pieces>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Line {
    /// `host` is a name or an address, without a port.
    pub fn new(host: &str) -> Self {
        Self {
            // As a URL writes an IPv6 address.
            host: host.trim_matches(['[', ']']).to_owned(),
            live: tokio::sync::Mutex::default(),
        }
    }

    /// Ask for a file. `offer` gives the port and the key of the server, and is needed only for a
    /// new connection.
    pub async fn ask(
        &self,
        offer: impl Future<Output = Result<(u16, SpkiHash), Text>>,
        ask: &Ask,
    ) -> Result<Answer, Text> {
        let live = {
            let mut live = self.live.lock().await;
            let open = live
                .take()
                .filter(|l| l.connection.close_reason().is_none());
            let open = if let Some(open) = open {
                open
            } else {
                let (port, key) = offer.await?;
                Arc::new(connect(&self.host, port, key).await?)
            };
            live.insert(open).clone()
        };
        live.ask(ask).await
    }
}

fn lost(why: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Text {
    let why = why.into();
    let mut said = why.to_string();
    // "connection lost" alone doesn't say why.
    let mut next = why.source();
    while let Some(why) = next {
        said = format!("{said}: {why}");
        next = why.source();
    }
    text!("the UDP connection was lost"; said)
}

/// Connect to the first address of `host` that answers.
async fn connect(host: &str, port: u16, key: SpkiHash) -> Result<Live, Text> {
    let unreachable = || text!("no response on UDP port {port}", port);
    let found = tokio::net::lookup_host((host, port)).await;
    let found: Vec<_> = found
        .map_err(|e| text!("the server's address can't be looked up"; e))?
        .collect();
    let config = config(key).map_err(lost)?;
    let mut left = found.into_iter();
    let mut trying = FuturesUnordered::new();
    let first = async {
        loop {
            if let Some(to) = left.next() {
                trying.push(connect_to(to, config.clone()));
            } else if trying.is_empty() {
                return Err(unreachable());
            }
            let next = trying.next();
            let next = if left.len() == 0 {
                next.await
            } else {
                match tokio::time::timeout(LATE, next).await {
                    Ok(next) => next,
                    Err(_) => continue,
                }
            };
            match next {
                Some(Ok(live)) => return Ok(live),
                Some(Err(why)) => tracing::debug!(why, "a server can't be reached over UDP"),
                None => {}
            }
        }
    };
    tokio::time::timeout(TO_CONNECT, first)
        .await
        .map_err(|_| unreachable())?
}

/// Only a server with this key is spoken to.
fn config(key: SpkiHash) -> Result<ClientConfig, String> {
    let trust = Trust::Pinned { spki_sha256: key };
    let verifier = verifier(&trust).map_err(|e| e.to_string())?;
    let mut tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        // `dangerous()` is only rustls's name for "a verifier of your own"; this one verifies.
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let tls = QuicClientConfig::try_from(tls).map_err(|e| e.to_string())?;
    let mut config = ClientConfig::new(Arc::new(tls));
    config.transport_config(transport());
    Ok(config)
}

async fn connect_to(to: SocketAddr, config: ClientConfig) -> Result<Live, String> {
    let any: SocketAddr = if to.is_ipv6() {
        (Ipv6Addr::UNSPECIFIED, 0).into()
    } else {
        (Ipv4Addr::UNSPECIFIED, 0).into()
    };
    let socket = socket(any).map_err(|e| e.to_string())?;
    let endpoint = Endpoint::new(
        EndpointConfig::default(),
        None,
        socket,
        Arc::new(TokioRuntime),
    )
    .map_err(|e| e.to_string())?;
    let connection = endpoint
        .connect_with(config, to, "apitorrent")
        .map_err(|e| e.to_string())?
        .await
        .map_err(|e| e.to_string())?;
    let requests = Requests::default();
    tokio::spawn(hand_out(connection.clone(), requests.clone()));
    tracing::debug!(%to, "connected over UDP");
    Ok(Live {
        connection,
        requests,
        _endpoint: endpoint,
    })
}

/// Give the pieces that come to the requests they belong to, until the connection ends.
async fn hand_out(connection: Connection, requests: Requests) {
    let mut heads = FuturesUnordered::new();
    let mut look = tokio::time::interval(UNUSED / 6);
    let mut used = Instant::now();
    let why = loop {
        tokio::select! {
            piece = connection.accept_uni() => match piece {
                Ok(mut piece) => heads.push(async move {
                    let mut head = [0; HEAD];
                    piece.read_exact(&mut head).await.ok()?;
                    let (request, at) = head.split_at(8);
                    let number = |b: &[u8]| u64::from_le_bytes(b.try_into().expect("eight bytes"));
                    Some((number(request), number(at), piece))
                }),
                Err(e) => break e,
            },
            Some(head) = heads.next() => {
                // One that nobody waits for is dropped, which tells the server.
                if let Some((request, at, piece)) = head
                    && let Some(to) = requests.all().get(&request)
                {
                    let _ = to.send((at, piece));
                }
            }
            _ = look.tick() => {
                if !requests.all().is_empty() {
                    used = Instant::now();
                } else if used.elapsed() >= UNUSED {
                    connection.close(NOT_NEEDED, b"");
                }
            }
        }
    };
    if let Some(p) = connection.path_stats(PathId::ZERO) {
        tracing::debug!(%why, rtt = ?p.rtt, lost = p.lost_packets, "a connection over UDP ended");
    }
    // Whoever still waits hears that nothing more comes.
    requests.all().clear();
}

impl Live {
    async fn ask(self: Arc<Self>, ask: &Ask) -> Result<Answer, Text> {
        let (mut to, from) = self.connection.open_bi().await.map_err(lost)?;
        let number = to.id().index();
        let (sender, pieces) = mpsc::unbounded_channel();
        self.requests.all().insert(number, sender);
        let mut answer = Answer {
            number,
            said: Said {
                status: 0,
                headers: Vec::new(),
            },
            from,
            pieces,
            early: BTreeMap::new(),
            now: None,
            at: 0,
            length: ([0; 8], 0),
            live: self,
        };
        say(&mut to, ask).await.map_err(lost)?;
        let _ = to.finish();
        answer.said = hear(&mut answer.from).await.map_err(lost)?;
        Ok(answer)
    }
}

/// An answer whose content is on its way. Dropping it ends it.
#[derive(Debug)]
pub struct Answer {
    number: u64,
    said: Said,
    /// The request's own stream: at the end it says how long the content was.
    from: RecvStream,
    pieces: mpsc::UnboundedReceiver<(u64, RecvStream)>,
    /// Pieces that came before their turn.
    early: BTreeMap<u64, RecvStream>,
    /// The piece whose turn it is.
    now: Option<RecvStream>,
    at: u64,
    /// The length, as far as it came.
    length: ([u8; 8], usize),
    live: Arc<Live>,
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.live.requests.all().remove(&self.number);
        let _ = self.from.stop(NOT_NEEDED);
    }
}

impl Answer {
    pub fn status(&self) -> u16 {
        self.said.status
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        let mut all = self.said.headers.iter();
        all.find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The next bytes of the content; `None` at its end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Text> {
        loop {
            if let Some(piece) = &mut self.now {
                match piece.read_chunk(CHUNK).await.map_err(lost)? {
                    Some(bytes) => {
                        self.at += bytes.len() as u64;
                        return Ok(Some(bytes));
                    }
                    None => self.now = None,
                }
            }
            if let Some(next) = self.early.remove(&self.at) {
                self.now = Some(next);
                continue;
            }
            let (bytes, known) = &mut self.length;
            if *known == bytes.len() && u64::from_le_bytes(*bytes) == self.at {
                return Ok(None);
            }
            tokio::select! {
                piece = self.pieces.recv() => {
                    let (at, piece) = piece.ok_or_else(|| lost("nothing more comes"))?;
                    self.early.insert(at, piece);
                }
                more = self.from.read(&mut bytes[*known..]), if *known < bytes.len() => {
                    match more {
                        Ok(Some(n)) => *known += n,
                        Ok(None) => return Err(lost("it ended early")),
                        Err(ReadError::Reset(_)) => return Err(lost("the server ended it")),
                        Err(e) => return Err(lost(e)),
                    }
                }
            }
        }
    }
}
