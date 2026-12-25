//! The client's side of SAM 3.1, the interface I2P routers offer to other programs.
//!
//! Every stream is a TCP connection to the router, which starts with a few lines of text and
//! then carries the stream's bytes. A session is a destination of ours on the network. It lasts
//! as long as the connection that made it.

use apitorrent_text::{Text, text};
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use apitorrent_netif::{Connection, Net, is_i2p_host};
use apitorrent_proxy::{Proxy, Target};

use crate::name::{BadName, DestHash, Destination};

/// The port routers offer SAM on.
pub const DEFAULT_PORT: u16 = 7656;

/// To connect to the router, which is usually on this machine or beside it.
const REACH_TIMEOUT: Duration = Duration::from_secs(10);
/// For what the router answers by itself.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// The router answers when the session's tunnels are built: seconds usually, minutes when it has
/// just started. Asking again would only start them over.
const SESSION_TIMEOUT: Duration = Duration::from_mins(10);
/// The router gives up after about a minute itself, and says why.
const STREAM_TIMEOUT: Duration = Duration::from_secs(90);
/// The longest line taken from a router. The longest there is holds a pair of keys.
const MAX_LINE: usize = 16 * 1024;

/// A connection to somebody on I2P.
pub type Stream = BufReader<Connection>;

/// Where a router's SAM interface is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Router {
    pub host: String,
    pub port: u16,
}

impl fmt::Display for Router {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

/// The tunnels of a session, the same each way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tunnels {
    /// Routers each one passes through.
    pub length: u8,
    pub count: u8,
}

impl Default for Tunnels {
    /// What I2P uses for anonymity, with room for a torrent's connections.
    fn default() -> Self {
        Self {
            length: 3,
            count: 3,
        }
    }
}

/// The private keys of a destination. Whoever has them can take its place.
#[derive(Clone, PartialEq, Eq)]
pub struct Keys {
    text: String,
    destination: Destination,
}

impl Keys {
    pub fn destination(&self) -> &Destination {
        &self.destination
    }

    /// For storing them. [`FromStr`] reads them back.
    pub fn secret(&self) -> &str {
        &self.text
    }
}

impl FromStr for Keys {
    type Err = BadName;

    fn from_str(s: &str) -> Result<Self, BadName> {
        let bytes = crate::name::decode(s)?;
        let destination = Destination::from_prefix(&bytes)?;
        // The destination alone is no key.
        if bytes.len() == destination.len() {
            return Err(BadName);
        }
        Ok(Self {
            text: s.to_owned(),
            destination,
        })
    }
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Keys")
            .field(&self.destination.hash())
            .finish()
    }
}

/// What a router answered instead of `OK`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Another session has this destination, which a router allows once.
    DuplicatedDest,
    InvalidKey,
    /// The session is over.
    InvalidId,
    /// An older router, which lets only one accept wait at a time.
    AlreadyAccepting,
    CantReachPeer,
    Timeout,
    Other(String),
}

impl From<&str> for Refusal {
    fn from(code: &str) -> Self {
        match code {
            "DUPLICATED_DEST" => Self::DuplicatedDest,
            "INVALID_KEY" => Self::InvalidKey,
            "INVALID_ID" => Self::InvalidId,
            "ALREADY_ACCEPTING" => Self::AlreadyAccepting,
            "CANT_REACH_PEER" | "PEER_NOT_FOUND" | "KEY_NOT_FOUND" | "LEASESET_NOT_FOUND" => {
                Self::CantReachPeer
            }
            "TIMEOUT" => Self::Timeout,
            other => Self::Other(other.to_owned()),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.text().fmt(f)
    }
}

impl Refusal {
    pub fn text(&self) -> Text {
        match self {
            Self::DuplicatedDest => text!("another program uses this I2P address"),
            Self::InvalidKey => text!("the I2P address isn't valid"),
            Self::InvalidId => text!("the I2P session is over"),
            Self::AlreadyAccepting => {
                text!("the I2P router takes one incoming connection at a time")
            }
            Self::CantReachPeer => text!("can't be reached over I2P"),
            Self::Timeout => text!("didn't answer over I2P"),
            Self::Other(code) => text!("the I2P router said {code}", code),
        }
    }
}

apitorrent_text::named!(Router);

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum SamError {
    Unreachable {
        router: Router,
        error: io::Error,
    },
    NotSam(Router),
    Refused {
        why: Refusal,
        message: Option<String>,
    },
    TimedOut,
    Closed,
    Broken(#[from] io::Error),
    BadName(#[from] BadName),
}

impl SamError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Unreachable { router, error } => {
                text!("can't reach an I2P router's SAM interface at {router}", router; error)
            }
            Self::NotSam(router) => text!(
                "what answers at {router} isn't an I2P router's SAM interface",
                router
            ),
            Self::Refused {
                why,
                message: Some(message),
            } => text!("{why}", why = why.text(); message),
            Self::Refused { why, message: None } => why.text(),
            Self::TimedOut => text!("the I2P router didn't answer in time"),
            Self::Closed => text!("the I2P router closed the connection"),
            Self::Broken(why) => text!("the connection to the I2P router broke"; why),
            Self::BadName(e) => e.text(),
        }
    }
}

