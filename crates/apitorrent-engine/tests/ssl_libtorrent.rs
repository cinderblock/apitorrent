//! SSL torrents with libtorrent on the other side, over TCP and uTP, in both directions.
//!
//! It takes Python with libtorrent (`pip install libtorrent`), on this machine or in a container
//! that shares its network and the folder for temporary files:
//!
//! ```sh
//! LIBTORRENT_PYTHON="python3" cargo test -p apitorrent-engine --test ssl_libtorrent -- --ignored
//! ```

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::ssl::PeerCertificate;
use apitorrent_engine::{AddTorrent, Session, SessionConfig, TorrentHandle};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use tokio::io::{AsyncBufReadExt as _, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

#[expect(dead_code, reason = "other tests use the rest")]
mod publisher;
use publisher::{Order, Publisher};

const NAME: &str = "An Album (2026) [FLAC].bin";
const PATIENCE: Duration = Duration::from_secs(30);

/// The 2048-bit group of RFC 7919. libtorrent wants a file with one.
const DH: &str = "-----BEGIN DH PARAMETERS-----
MIIBCAKCAQEA//////////+t+FRYortKmq/cViAnPTzx2LnFg84tNpWp4TZBFGQz
+8yTnc4kmz75fS/jY2MMddj2gbICrsRhetPfHtXV/WVhJDP1H18GbtCFY2VVPe0a
87VXE15/V8k1mE8McODmi3fipona8+/och3xWKE2rec1MKzKT0g6eXq8CrGCsyT7
YdEIqUuyyOP7uWrat2DX9GgdT0Kj3jlN9K5W7edjcrsZCwenyO4KbXCeAvzhzffi
7MA0BM0oNC9hkXL+nOmFg/+OTxIy7vKBg8P+OxtMb61zO7X8vC7CIAXFjvGDfRaD
ssbzSibBsu/6iGtCOGEoXJf//////////wIBAg==
-----END DH PARAMETERS-----
";

fn data() -> Vec<u8> {
    (0..2_000_000u32)
        .map(|i| u8::try_from((i * 7 + i / 255) % 251).unwrap())
        .collect()
}

/// libtorrent, stopped when this is dropped.
struct Libtorrent {
    _child: Child,
    says: Lines<BufReader<ChildStdout>>,
    port: u16,
}

impl Libtorrent {
    /// Start it, and wait until it listens.
    async fn start(python: &str, folder: &Path, utp: bool, connect: Option<u16>) -> Self {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let script = folder.join("peer.py");
        std::fs::write(&script, include_str!("ssl_libtorrent/peer.py")).unwrap();
        let mut words = python.split_whitespace();
        let mut command = Command::new(words.next().expect("LIBTORRENT_PYTHON is empty"));
        command.args(words).arg(&script).arg(folder);
        command.arg(port.to_string());
        command.arg(if utp { "utp" } else { "tcp" });
        command.args(connect.map(|p| p.to_string()));
        // It ends with its input.
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        command.kill_on_drop(true);
        let mut child = command.spawn().expect("couldn't run LIBTORRENT_PYTHON");
        let says = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut this = Self {
            _child: child,
            says,
            port,
        };
        this.said("listening").await;
        this
    }

    /// Wait until it has everything.
    async fn seeds(&mut self) {
        self.said("seeding").await;
    }

    async fn said(&mut self, what: &str) {
        let said = async {
            while let Some(line) = self.says.next_line().await.unwrap() {
                println!("{line}");
                if line == what {
                    return;
                }
            }
            panic!("libtorrent ended");
        };
        tokio::time::timeout(PATIENCE, said)
            .await
            .unwrap_or_else(|_| panic!("libtorrent isn't {what}"));
    }
}

struct Ours {
    session: Session,
    handle: TorrentHandle,
}

async fn ours(
    torrent: &Arc<Torrent>,
    dir: &Path,
    utp: bool,
    (cert, key): (String, String),
) -> Ours {
    let config = SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        utp,
        ..SessionConfig::default()
    };
    let session = Session::start(config).await.unwrap();
    let handle = session
        .add_torrent(AddTorrent {
            certificate: Some(PeerCertificate::from_pem(&cert, &key).unwrap()),
            ..AddTorrent::new(torrent.clone(), dir)
        })
        .unwrap();
    Ours { session, handle }
}

/// One transfer. `they_dial`: libtorrent connects to us. `they_seed`: it has the data.
async fn transfer(python: &str, version: Version, utp: bool, they_dial: bool, they_seed: bool) {
    println!("{version:?}, uTP: {utp}, they dial: {they_dial}, they seed: {they_seed}");
    let publisher = Publisher::new();
    let bytes = TorrentBuilder::new(NAME, version)
        .piece_length(64 * 1024)
        .file(FileSource::from_bytes(&[], data()))
        .ssl_cert(publisher.root.as_str())
        .build()
        .unwrap();
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());

    let theirs = tempfile::tempdir().unwrap();
    let mine = tempfile::tempdir().unwrap();
    let put = |name: &str, bytes: &[u8]| std::fs::write(theirs.path().join(name), bytes).unwrap();
    std::fs::create_dir(theirs.path().join("files")).unwrap();
    // The names as publishers write them: an exact one, and `*` in the common name alone.
    let (cert, key) = publisher.sign(Order::common(NAME));
    put("a.torrent", &bytes);
    put("cert.pem", cert.as_bytes());
    put("key.pem", key.as_bytes());
    put("dh.pem", DH.as_bytes());
    let seed = if they_seed {
        theirs.path().join("files")
    } else {
        mine.path().to_owned()
    };
    std::fs::write(seed.join(NAME), data()).unwrap();

    let us = ours(
        &torrent,
        mine.path(),
        utp,
        publisher.sign(Order::common("*")),
    )
    .await;
    let our_port = us.session.listen_addr().port();
    let mut lt = Libtorrent::start(python, theirs.path(), utp, they_dial.then_some(our_port)).await;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], lt.port));
    if they_seed {
        lt.seeds().await;
    }
    let done = async {
        let finished = async {
            if they_seed {
                us.handle.wait_finished().await;
            } else {
                lt.seeds().await;
            }
        };
        let dial = async {
            loop {
                if !they_dial {
                    us.handle.add_peers([addr]).await;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        tokio::select! {
            () = finished => {}
            () = dial => {}
        }
    };
    tokio::time::timeout(PATIENCE, done)
        .await
        .unwrap_or_else(|_| panic!("timed out: {:?}", us.handle.stats()));
    let got = if they_seed {
        mine.path().join(NAME)
    } else {
        theirs.path().join("files").join(NAME)
    };
    // libtorrent may still be writing.
    for _ in 0..100 {
        if std::fs::read(&got).is_ok_and(|b| b == data()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the file isn't what was sent");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "takes Python with libtorrent, in LIBTORRENT_PYTHON"]
async fn transfers_with_libtorrent() {
    let python = std::env::var("LIBTORRENT_PYTHON").expect("LIBTORRENT_PYTHON isn't set");
    for version in [Version::V1, Version::V2, Version::Hybrid] {
        for utp in [false, true] {
            for they_dial in [false, true] {
                for they_seed in [false, true] {
                    transfer(&python, version, utp, they_dial, they_seed).await;
                }
            }
        }
    }
}
