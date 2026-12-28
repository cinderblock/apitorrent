//! The side that sends.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use apitorrent_client::SpkiHash;
use apitorrent_client::trust::provider;
use apitorrent_text::{Text, text};
use bytes::{Buf as _, Bytes};
use futures_util::{Stream, StreamExt as _};
use noq::crypto::rustls::QuicServerConfig;
use noq::{Connection, Endpoint, EndpointConfig, Incoming, SendStream, ServerConfig, TokioRuntime};
use rustls::pki_types::PrivatePkcs8KeyDer;
use tokio::task::JoinSet;

use crate::timer::Precise;
use crate::{
    ALPN, Ask, BROKE_OFF, HEAD, NOT_NEEDED, PIECE, PIECES, Said, hear, say, socket,
    socket_everywhere, transport,
};

/// How many connections there may be,
const CONNECTIONS: usize = 64;
/// and how many from one address.
const FROM_ONE: usize = 8;
/// A new connection has this long to ask for something it may have.
const TO_BEGIN: Duration = Duration::from_secs(15);
/// One that asks for nothing for this long is closed.
const UNUSED: Duration = Duration::from_mins(2);

/// The content of an answer. It is read as fast as it can be sent.
pub type Body = Pin<Box<dyn Stream<Item = io::Result<Bytes>> + Send>>;

/// The answer to an [`Ask`].
pub struct Reply {
    /// As in HTTP. Only a success has a body.
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .finish_non_exhaustive()
    }
}

/// Who knows the files, and who may have them.
pub trait Answers: Clone + Send + Sync + 'static {
    fn answer(&self, ask: Ask, from: SocketAddr) -> impl Future<Output = Reply> + Send;
}

/// A port that files are sent from.
#[derive(Debug)]
pub struct Listener {
    endpoint: Endpoint,
    on: SocketAddr,
    key: SpkiHash,
}

impl Listener {
    /// Listen on this port of all addresses. It has a new key each time.
    pub fn open(port: u16) -> Result<Self, Text> {
        let busy = |e: io::Error| text!("UDP port {port} can't be used", port; e);
        let socket = socket_everywhere(port).map_err(busy)?;
        Self::on(socket).map_err(busy)
    }

    /// Listen at one address only.
    pub fn open_at(on: SocketAddr) -> Result<Self, Text> {
        let busy = |e: io::Error| text!("UDP port {port} can't be used", port = on.port(); e);
        Self::on(socket(on).map_err(busy)?).map_err(busy)
    }

    fn on(socket: std::net::UdpSocket) -> io::Result<Self> {
        let on = socket.local_addr()?;
        // Clients know its key from elsewhere, so what else the certificate says doesn't matter.
        let made = rcgen::generate_simple_self_signed(vec!["apitorrent".to_owned()]);
        let made = made.map_err(io::Error::other)?;
        let cert = made.cert.der().clone();
        let key = SpkiHash::of_certificate(&cert).map_err(io::Error::other)?;
        let private = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
        let mut tls = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .and_then(|b| {
                b.with_no_client_auth()
                    .with_single_cert(vec![cert], private.into())
            })
            .map_err(io::Error::other)?;
        tls.alpn_protocols = vec![ALPN.to_vec()];
        let tls = QuicServerConfig::try_from(tls).map_err(io::Error::other)?;
        let mut config = ServerConfig::with_crypto(Arc::new(tls));
        config.transport_config(transport());
        let endpoint = Endpoint::new(
            EndpointConfig::default(),
            Some(config),
            socket,
            Arc::new(TokioRuntime),
        )?;
        Ok(Self { endpoint, on, key })
    }

    pub fn port(&self) -> u16 {
        self.on.port()
    }

    /// The hash of its key, for clients to know it by.
    pub fn key(&self) -> SpkiHash {
        self.key
    }

    /// Answer until this is dropped. Everything on its way ends then.
    pub async fn run(self, answers: impl Answers) {
        let mut all = JoinSet::new();
        let there = Arc::new(There::default());
        let _closes = Closes(self.endpoint.clone());
        while let Some(incoming) = self.endpoint.accept().await {
            while all.try_join_next().is_some() {}
            // Whoever sent this has to show first that it gets what is sent to its address, so
            // that nobody can have answers sent to someone else.
            if !incoming.remote_address_validated() {
                let _ = incoming.retry();
                continue;
            }
            let from = incoming.remote_address();
            let Some(place) = There::take(&there, from.ip().to_canonical()) else {
                incoming.refuse();
                continue;
            };
            let answers = answers.clone();
            all.spawn(async move {
                let _place = place;
                if let Err(why) = serve(incoming, from, answers).await {
                    tracing::debug!(%from, why, "a UDP connection ended");
                }
            });
        }
    }
}

struct Closes(Endpoint);

impl Drop for Closes {
    fn drop(&mut self) {
        self.0.close(NOT_NEEDED, b"");
    }
}

/// How many connections there are from each address.
#[derive(Default)]
struct There(Mutex<HashMap<IpAddr, usize>>);

struct Place(Arc<There>, IpAddr);

