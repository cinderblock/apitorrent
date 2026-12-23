//! One connection: str0m between the hub's datagrams and a byte stream.

use std::fmt;
use std::net::SocketAddr;
use std::ops::ControlFlow;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use str0m::channel::{ChannelConfig, ChannelId};
use str0m::config::{DtlsVersion, Fingerprint};
use str0m::ice::IceCreds;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};
use tokio::io::{
    AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, DuplexStream, ReadBuf,
};
use tokio::sync::mpsc;

use crate::Error;
use crate::hub::{Datagram, Hub, Reach, Seat, may_try};
use crate::sdp::{Description, Setup};
use crate::stun;

/// The most sent as one message. Every browser takes this much.
const MESSAGE: usize = 16 * 1024;

/// Bytes between the driver and whoever reads and writes the stream, each way.
const PIPE: usize = 64 * 1024;

/// What str0m may hold that hasn't been sent, and when to give it more.
const SEND_BUFFER: usize = 256 * 1024;
const SEND_LOW: usize = 128 * 1024;

/// With this much read by nobody, the other side's data is dropped until there is less than
/// `RESUME`. SCTP sends it again, slower: str0m takes data off SCTP at once, so its own
/// window never closes.
const PAUSE: usize = 1024 * 1024;
const RESUME: usize = 512 * 1024;

/// How long a connection may be without its path before it is given up.
const LOST: Duration = Duration::from_secs(20);

/// How long the last bytes may take to be read once the other side has closed.
const LINGER: Duration = Duration::from_secs(10);

/// The addresses str0m believes we have. It tells nobody: descriptions are written by
/// [`Description::write`], and the port sends from wherever it is.
fn nominal(v6: bool) -> SocketAddr {
    let addr = if v6 { "[2001:db8::1]:9" } else { "192.0.2.1:9" };
    addr.parse().expect("an address")
}

/// An open data channel, in order and without loss.
#[derive(Debug)]
pub struct Channel {
    pub stream: Stream,
    /// The other side's address, the one ICE chose.
    pub remote: SocketAddr,
}

/// A data channel's bytes. Message boundaries aren't kept: BitTorrent has its own.
#[derive(Debug)]
pub struct Stream(DuplexStream);

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// What both an offer and an answer start from.
struct Side {
    /// 20 KiB, so it stays in one place.
    rtc: Box<Rtc>,
    seat: Seat,
    datagrams: mpsc::Receiver<Datagram>,
    local: bool,
}

impl fmt::Debug for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Side")
            .field("seat", &self.seat)
            .finish_non_exhaustive()
    }
}

impl Side {
    fn new(hub: &Hub, reach: &Reach) -> Result<(Self, Description), Error> {
        let creds = IceCreds::new();
        let (seat, datagrams) = hub.seat(&creds.ufrag)?;
        let rtc = Rtc::builder()
            .set_local_ice_credentials(creds.clone())
            // Never anything newer: 1.3 packs its records so that their first byte could be
            // another protocol's on the same port.
            .set_dtls_version(DtlsVersion::Dtls12)
            .set_sctp_max_buffered_amount(SEND_BUFFER)
            .clear_codecs()
            .build(Instant::now());
        let mut rtc = Box::new(rtc);
        for v6 in [false, true] {
            if hub.carries(v6) {
                let host = Candidate::host(nominal(v6), "udp").map_err(str0m::RtcError::from)?;
                rtc.add_local_candidate(host);
            }
        }
        let fingerprint = rtc.direct_api().local_dtls_fingerprint().bytes.clone();
        let description = Description {
            ufrag: creds.ufrag,
            password: creds.pass,
            fingerprint: fingerprint
                .try_into()
                .map_err(|_| Error::Sdp("our certificate has no SHA-256 fingerprint"))?,
            setup: Setup::Either,
            mid: "0".to_owned(),
            candidates: reach.addresses.clone(),
        };
        let side = Self {
            rtc,
            seat,
            datagrams,
            local: reach.local,
        };
        Ok((side, description))
    }

