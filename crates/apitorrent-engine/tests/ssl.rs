//! SSL torrents between sessions: who gets the data, and who gets nothing.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use apitorrent_engine::ssl::{CertificateProblem, PeerCertificate};
use apitorrent_engine::{AddTorrent, Session, SessionConfig, TorrentHandle, Transport};
use apitorrent_metainfo::{FileSource, Sha1Hash, Torrent, TorrentBuilder, Version};
use apitorrent_mse::{MseConfig, MseStream, Policy};
use apitorrent_wire::{HANDSHAKE_LEN, Handshake, PeerId, Reserved};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

mod publisher;
use publisher::{HOUR, Order, Publisher};

const NAME: &str = "file.bin";

fn config() -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    }
}

fn data() -> Vec<u8> {
    (0..300_000u32)
        .map(|i| u8::try_from((i * 7 + i / 255) % 251).unwrap())
        .collect()
}

fn torrent(root: Option<&str>, version: Version) -> Arc<Torrent> {
    let mut torrent = TorrentBuilder::new(NAME, version)
        .piece_length(32 * 1024)
        .file(FileSource::from_bytes(&[], data()));
    if let Some(root) = root {
        torrent = torrent.ssl_cert(root);
    }
    Arc::new(Torrent::from_bytes(&torrent.build().unwrap()).unwrap())
}

fn certificate(publisher: &Publisher, order: Order<'_>) -> PeerCertificate {
    let (cert, key) = publisher.sign(order);
    PeerCertificate::from_pem(&cert, &key).unwrap()
}

struct Peer {
    session: Session,
    handle: TorrentHandle,
    dir: tempfile::TempDir,
}

impl Peer {
    async fn start(
        config: SessionConfig,
        torrent: &Arc<Torrent>,
        certificate: Option<PeerCertificate>,
        seeds: bool,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        if seeds {
            std::fs::write(dir.path().join(NAME), data()).unwrap();
        }
        let session = Session::start(config).await.unwrap();
        let handle = session
            .add_torrent(AddTorrent {
                certificate,
                ..AddTorrent::new(torrent.clone(), dir.path())
            })
            .unwrap();
        let peer = Self {
            session,
            handle,
            dir,
        };
        // Its files are checked, whether or not it has a certificate.
        eventually("the check", || peer.handle.checked().is_some()).await;
        // The first stats come right after it.
        eventually("its stats", || !peer.handle.stats().entries.is_empty()).await;
        peer
    }

    fn addr(&self) -> SocketAddr {
        self.session.listen_addr()
    }

    fn problem(&self) -> Option<CertificateProblem> {
        self.handle.stats().entries[0].certificate
    }

    fn runs(&self) -> bool {
        !self.handle.stats().entries[0].paused
    }