impl There {
    fn take(there: &Arc<Self>, ip: IpAddr) -> Option<Place> {
        let mut all = there.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.values().sum::<usize>() >= CONNECTIONS {
            return None;
        }
        let n = all.entry(ip).or_default();
        if *n >= FROM_ONE {
            return None;
        }
        *n += 1;
        Some(Place(there.clone(), ip))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut all = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = all.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.1);
            }
        }
    }
}

/// One connection.
async fn serve(incoming: Incoming, from: SocketAddr, answers: impl Answers) -> Result<(), String> {
    let connection = incoming.accept().map_err(|e| e.to_string())?;
    let connection = tokio::time::timeout(TO_BEGIN, connection)
        .await
        .map_err(|_| "it took too long")?
        .map_err(|e| e.to_string())?;
    let mut open = JoinSet::new();
    let mut known = false;
    loop {
        let busy = !open.is_empty();
        tokio::select! {
            asked = connection.accept_bi() => {
                let (mut to, mut asks) = asked.map_err(|e| e.to_string())?;
                let (connection, answers) = (connection.clone(), answers.clone());
                open.spawn(async move {
                    let ask: Ask = tokio::time::timeout(TO_BEGIN, hear(&mut asks))
                        .await
                        .map_err(|_| "it took too long")??;
                    let reply = answers.answer(ask, from).await;
                    let status = reply.status;
                    let _precise = Precise::new();
                    send(&connection, &mut to, reply).await?;
                    // Someone who may not be here has no use for the connection.
                    Ok::<_, String>(!matches!(status, 401 | 403))
                });
            }
            Some(ended) = open.join_next() => {
                match ended.map_err(|e| e.to_string())? {
                    Ok(true) => known = true,
                    Ok(false) => {
                        // It has to hear why first.
                        let _ = tokio::time::timeout(TO_BEGIN, connection.closed()).await;
                        connection.close(NOT_NEEDED, b"");
                        return Ok(());
                    }
                    Err(why) => tracing::debug!(%from, why, "a request over UDP ended early"),
                }
            }
            () = tokio::time::sleep(if known { UNUSED } else { TO_BEGIN }), if !busy => {
                connection.close(NOT_NEEDED, b"");
                return Ok(());
            }
        }
    }
}

/// Pieces that were given to the connection, and may not have arrived yet.
#[derive(Default)]
struct Sent(VecDeque<SendStream>);

impl Sent {
    fn add(&mut self, piece: SendStream) {
        self.0.push_back(piece);
        if self.0.len() > PIECES as usize {
            self.0.pop_front();
        }
    }

    /// Nobody needs them any more.
    fn take_back(self) {
        for mut piece in self.0 {
            let _ = piece.reset(NOT_NEEDED);
        }
    }
}

/// Send an answer: what it says on the request's own stream, and the content in pieces.
async fn send(connection: &Connection, to: &mut SendStream, reply: Reply) -> Result<(), String> {
    let said = Said {
        status: reply.status,
        headers: reply.headers,
    };
    say(to, &said).await?;
    let mut sent = Sent::default();
    // Whoever asked says that it needs no more by not reading on.
    let stopped = to.stopped();
    let content = async {
        if (200..300).contains(&said.status) {
            in_pieces(connection, to.id().index(), reply.body, &mut sent).await
        } else {
            Ok(0)
        }
    };
    let ended = tokio::select! {
        ended = content => Some(ended),
        _ = stopped => None,
    };
    match ended {
        None => {
            sent.take_back();
            Ok(())
        }
        Some(Ok(length)) => {
            to.write_all(&length.to_le_bytes())
                .await
                .map_err(|e| e.to_string())?;
            to.finish().map_err(|e| e.to_string())
        }
        Some(Err(why)) => {
            let _ = to.reset(BROKE_OFF);
            Err(why)
        }
    }
}

/// Send the content, and tell how long it was.
async fn in_pieces(
    connection: &Connection,
    request: u64,
    mut body: Body,
    sent: &mut Sent,
) -> Result<u64, String> {
    let (mut length, mut count) = (0u64, 0);
    let mut piece: Option<(SendStream, usize)> = None;
    while let Some(bytes) = body.next().await {
        let mut bytes = match bytes {
            Ok(bytes) => bytes,
            Err(e) => {
                if let Some((mut piece, _)) = piece {
                    let _ = piece.reset(BROKE_OFF);
                }
                return Err(e.to_string());
            }
        };
        while bytes.has_remaining() {
            let (mut to, room) = if let Some(piece) = piece.take() {
                piece
            } else {
                let mut to = connection.open_uni().await.map_err(|e| e.to_string())?;
                // What comes first in the file goes first.
                let _ = to.set_priority(-count);
                count += 1;
                let mut head = [0; HEAD];
                head[..8].copy_from_slice(&request.to_le_bytes());
                head[8..].copy_from_slice(&length.to_le_bytes());
                to.write_all(&head).await.map_err(|e| e.to_string())?;
                (to, PIECE)
            };
            let part = bytes.split_to(bytes.len().min(room));
            let n = part.len();
            to.write_chunk(part).await.map_err(|e| e.to_string())?;
            length += n as u64;
            if n < room {
                piece = Some((to, room - n));
            } else {
                to.finish().map_err(|e| e.to_string())?;
                sent.add(to);
            }
        }
    }
    if let Some((mut last, _)) = piece {
        last.finish().map_err(|e| e.to_string())?;
        sent.add(last);
    }
    Ok(length)
}