apitorrent_text::told!(SamError);

impl From<SamError> for io::Error {
    fn from(e: SamError) -> Self {
        let kind = match &e {
            SamError::Unreachable { error, .. } | SamError::Broken(error) => error.kind(),
            SamError::Refused {
                why: Refusal::CantReachPeer,
                ..
            } => io::ErrorKind::HostUnreachable,
            SamError::TimedOut
            | SamError::Refused {
                why: Refusal::Timeout,
                ..
            } => io::ErrorKind::TimedOut,
            SamError::Closed => io::ErrorKind::UnexpectedEof,
            _ => io::ErrorKind::Other,
        };
        Self::new(kind, e)
    }
}

/// Who a stream goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum To {
    Hash(DestHash),
    /// A name in the router's address book, or a `.b32.i2p` one.
    Name(String),
}

impl To {
    /// A host of a URL's. An error unless it is an I2P name.
    pub fn name(host: &str) -> Result<Self, BadName> {
        let plain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_');
        // A whole destination, which a few old torrents have.
        if host.len() > 255
            && let Ok(d) = host.parse::<Destination>()
        {
            return Ok(Self::Hash(d.hash()));
        }
        // It goes into a line of text, where a space or a line break would start something else.
        if host.len() > 255 || !is_i2p_host(host) || !host.bytes().all(plain) {
            return Err(BadName);
        }
        let host = host.strip_suffix('.').unwrap_or(host);
        Ok(host
            .parse()
            .map_or_else(|_| Self::Name(host.to_ascii_lowercase()), Self::Hash))
    }
}

impl fmt::Display for To {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Hash(h) => h.fmt(f),
            Self::Name(n) => f.write_str(n),
        }
    }
}

/// The way to the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    pub net: Net,
    /// Go through it, never around it.
    pub proxy: Option<Proxy>,
}

impl From<Net> for Way {
    fn from(net: Net) -> Self {
        Self { net, proxy: None }
    }
}

/// Make keys for a new destination.
pub async fn generate_keys(way: &Way, router: &Router) -> Result<Keys, SamError> {
    let mut io = open(way, router).await?;
    // Ed25519. What a router picks by itself is long outdated.
    say(&mut io, "DEST GENERATE SIGNATURE_TYPE=7").await?;
    let line = answer(&mut io, ANSWER_TIMEOUT).await?;
    let reply = Reply::expect(&line, "DEST", "REPLY", router)?;
    let keys = reply
        .get("PRIV")
        .ok_or_else(|| SamError::NotSam(router.clone()))?;
    Ok(keys.parse()?)
}

/// A destination of ours that is on the network.
#[derive(Debug)]
pub struct Session {
    way: Way,
    router: Router,
    id: String,
    destination: Destination,
}

/// Holds a [`Session`] open. Dropping it ends the session, and its streams with it.
#[derive(Debug)]
pub struct Control(BufReader<Connection>);

impl Session {
    /// Put the destination `keys` belong to on the network. It is there when this returns, which
    /// takes the router seconds to minutes.
    pub async fn create(
        way: &Way,
        router: &Router,
        keys: &Keys,
        tunnels: Tunnels,
    ) -> Result<(Self, Control), SamError> {
        let mut io = open(way, router).await?;
        // The session waits here for as long as it lasts, and mustn't outlive its router.
        io.get_ref().keep_alive()?;
        // Random, since all programs that use the router share the names. It doesn't leave the
        // router.
        let id = format!("{:032x}", rand::random::<u128>());
        let Tunnels { length, count } = tunnels;
        let command = format!(
            "SESSION CREATE STYLE=STREAM ID={id} DESTINATION={} i2cp.leaseSetEncType=4,0 \
             inbound.length={length} outbound.length={length} \
             inbound.quantity={count} outbound.quantity={count}",
            keys.text
        );
        say(&mut io, &command).await?;
        let line = answer(&mut io, SESSION_TIMEOUT).await?;
        Reply::expect(&line, "SESSION", "STATUS", router)?.ok()?;
        let session = Self {
            way: way.clone(),
            router: router.clone(),
            id,
            destination: keys.destination.clone(),
        };
        Ok((session, Control(io)))
    }