    async fn finish(&self) {
        let done = tokio::time::timeout(Duration::from_secs(30), self.handle.wait_finished());
        done.await
            .unwrap_or_else(|_| panic!("download timed out: {:?}", self.handle.stats()));
        assert_eq!(std::fs::read(self.dir.path().join(NAME)).unwrap(), data());
    }
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..300 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn handshake(hash: Sha1Hash) -> Handshake {
    Handshake {
        reserved: Reserved::default(),
        info_hash: hash,
        peer_id: PeerId(*b"-XX0000-ordinarypeer"),
    }
}

/// Whether a stream ends without a byte.
async fn ends_silently(mut io: impl tokio::io::AsyncRead + Unpin) -> bool {
    let mut got = [0; HANDSHAKE_LEN];
    let read = tokio::time::timeout(Duration::from_secs(15), io.read(&mut got)).await;
    matches!(read.expect("it stayed open"), Ok(0) | Err(_))
}

async fn transfers(utp: bool, version: Version) {
    let publisher = Publisher::new();
    let torrent = torrent(Some(&publisher.root), version);
    let config = || SessionConfig { utp, ..config() };
    let ours = |order| Some(certificate(&publisher, order));
    let slow = SessionConfig {
        upload_rate: 150_000,
        ..config()
    };
    let seeder = Peer::start(slow, &torrent, ours(Order::torrent(&[NAME])), true).await;
    let leecher = Peer::start(config(), &torrent, ours(Order::common("*")), false).await;
    assert_eq!((seeder.problem(), leecher.problem()), (None, None));
    leecher.handle.add_peers([seeder.addr()]).await;

    let expected = if utp { Transport::Utp } else { Transport::Tcp };
    let mut links = Vec::new();
    while !leecher.handle.stats().finished && links.len() < 1000 {
        for side in [&leecher, &seeder] {
            let peers = side.handle.peers().await;
            // One still being dialed has no transport yet.
            let on = peers.iter().filter(|p| !p.client.is_empty());
            links.extend(on.map(|p| (p.transport, p.encrypted)));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    leecher.finish().await;
    assert!(!links.is_empty());
    assert!(links.iter().all(|l| *l == (expected, true)), "{links:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfers_over_tcp() {
    transfers(false, Version::V1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transfers_over_utp() {
    transfers(true, Version::Hybrid).await;
}

/// Without a certificate that is good, it stays off the network. With one, it goes on by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn does_nothing_until_it_has_a_good_certificate() {
    let publisher = Publisher::new();
    let torrent = torrent(Some(&publisher.root), Version::V1);
    let named = Order::torrent(&[NAME]);
    let good = || Some(certificate(&publisher, named));
    let seeder = Peer::start(config(), &torrent, good(), true).await;

    let leecher = Peer::start(config(), &torrent, None, false).await;
    assert_eq!(leecher.problem(), Some(CertificateProblem::Missing));
    let expired = Order {
        until: SystemTime::now() - HOUR / 2,
        ..named
    };
    for (what, bad) in [
        (
            CertificateProblem::OtherIssuer,
            certificate(&Publisher::new(), named),
        ),
        (
            CertificateProblem::OtherTorrent,
            certificate(&publisher, Order::torrent(&["other.bin"])),
        ),
        (
            CertificateProblem::Expired,
            certificate(&publisher, expired),
        ),
    ] {
        leecher.handle.set_certificate(0, Some(bad)).await;
        eventually("the problem", || leecher.problem() == Some(what)).await;
        // Asked to run, it still doesn't, from either side.
        leecher.handle.resume().await;
        leecher.handle.add_peers([seeder.addr()]).await;
        seeder.handle.add_peers([leecher.addr()]).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!leecher.runs());
        assert_eq!(leecher.problem(), Some(what));
        assert_eq!(leecher.session.connections(), 0);
        assert_eq!(seeder.session.connections(), 0);
    }

    leecher.handle.set_certificate(0, good()).await;
    leecher.handle.add_peers([seeder.addr()]).await;
    leecher.finish().await;
    assert_eq!(leecher.problem(), None);

    // Paused by hand, a certificate doesn't start it.
    leecher.handle.pause().await;
    leecher.handle.set_certificate(0, None).await;
    // Its stats show the pause by then too.
    let missing = Some(CertificateProblem::Missing);
    eventually("its loss", || leecher.problem() == missing).await;
    leecher.handle.set_certificate(0, good()).await;
    eventually("the certificate", || leecher.problem().is_none()).await;
    assert!(!leecher.runs());
}

/// A certificate that isn't valid yet starts the torrent when it is, and stops it at its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follows_the_dates_of_the_certificate() {
    let publisher = Publisher::new();
    let torrent = torrent(Some(&publisher.root), Version::V1);
    let named = Order::torrent(&[NAME]);
    let slow = SessionConfig {
        upload_rate: 20_000,
        ..config()
    };
    let good = certificate(&publisher, named);
    let seeder = Peer::start(slow, &torrent, Some(good), true).await;

    let now = SystemTime::now();
    let short = Order {
        from: now + Duration::from_secs(3),
        until: now + Duration::from_secs(8),
        ..named
    };
    let short = certificate(&publisher, short);
    let leecher = Peer::start(config(), &torrent, Some(short), false).await;
    assert_eq!(leecher.problem(), Some(CertificateProblem::NotYetValid));
    assert!(!leecher.runs());
    // Someone to connect to, so it looks every second.
    leecher.handle.add_peers([seeder.addr()]).await;

    eventually("its start", || leecher.runs()).await;
    eventually("a connection", || seeder.session.connections() == 1).await;
    eventually("its end", || !leecher.runs()).await;
    assert_eq!(leecher.problem(), Some(CertificateProblem::Expired));
    assert!(!leecher.handle.stats().finished);
    eventually("the connection's end", || seeder.session.connections() == 0).await;
}

/// An ordinary connection doesn't reach an SSL torrent, not even to learn that it is here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_peer_gets_nothing() {
    let publisher = Publisher::new();
    let locked = torrent(Some(&publisher.root), Version::V1);
    let hash = locked.info.info_hashes().get_v1().unwrap();
    let ours = certificate(&publisher, Order::torrent(&[NAME]));
    let seeder = Peer::start(config(), &locked, Some(ours), true).await;

    // The same session answers for an ordinary torrent.
    let open = torrent(None, Version::V1);
    let open_hash = open.info.info_hashes().get_v1().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(NAME), data()).unwrap();
    let add = AddTorrent::new(open, dir.path());
    let ordinary = seeder.session.add_torrent(add).unwrap();
    ordinary.wait_finished().await;

    let mut plain = TcpStream::connect(seeder.addr()).await.unwrap();
    plain
        .write_all(&handshake(open_hash).encode())
        .await
        .unwrap();
    let mut answer = [0; HANDSHAKE_LEN];
    plain.read_exact(&mut answer).await.unwrap();
    assert_eq!(answer[28..48], open_hash.0);

    let mut plain = TcpStream::connect(seeder.addr()).await.unwrap();
    plain.write_all(&handshake(hash).encode()).await.unwrap();
    assert!(ends_silently(plain).await);

    // With MSE the ordinary one is found by its hash, and the other one isn't.
    let mse = async |hash: Sha1Hash| {
        let io = TcpStream::connect(seeder.addr()).await.unwrap();
        let config = MseConfig::new(Policy::Required);
        MseStream::connect(io, hash, &handshake(hash).encode(), config).await
    };
    let mut met = mse(open_hash).await.unwrap();
    met.read_exact(&mut answer).await.unwrap();
    assert!(mse(hash).await.is_err());

    // TLS doesn't reach the ordinary one either.
    let roots = Arc::new(rustls::RootCertStore::empty());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let io = TcpStream::connect(seeder.addr()).await.unwrap();
    let name = open_hash.to_hex().try_into().unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(tls)).connect(name, io);
    let e = tls.await.unwrap_err().to_string();
    assert!(!e.contains("certificate"), "it showed a certificate: {e}");
}

/// A peer that doesn't answer TLS is never tried in another way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn never_connects_in_the_open() {
    let publisher = Publisher::new();
    let torrent = torrent(Some(&publisher.root), Version::V1);
    let ours = certificate(&publisher, Order::torrent(&[NAME]));
    let no_utp = SessionConfig {
        utp: false,
        ..config()
    };
    let leecher = Peer::start(no_utp, &torrent, Some(ours), false).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = [listener.local_addr().unwrap()];

    leecher.handle.add_peers(peer).await;
    let mut came = 0;
    let watch = async {
        loop {
            let (mut io, _) = listener.accept().await.unwrap();
            let mut first = [0; 6];
            io.read_exact(&mut first).await.unwrap();
            assert_eq!(
                (first[0], first[5]),
                (0x16, 1),
                "not a TLS hello: {first:?}"
            );
            came += 1;
            io.write_all(&handshake(Sha1Hash([0; 20])).encode())
                .await
                .unwrap();
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), watch).await;
    assert!(came > 0, "it never connected");
}
