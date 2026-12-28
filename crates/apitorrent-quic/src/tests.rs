//! Files over a made-up line on this machine.

use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use apitorrent_client::SpkiHash;
use apitorrent_text::Text;
use bytes::Bytes;
use tokio::net::UdpSocket;

use crate::{Answer, Answers, Ask, Line, Listener, Reply};

const MIB: usize = 1024 * 1024;

/// Each byte says where it belongs.
fn content(from: usize, length: usize) -> Bytes {
    let byte = |at: usize| (at * 31 + at / 251 + at / 65_521).to_le_bytes()[0];
    (from..from + length).map(byte).collect()
}

/// Has one file as long as its id says.
#[derive(Clone, Default)]
struct Files {
    /// Bytes that were read for answers.
    read: Arc<AtomicUsize>,
    /// Break off after this many.
    breaks_at: Option<usize>,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "it needn't wait for anything"
)]
impl Answers for Files {
    async fn answer(&self, ask: Ask, _: SocketAddr) -> Reply {
        let refused = |status| Reply {
            status,
            headers: Vec::new(),
            body: Box::pin(futures_util::stream::empty()),
        };
        if ask.token != "right" {
            return refused(401);
        }
        let Ok(length) = ask.id.parse::<usize>() else {
            return refused(404);
        };
        let from = ask.range.map_or(0, |r| r.parse().unwrap());
        let (read, breaks_at) = (self.read.clone(), self.breaks_at);
        let body = futures_util::stream::unfold(from, move |at| {
            let read = read.clone();
            async move {
                if breaks_at.is_some_and(|b| at >= b) {
                    return Some((Err(std::io::Error::other("it is gone")), at));
                }
                // Not as long as a piece.
                let n = (length - at).min(100_000);
                read.fetch_add(n, Ordering::Relaxed);
                (n > 0).then(|| (Ok(content(at, n)), at + n))
            }
        });
        Reply {
            status: 206,
            headers: vec![("Content-Length".into(), (length - from).to_string())],
            body: Box::pin(body),
        }
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Server {
    port: u16,
    key: SpkiHash,
    files: Files,
    _runs: AbortOnDrop,
}

fn server(files: Files) -> Server {
    let listener = Listener::open_at((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    Server {
        port: listener.port(),
        key: listener.key(),
        files: files.clone(),
        _runs: AbortOnDrop(tokio::spawn(listener.run(files))),
    }
}

#[expect(clippy::needless_pass_by_value, reason = "shorter calls")]
fn asks(id: impl ToString, from: usize) -> Ask {
    Ask {
        id: id.to_string(),
        range: (from > 0).then(|| from.to_string()),
        token: "right".into(),
    }
}

impl Server {
    async fn ask(&self, line: &Line, ask: &Ask) -> Result<Answer, Text> {
        line.ask(std::future::ready(Ok((self.port, self.key))), ask)
            .await
    }
}

async fn all(mut answer: Answer) -> Result<Vec<u8>, Text> {
    let mut got = Vec::new();
    while let Some(bytes) = answer.chunk().await? {
        got.extend_from_slice(&bytes);
    }
    Ok(got)
}

#[tokio::test]
async fn files_come_whole() {
    let server = server(Files::default());
    let line = Line::new("127.0.0.1");
    // Nothing, less than a piece, just a piece, and many; and several at once.
    let get = async |length: usize, from: usize| {
        let answer = server.ask(&line, &asks(length, from)).await.unwrap();
        assert_eq!(answer.status(), 206);
        let left = (length - from).to_string();
        assert_eq!(answer.header("content-length"), Some(left.as_str()));
        let got = all(answer).await.unwrap();
        assert!(got == content(from, length - from), "{length} from {from}");
    };
    tokio::join!(
        get(0, 0),
        get(1000, 0),
        get(crate::PIECE, 0),
        get(20 * MIB, 0),
        get(20 * MIB, 7 * MIB + 5),
    );
}

#[tokio::test]
async fn who_may_not_gets_nothing() {
    let server = server(Files::default());
    let line = Line::new("127.0.0.1");
    let mut ask = asks(MIB, 0);
    ask.token = "wrong".into();
    let answer = server.ask(&line, &ask).await.unwrap();
    assert_eq!(answer.status(), 401);
    assert_eq!(all(answer).await.unwrap(), b"");
    assert_eq!(server.files.read.load(Ordering::Relaxed), 0);

    let line = Line::new("127.0.0.1");
    let answer = server.ask(&line, &asks("nothing", 0)).await.unwrap();
    assert_eq!(answer.status(), 404);

    // Another server at that port isn't spoken to.
    let other = SpkiHash([7; 32]);
    let line = Line::new("127.0.0.1");
    let offer = std::future::ready(Ok((server.port, other)));
    assert!(line.ask(offer, &asks(MIB, 0)).await.is_err());
}

#[tokio::test]
async fn what_isnt_needed_isnt_sent() {
    let server = server(Files::default());
    let line = Line::new("127.0.0.1");
    let mut answer = server.ask(&line, &asks(2000 * MIB, 0)).await.unwrap();
    answer.chunk().await.unwrap().unwrap();
    // Someone who takes nothing gets no more than what may be on its way.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let read = || server.files.read.load(Ordering::Relaxed);
    let before = read();
    assert!(before < 200 * MIB, "{before}");
    drop(answer);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stopped = read();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(read(), stopped);
    // The others go on, on the same connection.
    let answer = server.ask(&line, &asks(80 * MIB, 0)).await.unwrap();
    assert_eq!(all(answer).await.unwrap().len(), 80 * MIB);
}

#[tokio::test]
async fn an_end_before_its_time_is_told() {
    let files = Files {
        breaks_at: Some(3 * MIB),
        ..Files::default()
    };
    let broken = server(files);
    let line = Line::new("127.0.0.1");
    let get = async || all(broken.ask(&line, &asks(9 * MIB, 0)).await?).await;
    assert!(get().await.is_err());

    // It connects again after the server was gone.
    let gone = server(Files::default());
    let line = Line::new("127.0.0.1");
    let answer = gone.ask(&line, &asks(500 * MIB, 0)).await.unwrap();
    drop(gone);
    assert!(all(answer).await.is_err());
    let back = server(Files::default());
    let answer = back.ask(&line, &asks(MIB, 0)).await.unwrap();
    assert_eq!(all(answer).await.unwrap().len(), MIB);
}

/// A line that takes time, and loses some packets.
struct Long {
    port: u16,
    dropped: Arc<AtomicU64>,
    _runs: AbortOnDrop,
}

const WAY: Duration = Duration::from_millis(40);

async fn long(server: u16, one_in: u64) -> Long {
    let near = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let far = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    far.connect(("127.0.0.1", server)).await.unwrap();
    let port = near.local_addr().unwrap().port();
    let dropped = Arc::new(AtomicU64::new(0));
    let count = dropped.clone();
    let runs = tokio::spawn(async move {
        type Later = Mutex<VecDeque<(Instant, Vec<u8>)>>;
        let client = Mutex::new(None);
        let (up, down) = (Later::default(), Later::default());
        let busy = AtomicBool::new(true);
        let takes = async |from: &UdpSocket, to: &Later, is_near: bool| {
            let (mut packet, mut n) = (vec![0; 65536], 0u64);
            loop {
                let Ok((length, who)) = from.recv_from(&mut packet).await else {
                    continue;
                };
                if is_near {
                    *client.lock().unwrap() = Some(who);
                }
                n += 1;
                // Not in step with how packets are made.
                if n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32 & 0xFFFF < 65536 / one_in {
                    count.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let later = (Instant::now() + WAY, packet[..length].to_vec());
                to.lock().unwrap().push_back(later);
            }
        };
        let gives = async {
            while busy.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(1)).await;
                let now = Instant::now();
                let due = |q: &Later| {
                    let mut q = q.lock().unwrap();
                    let n = q.partition_point(|(at, _)| *at <= now);
                    q.drain(..n).collect::<Vec<_>>()
                };
                for (_, p) in due(&up) {
                    let _ = far.send(&p).await;
                }
                let to = *client.lock().unwrap();
                for (_, p) in due(&down) {
                    if let Some(to) = to {
                        let _ = near.send_to(&p, to).await;
                    }
                }
            }
        };
        tokio::join!(takes(&near, &up, true), takes(&far, &down, false), gives);
    });
    Long {
        port,
        dropped,
        _runs: AbortOnDrop(runs),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_line_that_loses_packets() {
    let server = server(Files::default());
    let long = long(server.port, 12).await;
    let line = Line::new("127.0.0.1");
    let offer = std::future::ready(Ok((long.port, server.key)));
    let start = Instant::now();
    let answer = line.ask(offer, &asks(12 * MIB, 0)).await.unwrap();
    let got = all(answer).await.unwrap();
    let took = start.elapsed();
    assert!(got == content(0, 12 * MIB));
    assert!(long.dropped.load(Ordering::Relaxed) > 100);
    // The usual senders need minutes.
    assert!(took < Duration::from_secs(20), "{took:?}");
}
