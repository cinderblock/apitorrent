use std::sync::Arc;
use std::time::{Duration, SystemTime};

use apitorrent_metainfo::{FileSource, Info, Sha1Hash, Torrent, TorrentBuilder, Version};
use rustls::ClientConfig;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{
    Access, BadCertificate, CertificateProblem, PeerCertificate, Root, Tls, accept,
    certificate_problem, connect, provider, publisher_valid_until,
};

#[path = "../../tests/publisher/mod.rs"]
mod publisher;
use publisher::{HOUR, Order, Publisher};

const NAME: &str = "My Album (2024) [FLAC]";
const PATIENCE: Duration = Duration::from_secs(5);

fn info(name: &str, root: Option<&str>) -> Info {
    let mut torrent =
        TorrentBuilder::new(name, Version::V1).file(FileSource::from_bytes(&[], b"data".to_vec()));
    if let Some(root) = root {
        torrent = torrent.ssl_cert(root);
    }
    Torrent::from_bytes(&torrent.build().unwrap()).unwrap().info
}

fn certificate(publisher: &Publisher, order: Order<'_>) -> PeerCertificate {
    let (cert, key) = publisher.sign(order);
    PeerCertificate::from_pem(&cert, &key).unwrap()
}

#[test]
fn a_certificate_is_for_a_torrent_by_name() {
    let publisher = Publisher::new();
    let problem = |torrent: &str, order| {
        let info = info(torrent, Some(&publisher.root));
        let certificate = certificate(&publisher, order);
        certificate_problem(&info, Some(&certificate), SystemTime::now())
    };
    let other = Some(CertificateProblem::OtherTorrent);

    assert_eq!(problem(NAME, Order::torrent(&[NAME])), None);
    assert_eq!(problem(NAME, Order::torrent(&["*"])), None);
    assert_eq!(problem(NAME, Order::common(NAME)), None);
    assert_eq!(problem(NAME, Order::common("*")), None);
    assert_eq!(problem("音楽.flac", Order::common("音楽.flac")), None);
    let several = Order {
        alternative: &["Another", NAME],
        ..Order::common("x")
    };
    assert_eq!(problem(NAME, several), None);

    assert_eq!(problem(NAME, Order::torrent(&["Another"])), other);
    assert_eq!(problem(NAME, Order::common("Another")), other);
    // Byte for byte: no patterns, no other case, no part of it.
    assert_eq!(problem("a.example", Order::torrent(&["*.example"])), other);
    assert_eq!(
        problem(NAME, Order::common("my album (2024) [flac]")),
        other
    );
    assert_eq!(problem(NAME, Order::common("My Album")), other);
    let nameless = Order {
        common: None,
        ..Order::common("")
    };
    assert_eq!(problem(NAME, nameless), other);
}

#[test]
fn what_is_wrong_with_a_certificate() {
    let publisher = Publisher::new();
    let torrent = info(NAME, Some(&publisher.root));
    let now = SystemTime::now();
    let good = certificate(&publisher, Order::torrent(&[NAME]));
    let problem = |c: &PeerCertificate, at| certificate_problem(&torrent, Some(c), at);

    let missing = certificate_problem(&torrent, None, now);
    assert_eq!(missing, Some(CertificateProblem::Missing));
    assert_eq!(problem(&good, now), None);
    for (at, what) in [
        (now + 2 * HOUR, CertificateProblem::Expired),
        (now - 2 * HOUR, CertificateProblem::NotYetValid),
        (now + 48 * HOUR, CertificateProblem::RootExpired),
    ] {
        assert_eq!(problem(&good, at), Some(what));
    }

    let named = Order::torrent(&[NAME]);
    let stranger = certificate(&Publisher::new(), named);
    let old = certificate(
        &publisher,
        Order {
            from: now - 10 * HOUR,
            until: now - 9 * HOUR,
            ..Order::torrent(&["Another"])
        },
    );
    let client_only = certificate(
        &publisher,
        Order {
            client_only: true,
            ..named
        },
    );
    for (certificate, what) in [
        (stranger, CertificateProblem::OtherIssuer),
        // What is wrong for good comes before dates.
        (old, CertificateProblem::OtherTorrent),
        (client_only, CertificateProblem::WrongUse),
    ] {
        assert_eq!(problem(&certificate, now), Some(what));
    }

    let garbled = info(NAME, Some("not a certificate"));
    let bad_root = certificate_problem(&garbled, Some(&good), now);
    assert_eq!(bad_root, Some(CertificateProblem::BadRoot));
    // An ordinary torrent needs none.
    let ordinary = info(NAME, None);
    assert_eq!(certificate_problem(&ordinary, None, now), None);
    assert!(matches!(Access::of(&ordinary, Some(&good)), Access::Open));
    assert_eq!(publisher_valid_until(&ordinary), None);
    assert!(publisher_valid_until(&torrent).unwrap() > now + 23 * HOUR);
}

/// Made with `openssl req -x509 -x509v1`.
const VERSION_1: &str = "\
-----BEGIN CERTIFICATE-----
MIH5MIGhAhRY1H40Ptf1OFxlAZTUjT8qS0vPvzAKBggqhkjOPQQDAjAAMB4XDTI2
MTIyMzA5MzExNloXDTM2MTIyMDA5MzExNlowADBZMBMGByqGSM49AgEGCCqGSM49
AwEHA0IABOkqPPcSeoS1VrLTp+TUvJt4sp49eDXLVzxPs1Oiz4bkGI9akf7CWIcd
BOnT6eryBVNgo0qzRt/shYQQdSKbKyswCgYIKoZIzj0EAwIDRwAwRAIgCaOOdrIf
OfRtIXZDaeHaoH6+gUAvEtq+ls8QZskc40MCIHmSAv7jAQzls9XIkQMpBJ2UUye6
EMeUqw+eI8z9rgbD
-----END CERTIFICATE-----
";