    pub fn destination(&self) -> &Destination {
        &self.destination
    }

    /// Open a stream to somebody.
    pub async fn connect(&self, to: &To) -> Result<Stream, SamError> {
        let mut io = open(&self.way, &self.router).await?;
        let command = format!("STREAM CONNECT ID={} DESTINATION={to}", self.id);
        say(&mut io, &command).await?;
        let line = answer(&mut io, STREAM_TIMEOUT).await?;
        Reply::expect(&line, "STREAM", "STATUS", &self.router)?.ok()?;
        Ok(io)
    }

    /// Get ready to take a stream somebody opens to us.
    pub async fn listen(&self) -> Result<Listening, SamError> {
        let mut io = open(&self.way, &self.router).await?;
        say(&mut io, &format!("STREAM ACCEPT ID={}", self.id)).await?;
        let line = answer(&mut io, ANSWER_TIMEOUT).await?;
        Reply::expect(&line, "STREAM", "STATUS", &self.router)?.ok()?;
        Ok(Listening(io))
    }
}

/// Takes one stream.
#[derive(Debug)]
pub struct Listening(BufReader<Connection>);

impl Listening {
    /// Wait for the stream. Says who opened it.
    pub async fn accept(mut self) -> Result<(Stream, DestHash), SamError> {
        let line = line(&mut self.0).await?;
        if line.starts_with("STREAM STATUS") {
            Reply::parse(&line).map_or(Err(SamError::Closed), |r| r.ok())?;
            return Err(SamError::Closed);
        }
        // Newer routers add the ports.
        let from = line.split(' ').next().unwrap_or_default();
        let from: Destination = from.parse()?;
        Ok((self.0, from.hash()))
    }
}

impl Control {
    /// Wait for the session to end. Says why, when the router did.
    pub async fn ended(&mut self) -> SamError {
        loop {
            match line(&mut self.0).await {
                Ok(l) => {
                    if let Some(Err(e)) = Reply::parse(&l).map(|r| r.ok()) {
                        return e;
                    }
                }
                Err(e) => return e,
            }
        }
    }
}

/// Connect to the router and agree on a version.
async fn open(way: &Way, router: &Router) -> Result<BufReader<Connection>, SamError> {
    let unreachable = |error| SamError::Unreachable {
        router: router.clone(),
        error,
    };
    let Way { net, proxy } = way;
    let connecting = async {
        if let Some(proxy) = proxy {
            let target = Target::Name(router.host.clone(), router.port);
            return proxy.connect(net, &target).await;
        }
        // This machine, whatever a DNS server would say it is.
        if router.host.eq_ignore_ascii_case("localhost") {
            let v4 = net.connect((Ipv4Addr::LOCALHOST, router.port).into());
            return match v4.await {
                Ok(io) => Ok(io),
                Err(e) => {
                    let v6 = net.connect((Ipv6Addr::LOCALHOST, router.port).into());
                    v6.await.map_err(|_| e)
                }
            };
        }
        net.connect_host(&router.host, router.port).await
    };
    let io = tokio::time::timeout(REACH_TIMEOUT, connecting)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
        .map_err(unreachable)?;
    let mut io = BufReader::new(io);
    say(&mut io, "HELLO VERSION MIN=3.1 MAX=3.1").await?;
    let line = match answer(&mut io, ANSWER_TIMEOUT).await {
        Ok(l) => l,
        Err(SamError::Broken(e)) => return Err(SamError::Broken(e)),
        // Something else listens there.
        Err(_) => return Err(SamError::NotSam(router.clone())),
    };
    Reply::expect(&line, "HELLO", "REPLY", router)?.ok()?;
    Ok(io)
}

async fn say(io: &mut BufReader<Connection>, command: &str) -> Result<(), SamError> {
    let mut bytes = Vec::with_capacity(command.len() + 1);
    bytes.extend_from_slice(command.as_bytes());
    bytes.push(b'\n');
    io.write_all(&bytes).await?;
    io.flush().await?;
    Ok(())
}