    /// Both descriptions are known: start. `offered` when the first was ours, and `active`
    /// when we open the DTLS connection.
    fn start(mut self, theirs: Description, offered: bool, active: bool) -> Result<Driver, Error> {
        let mut api = self.rtc.direct_api();
        api.set_ice_controlling(offered);
        api.set_remote_ice_credentials(IceCreds {
            ufrag: theirs.ufrag,
            pass: theirs.password,
        });
        api.set_remote_fingerprint(Fingerprint {
            hash_func: "sha-256".to_owned(),
            bytes: theirs.fingerprint.to_vec(),
        });
        api.start_dtls(active)?;
        api.start_sctp(active);
        if offered {
            api.create_data_channel(ChannelConfig {
                label: "bittorrent".to_owned(),
                ..ChannelConfig::default()
            });
        }
        let hub = self.seat.hub();
        for addr in theirs.candidates {
            if may_try(addr.ip(), self.local)
                && hub.allows(addr.ip())
                && let Ok(candidate) = Candidate::host(addr, "udp")
            {
                self.rtc.add_remote_candidate(candidate);
            }
        }
        Ok(Driver {
            rtc: self.rtc,
            seat: self.seat,
            datagrams: self.datagrams,
            channel: None,
            remote: None,
            unread: Vec::new(),
            read: 0,
            paused: false,
            lost: None,
        })
    }
}

/// An offer of ours that nobody has answered yet. Dropped, it can't be answered any more.
#[derive(Debug)]
pub struct Offer {
    side: Side,
}

impl Offer {
    /// The other side's answer: connect to it, or give up after `limit`.
    pub async fn accept(self, answer: &str, limit: Duration) -> Result<Channel, Error> {
        let theirs = Description::read(answer)?;
        let active = match theirs.setup {
            Setup::Passive => true,
            Setup::Active => false,
            Setup::Either => return Err(Error::Sdp("it answers without choosing")),
        };
        self.side.start(theirs, true, active)?.open(limit).await
    }
}

/// An answer of ours to someone's offer, to be sent to them.
#[derive(Debug)]
pub struct Answer {
    side: Side,
    theirs: Description,
    active: bool,
}

impl Answer {
    /// Wait for the other side to connect with our answer, or give up after `limit`.
    pub async fn connect(self, limit: Duration) -> Result<Channel, Error> {
        let driver = self.side.start(self.theirs, false, self.active)?;
        driver.open(limit).await
    }
}

impl Hub {
    /// Make an offer. The text goes to the other side by whatever way there is.
    pub fn offer(&self, reach: &Reach) -> Result<(String, Offer), Error> {
        let (side, description) = Side::new(self, reach)?;
        Ok((description.write(), Offer { side }))
    }

    /// Answer an offer.
    pub fn answer(&self, offer: &str, reach: &Reach) -> Result<(String, Answer), Error> {
        let theirs = Description::read(offer)?;
        let active = theirs.setup != Setup::Active;
        let (side, mut description) = Side::new(self, reach)?;
        description.setup = if active {
            Setup::Active
        } else {
            Setup::Passive
        };
        description.mid.clone_from(&theirs.mid);
        let answer = Answer {
            side,
            theirs,
            active,
        };
        Ok((description.write(), answer))
    }
}

struct Driver {
    rtc: Box<Rtc>,
    seat: Seat,
    datagrams: mpsc::Receiver<Datagram>,
    channel: Option<ChannelId>,
    /// Where the last DTLS went, which is the path ICE chose.
    remote: Option<SocketAddr>,
    /// What has arrived and nobody has read; the first `read` bytes have been.
    unread: Vec<u8>,
    read: usize,
    paused: bool,
    lost: Option<Instant>,
}

impl Driver {
    async fn open(mut self, limit: Duration) -> Result<Channel, Error> {
        let opening = async {
            loop {
                let next = self.pump().await?;
                if let (Some(_), Some(remote)) = (self.channel, self.remote) {
                    return Ok::<_, Error>(remote);
                }
                self.wait(next).await?;
            }
        };
        let remote = tokio::time::timeout(limit, opening)
            .await
            .map_err(|_| Error::Timeout)??;
        let (ours, theirs) = tokio::io::duplex(PIPE);
        tokio::spawn(async move {
            if let Err(error) = self.run(ours).await {
                tracing::debug!(%error, "WebRTC connection ended");
            }
        });
        Ok(Channel {
            stream: Stream(theirs),
            remote,
        })
    }

    /// Wait for a datagram, or for the time str0m wants to be woken at.
    async fn wait(&mut self, next: Instant) -> Result<(), Error> {
        tokio::select! {
            datagram = self.datagrams.recv() => self.receive(&datagram.ok_or(Error::PortClosed)?),
            () = tokio::time::sleep_until(next.into()) => self.tick(),
        }
    }

    fn tick(&mut self) -> Result<(), Error> {
        Ok(self.rtc.handle_input(Input::Timeout(Instant::now()))?)
    }