#[test]
fn what_is_no_certificate_and_key() {
    let publisher = Publisher::new();
    let (cert, key) = publisher.sign(Order::torrent(&[NAME]));
    let (other, _) = publisher.sign(Order::torrent(&[NAME]));
    let read = |cert: &str, key: &str| PeerCertificate::from_pem(cert, key).map(|_| ());

    assert_eq!(read(&cert, &key), Ok(()));
    // One file with both, and text around them.
    let both = format!("Bag Attributes\n{key}\nsubject=\n{cert}");
    assert_eq!(read(&both, &both), Ok(()));

    assert_eq!(read("", &key), Err(BadCertificate::NoCertificate));
    assert_eq!(read(&key, &key), Err(BadCertificate::NoCertificate));
    assert_eq!(read(&cert, &cert), Err(BadCertificate::NoKey));
    assert_eq!(read(&other, &key), Err(BadCertificate::OtherKey));
    assert_eq!(read(VERSION_1, &key), Err(BadCertificate::Version1));
    let locked = key.replace("PRIVATE KEY", "ENCRYPTED PRIVATE KEY");
    assert_eq!(read(&cert, &locked), Err(BadCertificate::LockedKey));

    let ours = PeerCertificate::from_pem(&cert, &key).unwrap();
    assert_eq!(ours.facts().names, [NAME, "a peer"]);
    let shown = format!("{ours:?}");
    assert!(!shown.contains("key"), "{shown}");
}

/// The handshake of a peer that connects and one that accepts, and a byte each way: whether
/// each side was satisfied with the other.
async fn meet(client: Arc<ClientConfig>, server: Arc<Tls>) -> (bool, bool) {
    let (a, b) = tokio::io::duplex(64 * 1024);
    let hash = Sha1Hash([0xab; 20]);
    let connecting = async {
        let io = connect(Box::new(a), PATIENCE, client, hash).await;
        let mut io = io.ok()?;
        io.write_all(b"x").await.ok()?;
        io.flush().await.ok()?;
        io.read_u8().await.ok()
    };
    let accepting = async {
        let find = |named: &Sha1Hash| (*named == hash).then_some(server);
        let (mut io, named, _) = accept(Box::new(b), PATIENCE, find).await.ok()?;
        assert_eq!(named, hash);
        io.write_all(b"y").await.ok()?;
        io.flush().await.ok()?;
        io.read_u8().await.ok()
    };
    let (connected, accepted) = tokio::join!(connecting, accepting);
    (connected.is_some(), accepted.is_some())
}

/// A peer that shows a bad certificate, but is happy with ours, is refused by our side alone.
#[tokio::test]
async fn a_peer_is_refused_whichever_side_connects() {
    let publisher = Publisher::new();
    let torrent = info(NAME, Some(&publisher.root));
    let root = || Root::of(&torrent).unwrap().unwrap();
    let tls = |c: &PeerCertificate| Arc::new(Tls::build(root(), c).unwrap());
    let ours = tls(&certificate(&publisher, Order::torrent(&[NAME])));
    let good = tls(&certificate(&publisher, Order::common("*")));
    assert_eq!(meet(ours.client.clone(), good.clone()).await, (true, true));
    assert_eq!(meet(good.client.clone(), ours.clone()).await, (true, true));

    let now = SystemTime::now();
    let named = Order::torrent(&[NAME]);
    let expired = Order {
        until: now - HOUR / 2,
        ..named
    };
    let early = Order {
        from: now + HOUR / 2,
        ..named
    };
    let another = Order::torrent(&["Another"]);
    for (what, certificate) in [
        ("another publisher's", certificate(&Publisher::new(), named)),
        ("another torrent's", certificate(&publisher, another)),
        ("expired", certificate(&publisher, expired)),
        ("not valid yet", certificate(&publisher, early)),
    ] {
        let theirs = tls(&certificate);
        let (connected, _) = meet(ours.client.clone(), theirs.clone()).await;
        assert!(
            !connected,
            "we connected to a peer; its certificate is {what}"
        );
        let (_, accepted) = meet(theirs.client.clone(), ours.clone()).await;
        assert!(!accepted, "we accepted a peer; its certificate is {what}");
    }

    let shows_none = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(root()))
        .with_no_client_auth();
    let (_, accepted) = meet(Arc::new(shows_none), ours.clone()).await;
    assert!(!accepted, "we accepted a peer without a certificate");
}

/// The root's dates count, though webpki doesn't look at them.
#[tokio::test]
async fn an_expired_root_ends_it() {
    let publisher = Publisher::until(SystemTime::now() - HOUR);
    let torrent = info(NAME, Some(&publisher.root));
    let certificate = certificate(&publisher, Order::torrent(&[NAME]));
    let problem = certificate_problem(&torrent, Some(&certificate), SystemTime::now());
    assert_eq!(problem, Some(CertificateProblem::RootExpired));
    // Also when it ended before the certificate began.
    let gone = Publisher::until(SystemTime::now() - 3 * HOUR);
    let theirs = info(NAME, Some(&gone.root));
    let late = self::certificate(&gone, Order::torrent(&[NAME]));
    let problem = certificate_problem(&theirs, Some(&late), SystemTime::now());
    assert_eq!(problem, Some(CertificateProblem::RootExpired));
    let tls = Arc::new(Tls::build(Root::of(&torrent).unwrap().unwrap(), &certificate).unwrap());
    assert_eq!(meet(tls.client.clone(), tls.clone()).await, (false, false));
}