async fn answer(io: &mut BufReader<Connection>, within: Duration) -> Result<String, SamError> {
    tokio::time::timeout(within, line(io))
        .await
        .unwrap_or(Err(SamError::TimedOut))
}

/// The next line. What follows it stays in the reader.
async fn line(io: &mut BufReader<Connection>) -> Result<String, SamError> {
    let mut out = Vec::new();
    loop {
        let got = io.fill_buf().await?;
        if got.is_empty() {
            return Err(SamError::Closed);
        }
        let end = got.iter().position(|&b| b == b'\n');
        let take = end.unwrap_or(got.len());
        out.extend_from_slice(&got[..take]);
        io.consume(end.map_or(take, |e| e + 1));
        if out.len() > MAX_LINE {
            let e = io::Error::new(io::ErrorKind::InvalidData, text!("a line without an end"));
            return Err(SamError::Broken(e));
        }
        if end.is_some() {
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(String::from_utf8_lossy(&out).into_owned());
        }
    }
}

/// A line of the router's: two words, and values with names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Reply<'a> {
    pub topic: &'a str,
    pub kind: &'a str,
    values: Vec<(&'a str, String)>,
}

impl<'a> Reply<'a> {
    pub fn parse(line: &'a str) -> Option<Self> {
        let (topic, rest) = line.split_once(' ')?;
        let (kind, mut rest) = rest.split_once(' ').unwrap_or((rest, ""));
        let mut values = Vec::new();
        loop {
            rest = rest.trim_start_matches(' ');
            if rest.is_empty() {
                break;
            }
            let end = rest.find(['=', ' ']).unwrap_or(rest.len());
            let name = &rest[..end];
            let Some(after) = rest[end..].strip_prefix('=') else {
                values.push((name, String::new()));
                rest = &rest[end..];
                continue;
            };
            let value;
            (value, rest) = if let Some(quoted) = after.strip_prefix('"') {
                unquote(quoted)
            } else {
                let end = after.find(' ').unwrap_or(after.len());
                (after[..end].to_owned(), &after[end..])
            };
            values.push((name, value));
        }
        Some(Self {
            topic,
            kind,
            values,
        })
    }

    fn expect(line: &'a str, topic: &str, kind: &str, router: &Router) -> Result<Self, SamError> {
        Self::parse(line)
            .filter(|r| r.topic == topic && r.kind == kind)
            .ok_or_else(|| SamError::NotSam(router.clone()))
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }

    /// An error unless the router did what it was asked.
    fn ok(&self) -> Result<(), SamError> {
        match self.get("RESULT") {
            Some("OK") => Ok(()),
            code => Err(SamError::Refused {
                why: code.unwrap_or("nothing").into(),
                message: self
                    .get("MESSAGE")
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned),
            }),
        }
    }
}

/// The text up to the closing quote, and what follows it.
fn unquote(text: &str) -> (String, &str) {
    let mut out = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return (out, &text[at + 1..]),
            '\\' => out.extend(chars.next().map(|(_, c)| c)),
            c => out.push(c),
        }
    }
    (out, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_read() {
        let line = r#"SESSION STATUS RESULT=I2P_ERROR MESSAGE="no \"tunnels\" yet" EMPTY A=b=c"#;
        let r = Reply::parse(line).unwrap();
        assert_eq!((r.topic, r.kind), ("SESSION", "STATUS"));
        assert_eq!(r.get("MESSAGE"), Some("no \"tunnels\" yet"));
        assert_eq!(r.get("EMPTY"), Some(""));
        assert_eq!(r.get("A"), Some("b=c"));
        let e = r.ok().unwrap_err().to_string();
        assert_eq!(e, "the I2P router said I2P_ERROR: no \"tunnels\" yet");
        assert_eq!(Reply::parse("HELLO"), None);
        let open = Reply::parse("A B MESSAGE=\"never closed").unwrap();
        assert_eq!(open.get("MESSAGE"), Some("never closed"));
    }

    #[test]
    fn only_i2p_names_go_to_the_router() {
        let hash = DestHash([9; 32]);
        assert_eq!(To::name(&hash.to_string()), Ok(To::Hash(hash)));
        assert_eq!(
            To::name("Tracker.I2P."),
            Ok(To::Name("tracker.i2p".to_owned()))
        );
        for bad in [
            "example.com",
            "a b.i2p",
            "a.i2p\nSTREAM ACCEPT.i2p",
            "a=b.i2p",
            "\".i2p",
        ] {
            assert!(To::name(bad).is_err(), "{bad:?}");
        }
    }
}