    fn receive(&mut self, datagram: &Datagram) -> Result<(), Error> {
        let from = datagram.from;
        let check = stun::Message::parse(&datagram.bytes).is_some();
        if !check && self.paused {
            return Ok(());
        }
        let to = nominal(from.is_ipv6());
        // What isn't even a message of the protocol says nothing about the connection.
        let Ok(contents) = Receive::new(Protocol::Udp, from, to, &datagram.bytes) else {
            return Ok(());
        };
        let input = Input::Receive(datagram.at, contents);
        // A check is signed, so it shows that the address is the other side's.
        if !self.rtc.accepts(&input) || (check && !self.seat.claim(from)) {
            return Ok(());
        }
        Ok(self.rtc.handle_input(input)?)
    }

    /// Send and take in what str0m has ready, and learn when it has more.
    async fn pump(&mut self) -> Result<Instant, Error> {
        loop {
            match self.rtc.poll_output()? {
                Output::Timeout(next) => {
                    if self.lost.is_some_and(|since| since.elapsed() > LOST) {
                        return Err(Error::Timeout);
                    }
                    if !self.rtc.is_alive() {
                        return Err(Error::Closed);
                    }
                    return Ok(next);
                }
                Output::Transmit(t) => {
                    if stun::Message::parse(&t.contents).is_none() {
                        self.remote = Some(t.destination);
                    }
                    self.seat.send(&t.contents, t.destination).await;
                }
                Output::Event(event) => {
                    if self.on_event(event).is_break() {
                        return Err(Error::Closed);
                    }
                }
            }
        }
    }

    fn on_event(&mut self, event: Event) -> ControlFlow<()> {
        match event {
            Event::ChannelOpen(id, _) => {
                if self.channel.is_none() {
                    self.channel = Some(id);
                    if let Some(mut channel) = self.rtc.channel(id) {
                        channel.set_buffered_amount_low_threshold(SEND_LOW);
                    }
                }
            }
            Event::ChannelData(data) => {
                // One channel is all there is to a peer; what comes on another is nobody's.
                if self.channel == Some(data.id) {
                    if self.read > 0 {
                        self.unread.drain(..self.read);
                        self.read = 0;
                    }
                    self.unread.extend_from_slice(&data.data);
                    self.paused |= self.unread.len() > PAUSE;
                }
            }
            Event::ChannelClose(id) if self.channel == Some(id) => return ControlFlow::Break(()),
            Event::Closed => return ControlFlow::Break(()),
            Event::IceConnectionStateChange(state) => {
                self.lost = state
                    .is_disconnected()
                    .then(|| self.lost.unwrap_or_else(Instant::now));
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }

    /// Hand `bytes` to str0m. `false` when it has too much already.
    fn write(&mut self, bytes: &[u8]) -> Result<bool, Error> {
        let Some(mut channel) = self.channel.and_then(|id| self.rtc.channel(id)) else {
            return Err(Error::Closed);
        };
        Ok(channel.write(true, bytes)?)
    }

    async fn run(mut self, pipe: DuplexStream) -> Result<(), Error> {
        let (mut from_app, mut to_app) = tokio::io::split(pipe);
        let result = self.relay(&mut from_app, &mut to_app).await;
        if result.is_ok() {
            // Ours to close. Say so, as far as that goes without waiting.
            let _ = self.rtc.close();
            let _ = self.pump().await;
        } else {
            let rest = &self.unread[self.read..];
            let _ = tokio::time::timeout(LINGER, to_app.write_all(rest)).await;
        }
        result
    }

    /// Carry bytes both ways until our side closes (`Ok`) or the connection ends.
    async fn relay(
        &mut self,
        from_app: &mut (impl AsyncRead + Unpin),
        to_app: &mut (impl AsyncWrite + Unpin),
    ) -> Result<(), Error> {
        let mut out = vec![0; MESSAGE];
        let mut filled = 0;
        loop {
            let next = self.pump().await?;
            if filled > 0 {
                // str0m's clock stands still while nothing happens; what is sent is timed.
                self.tick()?;
                if self.write(&out[..filled])? {
                    filled = 0;
                    continue;
                }
            }
            let unread = &self.unread[self.read..];
            tokio::select! {
                datagram = self.datagrams.recv() => {
                    self.receive(&datagram.ok_or(Error::PortClosed)?)?;
                }
                () = tokio::time::sleep_until(next.into()) => self.tick()?,
                n = from_app.read(&mut out), if filled == 0 => match n {
                    Ok(0) | Err(_) => return Ok(()),
                    Ok(n) => filled = n,
                },
                n = to_app.write(unread), if !unread.is_empty() => match n {
                    Ok(0) | Err(_) => return Ok(()),
                    Ok(n) => {
                        self.read += n;
                        if self.unread.len() - self.read < RESUME {
                            self.paused = false;
                        }
                        if self.read == self.unread.len() {
                            self.read = 0;
                            // An idle peer keeps no buffer.
                            self.unread = Vec::new();
                        }
                    }
                },
            }
        }
    }
}
