//! End-to-end transfers between real sessions over loopback TCP.

use apitorrent_text::Text;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::netif::{Binding, Net};
use apitorrent_engine::{
    AddTorrent, NetworkMember, NetworkSet, Networks, PeerAddr, Session, SessionConfig,
    TorrentState, Transport, Via,
};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};

fn data(len: usize, seed: u64) -> Vec<u8> {
    // A cheap deterministic generator, so pieces differ from each other.
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x.to_le_bytes()[0]
        })
        .collect()
}

struct Fixture {
    torrent: Arc<Torrent>,
    files: Vec<(Vec<String>, Vec<u8>)>,
}

fn fixture(version: Version) -> Fixture {
    let files: Vec<(Vec<String>, Vec<u8>)> = vec![
        (vec!["big.bin".into()], data(1_500_000, 1)),
        (vec!["dir".into(), "small.txt".into()], data(70_000, 2)),
        (vec!["dir".into(), "empty".into()], Vec::new()),
        (vec!["tail.bin".into()], data(400_123, 3)),
    ];
    let mut b = TorrentBuilder::new("pack", version).piece_length(64 * 1024);
    for (path, bytes) in &files {
        let p: Vec<&str> = path.iter().map(String::as_str).collect();
        b = b.file(FileSource::from_bytes(&p, bytes.clone()));
    }
    let torrent = Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap());
    Fixture { torrent, files }
}

fn write_files(root: &Path, fx: &Fixture) {
    for (path, bytes) in &fx.files {
        let mut p = root.join("pack");
        for c in path {
            p.push(c);
        }
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
    }
}

fn assert_files(root: &Path, fx: &Fixture) {
    for (path, bytes) in &fx.files {
        let mut p = root.join("pack");
        for c in path {
            p.push(c);
        }
        let got = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        assert!(got == *bytes, "{} differs", p.display());
    }
}

fn local_config() -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    }
}

/// Loopback on both families, as the default listen addresses are every address of both.
fn dual_stack_config() -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap(), "[::1]:0".parse().unwrap()],
        ..SessionConfig::default()
    }
}

/// The seeder's IPv6 listen address.
fn ipv6_addr(session: &Session) -> std::net::SocketAddr {
    session
        .listen_addrs()
        .into_iter()
        .find(std::net::SocketAddr::is_ipv6)
        .expect("an IPv6 listener")
}

async fn transfer(version: Version) {
    let fx = fixture(version);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);

    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent {
            have: None,
            paused: false,
            peers: Vec::new(),
            file_priorities: None,
            ..AddTorrent::new(fx.torrent.clone(), seed_dir.path().to_path_buf())
        })
        .unwrap();
    let stats = tokio::time::timeout(Duration::from_secs(30), seed.wait_finished())
        .await
        .expect("seeder check timed out");
    assert_eq!(
        stats.pieces_have, stats.pieces_total,
        "{version:?} seeder check"
    );

    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            paused: false,
            peers: vec![seeder.listen_addr().into()],
            file_priorities: None,
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let stats = tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("{version:?} download timed out: {:?}", leech.stats()));
    assert_eq!(stats.state, TorrentState::Seeding);
    assert_eq!(stats.pieces_have, pieces);
    assert!(stats.downloaded >= fx.torrent.info.content_length());
    let have = leech.shutdown().await.unwrap();
    assert!(have.is_full());
    assert_files(leech_dir.path(), &fx);
    seed.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v1_transfer() {
    transfer(Version::V1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_transfer() {
    transfer(Version::V2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hybrid_transfer() {
    transfer(Version::Hybrid).await;
}

/// One seeder and three leechers that only know the seeder and each other: pieces must flow
/// between leechers too, since the seeder has fewer upload slots than there are leechers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn small_swarm() {
    let fx = fixture(Version::Hybrid);
    let seed_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let seeder = Session::start(SessionConfig {
        upload_slots: 1,
        ..local_config()
    })
    .await
    .unwrap();
    let seed = seeder
        .add_torrent(AddTorrent {
            have: None,
            paused: false,
            peers: Vec::new(),
            file_priorities: None,
            ..AddTorrent::new(fx.torrent.clone(), seed_dir.path().to_path_buf())
        })
        .unwrap();
    seed.wait_finished().await;

    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let mut sessions = Vec::new();
    let mut dirs = Vec::new();
    for _ in 0..3 {
        sessions.push(Session::start(local_config()).await.unwrap());
        dirs.push(tempfile::tempdir().unwrap());
    }
    let addrs: Vec<_> = sessions.iter().map(Session::listen_addr).collect();
    let mut handles = Vec::new();
    for (i, s) in sessions.iter().enumerate() {
        let mut peers = vec![PeerAddr::from(seeder.listen_addr())];
        peers.extend(
            addrs
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, a)| PeerAddr::from(*a)),
        );
        handles.push(
            s.add_torrent(AddTorrent {
                have: Some(Bitfield::new(pieces)),
                paused: false,
                peers,
                file_priorities: None,
                ..AddTorrent::new(fx.torrent.clone(), dirs[i].path().to_path_buf())
            })
            .unwrap(),
        );
    }
    for (i, h) in handles.iter().enumerate() {
        tokio::time::timeout(Duration::from_secs(90), h.wait_finished())
            .await
            .unwrap_or_else(|_| panic!("leecher {i} timed out: {:?}", h.stats()));
    }
    for d in &dirs {
        assert_files(d.path(), &fx);
    }
    let from_leechers: u64 = handles.iter().map(|h| h.stats().uploaded).sum();
    assert!(
        from_leechers > 0,
        "leechers should have shared pieces with each other"
    );
}

/// A super-seed shows each leecher a piece or two at a time, yet every leecher finishes,
/// with pieces passing between them. The seeder's own limit of one upload slot comes from
/// the torrent, not the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_seeding_swarm() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent {
            have: None,
            paused: false,
            super_seed: true,
            limits: apitorrent_engine::limits::TorrentLimits {
                upload_slots: Some(1),
                ..Default::default()
            },
            ..AddTorrent::new(fx.torrent.clone(), seed_dir.path().to_path_buf())
        })
        .unwrap();
    seed.wait_finished().await;

    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let mut sessions = Vec::new();
    let mut dirs = Vec::new();
    for _ in 0..2 {
        sessions.push(Session::start(local_config()).await.unwrap());
        dirs.push(tempfile::tempdir().unwrap());
    }
    let addrs: Vec<_> = sessions.iter().map(Session::listen_addr).collect();
    let mut handles = Vec::new();
    for (i, s) in sessions.iter().enumerate() {
        let mut peers = vec![PeerAddr::from(seeder.listen_addr())];
        peers.extend(
            addrs
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, a)| PeerAddr::from(*a)),
        );
        handles.push(
            s.add_torrent(AddTorrent {
                have: Some(Bitfield::new(pieces)),
                paused: false,
                peers,
                ..AddTorrent::new(fx.torrent.clone(), dirs[i].path().to_path_buf())
            })
            .unwrap(),
        );
    }
    for (i, h) in handles.iter().enumerate() {
        tokio::time::timeout(Duration::from_secs(90), h.wait_finished())
            .await
            .unwrap_or_else(|_| panic!("leecher {i} timed out: {:?}", h.stats()));
    }
    for d in &dirs {
        assert_files(d.path(), &fx);
    }
    let from_leechers: u64 = handles.iter().map(|h| h.stats().uploaded).sum();
    assert!(from_leechers > 0, "leechers should have shared pieces");
}

/// Held downloads: it stays connected and gives what it has, but asks for nothing, until
/// it is let go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_downloads_still_upload() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            fx.torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    seed.wait_finished().await;

    // This one has the last file alone.
    let part_dir = tempfile::tempdir().unwrap();
    let tail = part_dir.path().join("pack").join("tail.bin");
    std::fs::create_dir_all(tail.parent().unwrap()).unwrap();
    std::fs::write(&tail, &fx.files[3].1).unwrap();
    let part_session = Session::start(local_config()).await.unwrap();
    let part = part_session
        .add_torrent(AddTorrent {
            peers: vec![seeder.listen_addr().into()],
            hold_downloads: true,
            ..AddTorrent::new(fx.torrent.clone(), part_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while part.stats().peers == 0 || part.stats().pieces_have == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the held one never connected");

    // Another gets the last file from it, and from nobody else.
    let had = part.stats().pieces_have;
    let leech_dir = tempfile::tempdir().unwrap();
    let leech_session = Session::start(local_config()).await.unwrap();
    let leech = leech_session
        .add_torrent(AddTorrent {
            peers: vec![part_session.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while leech.stats().pieces_have < had {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the held one didn't upload");
    assert_eq!(part.stats().downloaded, 0);
    assert_eq!(part.stats().pieces_have, had);
    assert!(part.stats().peers > 0, "still connected");

    part.hold_downloads(false).await;
    for h in [&part, &leech] {
        tokio::time::timeout(Duration::from_secs(60), h.wait_finished())
            .await
            .expect("timed out after it was let go");
    }
    assert_files(part_dir.path(), &fx);
    assert_files(leech_dir.path(), &fx);
}

/// A file with priority 0 is not downloaded. In a hybrid torrent files are piece-aligned,
/// so a skipped file shares no piece with a wanted one and is never created.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skipped_files_are_not_downloaded() {
    let fx = fixture(Version::Hybrid);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent {
            have: None,
            paused: false,
            peers: Vec::new(),
            file_priorities: None,
            ..AddTorrent::new(fx.torrent.clone(), seed_dir.path().to_path_buf())
        })
        .unwrap();
    seed.wait_finished().await;

    // Skip the big file; keep everything else (pad entries get 0 too, which is ignored).
    let prios: Vec<u8> = fx
        .torrent
        .info
        .files
        .iter()
        .map(|f| u8::from(f.path.last().is_some_and(|n| n != "big.bin")) * 4)
        .collect();
    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            paused: false,
            peers: vec![seeder.listen_addr().into()],
            file_priorities: Some(prios),
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let stats = tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    assert!(stats.pieces_have < stats.pieces_total);
    let root = leech_dir.path().join("pack");
    assert!(!root.join("big.bin").exists());
    assert_eq!(std::fs::read(root.join("tail.bin")).unwrap(), fx.files[3].1);
    assert_eq!(
        std::fs::read(root.join("dir").join("small.txt")).unwrap(),
        fx.files[1].1
    );
    assert!(root.join("dir").join("empty").exists());
}

/// A storage error stops the torrent instead of downloading data that can't be stored. The
/// first real-world test kept downloading (about 500 MB) after every write had failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disk_error_stops_the_torrent() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    // A plain file where the torrent's directory should go, so every write fails.
    std::fs::write(leech_dir.path().join("pack"), b"in the way").unwrap();

    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent {
            have: None,
            paused: false,
            peers: Vec::new(),
            file_priorities: None,
            ..AddTorrent::new(fx.torrent.clone(), seed_dir.path().to_path_buf())
        })
        .unwrap();
    seed.wait_finished().await;

    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            paused: false,
            peers: vec![seeder.listen_addr().into()],
            file_priorities: None,
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let mut watch = leech.watch();
    let stats = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let s = watch.borrow_and_update().clone();
            if s.state == TorrentState::Error {
                return s;
            }
            watch.changed().await.unwrap();
        }
    })
    .await
    .expect("torrent never reported the disk error");
    assert!(stats.error.is_some());
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = leech.stats();
    assert_eq!(after.state, TorrentState::Error);
    assert_eq!(after.peers, 0, "peers are disconnected");
    let downloaded = after.downloaded;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        leech.stats().downloaded,
        downloaded,
        "nothing more is downloaded"
    );
    seed.shutdown().await;
}

/// Start a seeder for the fixture and return it with its handle.
async fn seed_fixture(fx: &Fixture, dir: &Path) -> (Session, apitorrent_engine::TorrentHandle) {
    write_files(dir, fx);
    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(fx.torrent.clone(), dir.to_path_buf()))
        .unwrap();
    seed.wait_finished().await;
    (seeder, seed)
}

/// Priorities that skip the files named in `skip`.
fn skipping(fx: &Fixture, skip: &[&str]) -> Vec<u8> {
    fx.torrent
        .info
        .files
        .iter()
        .map(|f| {
            let name = f.path.last().map_or("", String::as_str);
            if f.is_pad() || skip.contains(&name) {
                0
            } else {
                4
            }
        })
        .collect()
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// In a v1 torrent `dir/small.txt` shares both of its pieces with its neighbours, so those
/// pieces must be downloaded even when it is skipped. Its bytes go to the part store and
/// it never appears in the save directory.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skipped_file_bytes_go_to_the_part_store() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;

    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let parts = state.path().join("t.parts");
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            file_priorities: Some(skipping(&fx, &["small.txt"])),
            parts_path: Some(parts.clone()),
            held_path: Some(state.path().join("held")),
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let stats = tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    assert_eq!(
        stats.pieces_have, stats.pieces_total,
        "every piece touches a wanted file"
    );
    let root = leech_dir.path().join("pack");
    assert!(!root.join("dir").join("small.txt").exists());
    assert_eq!(std::fs::read(root.join("big.bin")).unwrap(), fx.files[0].1);
    assert_eq!(std::fs::read(root.join("tail.bin")).unwrap(), fx.files[3].1);
    assert!(parts.exists(), "boundary bytes are in the part store");
    assert!(
        !leech_dir.path().join(".apitorrent").exists(),
        "nothing internal in the save directory"
    );

    // Selecting it again restores it from the part store, with no download.
    let downloaded = leech.stats().downloaded;
    leech.set_file_priorities(skipping(&fx, &[])).await;
    let small = root.join("dir").join("small.txt");
    wait_for("small.txt to come back", || {
        std::fs::read(&small).ok().as_deref() == Some(fx.files[1].1.as_slice())
    })
    .await;
    assert_eq!(leech.stats().downloaded, downloaded);
    wait_for("the empty part store to be deleted", || !parts.exists()).await;
}

/// A libtorrent part store holding the bytes of file `skipped` in every piece it touches.
fn libtorrent_parts(fx: &Fixture, skipped: usize) -> Vec<u8> {
    let info = &fx.torrent.info;
    let (f, length) = (&info.files[skipped], info.piece_length);
    let (first, end) = (f.offset / length, f.end().div_ceil(length));
    let word = |n: u64| u32::try_from(n).unwrap().to_be_bytes();
    let count = info.piece_count();
    let mut out: Vec<u8> = [word(count), word(length)].concat();
    // Slots in reverse, so none is where its piece number would put it.
    for p in 0..count {
        let slot = (first..end).contains(&p).then(|| word(end - 1 - p));
        out.extend(slot.unwrap_or([0xff; 4]));
    }
    out.resize(out.len().next_multiple_of(1024), 0);
    let slots = out.len();
    out.resize(
        slots + usize::try_from((end - first) * length).unwrap(),
        0xee,
    );
    for (i, b) in fx.files[skipped].1.iter().enumerate() {
        let at = f.offset + i as u64;
        let slot = end - 1 - at / length;
        out[slots + usize::try_from(slot * length + at % length).unwrap()] = *b;
    }
    out
}

/// The same as µTorrent keeps it.
fn utorrent_parts(fx: &Fixture, skipped: usize) -> Vec<u8> {
    let theirs = libtorrent_parts(fx, skipped);
    let count = usize::try_from(fx.torrent.info.piece_count()).unwrap();
    let slot = |c: &[u8]| u32::from_be_bytes(c.try_into().unwrap()).wrapping_add(1);
    let table = theirs[8..8 + count * 4].chunks(4).map(slot);
    let mut out: Vec<u8> = table.flat_map(u32::to_le_bytes).collect();
    out.extend(&theirs[(8 + count * 4).next_multiple_of(1024)..]);
    out
}

/// Another client kept a skipped file's part of the pieces it shares with wanted files: in
/// the file itself, or in a part store of libtorrent's or µTorrent's. The torrent starts complete, with those
/// left as they were. Bytes that don't match their hash aren't taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_pieces_come_from_what_another_client_left() {
    let fx = fixture(Version::V1);
    let id = fx.torrent.info.info_hashes().get_v1().unwrap().to_hex();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let size: u64 = fx.torrent.info.files.last().unwrap().end();
    let qb = (format!(".{id}.parts"), libtorrent_parts(&fx, 1));
    let ut = (
        format!("pack/~uTorrentPartFile_{size:X}.dat"),
        utorrent_parts(&fx, 1),
    );
    let small = fx.files[1].1.clone();
    let zeros = vec![0u8; small.len()];
    // What is left of the skipped file and of the part store, and whether it is enough.
    let cases = [
        (Some(&small), None, true),
        (None, Some(&qb), true),
        (Some(&zeros), Some(&qb), true),
        (None, Some(&ut), true),
        (Some(&zeros), Some(&ut), true),
        (Some(&zeros), None, false),
        (None, None, false),
    ];
    for (n, (file, parts, enough)) in cases.into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        write_files(dir.path(), &fx);
        let small_path = dir.path().join("pack").join("dir").join("small.txt");
        std::fs::remove_file(&small_path).unwrap();
        if let Some(bytes) = file {
            std::fs::write(&small_path, bytes).unwrap();
        }
        let parts_path = dir.path().join(parts.map_or("none", |(name, _)| name));
        if let Some((_, bytes)) = parts {
            std::fs::write(&parts_path, bytes).unwrap();
        }
        let mut have = Bitfield::new(pieces);
        for p in 0..pieces {
            have.set(p);
        }
        let start = |have: Bitfield| {
            let (fx, dir, state) = (&fx, dir.path().to_path_buf(), state.path().to_path_buf());
            async move {
                let session = Session::start(local_config()).await.unwrap();
                let torrent = session
                    .add_torrent(AddTorrent {
                        have: Some(have),
                        file_priorities: Some(skipping(fx, &["small.txt"])),
                        parts_path: Some(state.join("t.parts")),
                        held_path: Some(state.join("held")),
                        ..AddTorrent::new(fx.torrent.clone(), dir)
                    })
                    .unwrap();
                wait_for("the start", || {
                    torrent.stats().state != TorrentState::Checking
                })
                .await;
                (session, torrent)
            }
        };
        let (_session, torrent) = start(have.clone()).await;
        let stats = torrent.stats();
        assert_eq!(stats.pieces_have == pieces, enough, "case {n}: {stats:?}");
        assert_eq!(std::fs::read(&small_path).ok().as_ref(), file, "case {n}");
        assert_eq!(
            std::fs::read(&parts_path).ok().as_ref(),
            parts.map(|(_, b)| b),
            "case {n}"
        );
        torrent.shutdown().await;
        if !enough {
            continue;
        }
        // From here on the torrent's own part store has them.
        std::fs::remove_file(&small_path).ok();
        std::fs::remove_file(&parts_path).ok();
        let (_session, torrent) = start(have).await;
        assert_eq!(torrent.stats().pieces_have, pieces, "case {n}, again");
        torrent.set_file_priorities(skipping(&fx, &[])).await;
        wait_for("small.txt to come back", || {
            std::fs::read(&small_path).ok().as_ref() == Some(&small)
        })
        .await;
        torrent.shutdown().await;
    }
}

/// Deselecting a downloaded file moves it out of the save directory: to the held area by
/// default, or away entirely with the delete policy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deselecting_a_file_holds_or_deletes_it() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;

    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let held = state.path().join("held");
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            parts_path: Some(state.path().join("t.parts")),
            held_path: Some(held.clone()),
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    let root = leech_dir.path().join("pack");
    let big = root.join("big.bin");
    let held_big = held.join("pack").join("big.bin");

    // Hold: the file moves to the held area and the torrent keeps every piece.
    leech.set_file_priorities(skipping(&fx, &["big.bin"])).await;
    wait_for("big.bin to be held", || held_big.exists() && !big.exists()).await;
    assert_eq!(std::fs::read(&held_big).unwrap(), fx.files[0].1);
    assert_eq!(leech.stats().pieces_have, pieces);

    // Select it again: it moves back.
    leech.set_file_priorities(skipping(&fx, &[])).await;
    wait_for("big.bin to come back", || {
        big.exists() && !held_big.exists()
    })
    .await;
    assert_eq!(std::fs::read(&big).unwrap(), fx.files[0].1);

    // Delete: only the boundary piece it shares with small.txt is kept.
    leech
        .set_unwanted_policy(apitorrent_engine::UnwantedPolicy::Delete)
        .await;
    leech.set_file_priorities(skipping(&fx, &["big.bin"])).await;
    wait_for("big.bin to be deleted", || !big.exists()).await;
    assert!(!held_big.exists());
    let exclusive = u32::try_from(1_500_000 / (64 * 1024)).unwrap();
    wait_for("pieces to drop", || {
        leech.stats().pieces_have == pieces - exclusive
    })
    .await;
    assert!(root.join("dir").join("small.txt").exists());

    // Select it again: the dropped pieces are downloaded again.
    leech.set_file_priorities(skipping(&fx, &[])).await;
    tokio::time::timeout(Duration::from_secs(60), async {
        leech
            .watch()
            .wait_for(|s| s.pieces_have == pieces)
            .await
            .unwrap();
    })
    .await
    .expect("re-download timed out");
    wait_for("big.bin to be complete", || {
        std::fs::read(&big).ok().as_deref() == Some(fx.files[0].1.as_slice())
    })
    .await;
}

/// Files that share a piece and are skipped one after the other, their data deleted, all
/// keep their part of it: the piece is still whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skipping_files_in_turn_keeps_the_piece_they_share() {
    let files = vec![
        (vec!["a.txt".to_owned()], data(10_000, 1)),
        (vec!["b.txt".to_owned()], data(10_000, 2)),
        (vec!["c.bin".to_owned()], data(200_000, 3)),
    ];
    let mut b = TorrentBuilder::new("pack", Version::V1).piece_length(64 * 1024);
    for (path, bytes) in &files {
        b = b.file(FileSource::from_bytes(&[&path[0]], bytes.clone()));
    }
    let torrent = Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap());
    let fx = Fixture { torrent, files };
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    write_files(dir.path(), &fx);
    let session = Session::start(local_config()).await.unwrap();
    let torrent = session
        .add_torrent(AddTorrent {
            parts_path: Some(state.path().join("t.parts")),
            held_path: Some(state.path().join("held")),
            ..AddTorrent::new(fx.torrent.clone(), dir.path().to_path_buf())
        })
        .unwrap();
    let have = |what: String, n: u32| {
        let torrent = &torrent;
        async move {
            wait_for(&what, || {
                let s = torrent.stats();
                s.state != TorrentState::Checking && s.pieces_have == n
            })
            .await;
        }
    };
    have("the start".into(), 4).await;
    torrent
        .set_unwanted_policy(apitorrent_engine::UnwantedPolicy::Delete)
        .await;
    // Skipping c.bin too leaves the first piece, which the part store has all of.
    let mut skip = Vec::new();
    for (name, left) in [("a.txt", 4), ("b.txt", 4), ("c.bin", 1)] {
        skip.push(name);
        torrent.set_file_priorities(skipping(&fx, &skip)).await;
        let path = dir.path().join("pack").join(name);
        wait_for("the file to go", || !path.exists()).await;
        have(format!("the pieces without {name}"), left).await;
        torrent.recheck().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        have(format!("the check without {name}"), left).await;
    }
    torrent.shutdown().await;
}

/// Deleting a torrent's data removes its files, held copies and part store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_data_removes_everything() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let held = state.path().join("held");
    let parts = state.path().join("t.parts");
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            file_priorities: Some(skipping(&fx, &["small.txt"])),
            parts_path: Some(parts.clone()),
            held_path: Some(held.clone()),
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    leech
        .set_file_priorities(skipping(&fx, &["small.txt", "tail.bin"]))
        .await;
    let held_tail = held.join("pack").join("tail.bin");
    wait_for("tail.bin to be held", || held_tail.exists()).await;

    leech.shutdown().await;
    leech.delete_data(Some(HashSet::new())).await.unwrap();
    assert!(
        !leech_dir.path().join("pack").exists(),
        "torrent directory removed"
    );
    assert!(!held.exists());
    assert!(!parts.exists());
}

/// Pausing closes every connection; resuming dials the same peers again. Before this was
/// fixed, peers dropped by a pause were forgotten for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_reconnects_to_known_peers() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            paused: true,
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    leech.resume().await;
    wait_for("a connection", || leech.stats().peers > 0).await;
    leech.pause().await;
    wait_for("the pause", || leech.stats().peers == 0).await;
    leech.resume().await;
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("download after resume timed out: {:?}", leech.stats()));
    assert_files(leech_dir.path(), &fx);
}

/// A transfer under a two-piece memory budget still completes, and never holds more than
/// the budget. (With one torrent the "always start one piece" rule can't exceed it: that
/// only applies when the torrent holds nothing.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_budget_is_respected() {
    use std::sync::atomic::{AtomicU64, Ordering};

    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    let piece = fx.torrent.info.piece_length;
    let leecher = Session::start(SessionConfig {
        memory_limit: 2 * piece,
        ..local_config()
    })
    .await
    .unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let peak = Arc::new(AtomicU64::new(0));
    let own_peak = Arc::new(AtomicU64::new(0));
    let sampler = {
        let (leecher, leech) = (leecher.clone(), leech.clone());
        let (peak, own_peak) = (peak.clone(), own_peak.clone());
        tokio::spawn(async move {
            loop {
                peak.fetch_max(leecher.memory_used(), Ordering::Relaxed);
                own_peak.fetch_max(leech.memory_used(), Ordering::Relaxed);
                tokio::time::sleep(Duration::from_micros(200)).await;
            }
        })
    };
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    sampler.abort();
    assert_files(leech_dir.path(), &fx);
    let peak = peak.load(Ordering::Relaxed);
    assert!(peak > 0, "the sampler saw pieces in progress");
    assert!(
        peak <= 2 * piece,
        "peak {peak} is over the {} budget",
        2 * piece
    );
    // The torrent's own count follows the session's.
    let own_peak = own_peak.load(Ordering::Relaxed);
    assert!(own_peak > 0 && own_peak <= 2 * piece, "{own_peak}");
    wait_for("memory to be released", || {
        leecher.memory_used() == 0 && leech.memory_used() == 0
    })
    .await;
}

/// A seeder that claims every piece but serves corrupted data, listening on its own
/// loopback address so it can be banned without banning the honest seeder.
async fn lying_seeder(
    fx: &Fixture,
    dir: &Path,
    ip: &str,
) -> (Session, apitorrent_engine::TorrentHandle) {
    write_files(dir, fx);
    // Corrupt a few bytes in every 64 KiB piece of big.bin.
    let big = dir.join("pack").join("big.bin");
    let mut bytes = std::fs::read(&big).unwrap();
    for at in (100..bytes.len()).step_by(64 * 1024) {
        bytes[at] ^= 0xff;
    }
    std::fs::write(&big, bytes).unwrap();
    let liar = Session::start(SessionConfig {
        listen: vec![format!("{ip}:0").parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let handle = liar
        .add_torrent(AddTorrent {
            // Resume data that claims everything, without a recheck.
            have: Some(Bitfield::full(pieces)),
            ..AddTorrent::new(fx.torrent.clone(), dir.to_path_buf())
        })
        .unwrap();
    handle.wait_finished().await;
    (liar, handle)
}

/// With an honest seeder and a lying one, the download still completes with the right
/// data, and only the liar is banned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg_attr(target_os = "macos", ignore = "macOS has only 127.0.0.1 on loopback")]
async fn a_peer_sending_bad_data_is_banned() {
    let fx = fixture(Version::V1);
    let good_dir = tempfile::tempdir().unwrap();
    let bad_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (good, _g) = seed_fixture(&fx, good_dir.path()).await;
    let (liar, _l) = lying_seeder(&fx, bad_dir.path(), "127.0.0.2").await;

    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![liar.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    // Alone, the liar sends whole pieces, which fail: proof enough for a ban. Only then
    // does the honest seeder join, so the test doesn't depend on who answers first.
    let liar_host: apitorrent_engine::PeerHost = "127.0.0.2".parse().unwrap();
    let honest_host: apitorrent_engine::PeerHost = "127.0.0.1".parse().unwrap();
    wait_for("the liar to be banned", || leecher.is_blocked(&liar_host)).await;
    leech.add_peers(vec![good.listen_addr()]).await;
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("download timed out: {:?}", leech.stats()));
    assert_files(leech_dir.path(), &fx);
    assert!(
        leecher.is_blocked(&liar_host),
        "the liar is banned: {:?}",
        leecher.bans()
    );
    assert!(
        !leecher.is_blocked(&honest_host),
        "the honest seeder is not: {:?}",
        leecher.bans()
    );
    let bans = leecher.bans();
    assert_eq!(bans.len(), 1);
    assert_eq!(bans[0].reason, apitorrent_engine::ban::BanReason::BadData);
}

/// A blocklisted address is never connected to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg_attr(target_os = "macos", ignore = "macOS has only 127.0.0.1 on loopback")]
async fn blocklisted_peers_are_refused() {
    let fx = fixture(Version::V1);
    let blocked_dir = tempfile::tempdir().unwrap();
    let good_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (good, _g) = seed_fixture(&fx, good_dir.path()).await;
    write_files(blocked_dir.path(), &fx);
    let blocked = Session::start(SessionConfig {
        listen: vec!["127.0.0.3:0".parse().unwrap()],
        ..SessionConfig::default()
    })
    .await
    .unwrap();
    let blocked_handle = blocked
        .add_torrent(AddTorrent::new(
            fx.torrent.clone(),
            blocked_dir.path().to_path_buf(),
        ))
        .unwrap();
    blocked_handle.wait_finished().await;

    let leecher = Session::start(local_config()).await.unwrap();
    let (list, errors) = apitorrent_engine::ban::Blocklist::parse("test:127.0.0.3-127.0.0.3");
    assert!(errors.is_empty());
    leecher.set_blocklist(apitorrent_engine::ban::BlocklistSource::Settings, list);
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![blocked.listen_addr().into(), good.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    assert_eq!(
        blocked_handle.stats().uploaded,
        0,
        "nothing came from the blocked peer"
    );
}

/// A torrent download rate limit holds: about 2 MB at 1 MB/s takes most of 2 seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::cast_precision_loss)]
async fn download_rate_limit_holds() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let rate = 1_000_000;
    let start = std::time::Instant::now();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            limits: apitorrent_engine::limits::TorrentLimits {
                download_rate: rate,
                ..Default::default()
            },
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    let elapsed = start.elapsed().as_secs_f64();
    let size = fx.torrent.info.content_length() as f64;
    // The burst lets a quarter second through for free.
    let floor = size / rate as f64 - 0.3;
    assert!(
        elapsed >= floor,
        "took {elapsed:.2}s, expected at least {floor:.2}s"
    );
    assert_files(leech_dir.path(), &fx);
}

/// A session upload limit on the seeder holds too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::cast_precision_loss)]
async fn upload_rate_limit_holds() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let rate = 1_000_000;
    let seeder = Session::start(SessionConfig {
        upload_rate: rate,
        ..local_config()
    })
    .await
    .unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            fx.torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    seed.wait_finished().await;
    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let start = std::time::Instant::now();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    let elapsed = start.elapsed().as_secs_f64();
    let floor = fx.torrent.info.content_length() as f64 / rate as f64 - 0.3;
    assert!(
        elapsed >= floor,
        "took {elapsed:.2}s, expected at least {floor:.2}s"
    );
}

/// The interface every machine has.
fn loopback_name() -> String {
    apitorrent_engine::netif::interfaces()
        .into_iter()
        .find(|i| i.loopback && i.up)
        .expect("a loopback interface")
        .name
}

fn to(interface: &str) -> Binding {
    Binding {
        interface: interface.into(),
        dns: Vec::new(),
    }
}

/// The server's set, and no space with its own.
fn server(set: NetworkSet) -> Networks {
    Networks {
        server: set,
        ..Networks::default()
    }
}

const MISSING: &str = "apitorrent-no-such-interface";

/// A session bound to an interface listens only there and downloads through it. When the
/// interface goes, the session closes its ports and drops its peers; when it comes back, the
/// same port opens and the download goes on by itself.
async fn stops_and_resumes_with_its_interface(utp: bool) {
    let loopback = loopback_name();
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    let leecher = Session::start(SessionConfig {
        // Every address, as by default: bound, that is the interface's own.
        listen: vec!["0.0.0.0:0".parse().unwrap()],
        networks: server(NetworkSet::only(to(&loopback))),
        utp,
        ..local_config()
    })
    .await
    .unwrap();
    let port = leecher.listen_port();
    let own: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
    assert_ne!(port, 0);
    assert_eq!(leecher.listen_addrs(), [own]);

    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            limits: apitorrent_engine::limits::TorrentLimits {
                download_rate: 500_000,
                ..Default::default()
            },
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    wait_for("some of the download", || leech.stats().pieces_have > 2).await;

    leecher
        .set_networks(server(NetworkSet::only(to(MISSING))))
        .unwrap();
    wait_for("the peers to go", || leech.stats().peers == 0).await;
    wait_for("the port to close", || leecher.listen_addrs().is_empty()).await;
    if !utp {
        // TCP connections are closed; uTP ones can only fall silent.
        wait_for("the seeder to notice", || seeder.connections() == 0).await;
    }
    let stopped = leech.stats();
    assert!(!stopped.finished, "too fast to test anything");
    assert_eq!(leecher.listen_port(), port);
    // Longer than it takes to try a peer again.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(leech.stats().pieces_have, stopped.pieces_have);
    assert!(utp || seeder.connections() == 0);

    leecher
        .set_networks(server(NetworkSet::only(to(&loopback))))
        .unwrap();
    wait_for("the port to open again", || leecher.listen_addrs() == [own]).await;
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("the download did not resume");
    assert_files(leech_dir.path(), &fx);

    // From one network straight to another, the port is taken by nothing of our own.
    let any: std::net::SocketAddr = ([0, 0, 0, 0], port).into();
    for n in 0..20 {
        let (set, at) = match n % 2 {
            0 => (NetworkSet::default(), any),
            _ => (NetworkSet::only(to(&loopback)), own),
        };
        leecher.set_networks(server(set)).unwrap();
        wait_for("the port to move", || leecher.listen_addrs() == [at]).await;
        assert_eq!(leecher.utp_addrs(), if utp { vec![at] } else { vec![] });
    }
}

/// With the main interface missing, the backup is used. Without the backup, nothing is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_interface_takes_over() {
    let member = |name: &str, backup| NetworkMember {
        binding: to(name),
        port: None,
        backup,
    };
    let main_only = NetworkSet::only(to(MISSING));
    let with_backup = NetworkSet {
        members: vec![member(MISSING, false), member(&loopback_name(), true)],
        private_on_all: false,
    };
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    let leecher = Session::start(SessionConfig {
        listen: vec!["0.0.0.0:0".parse().unwrap()],
        networks: server(main_only.clone()),
        ..local_config()
    })
    .await
    .unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(leech.stats().pieces_have, 0);
    assert!(leecher.listen_addrs().is_empty());

    leecher.set_networks(server(with_backup)).unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("the backup was not used");
    assert_files(leech_dir.path(), &fx);
    let uplinks = leecher.uplinks(None);
    let up: Vec<(bool, bool)> = uplinks.iter().map(|u| (u.path.is_up(), u.single)).collect();
    assert_eq!(up, [(false, false), (true, true)]);

    leecher.set_networks(server(main_only)).unwrap();
    wait_for("the backup to close", || leecher.listen_addrs().is_empty()).await;
    wait_for("the peers to go", || leech.stats().peers == 0).await;
}

/// A space with interfaces of its own: its torrents are found there, and nowhere else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_space_has_its_own_interface() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let set = |space: Option<&str>| Networks {
        server: NetworkSet::default(),
        spaces: space
            .map(|s| (s.to_owned(), NetworkSet::only(to(&loopback_name()))))
            .into_iter()
            .collect(),
    };
    for (encryption, utp) in [
        (apitorrent_mse::Policy::Disabled, false),
        (apitorrent_mse::Policy::Required, true),
    ] {
        let seeder = Session::start(SessionConfig {
            networks: set(Some("vpn")),
            encryption,
            utp,
            ..local_config()
        })
        .await
        .unwrap();
        let seed = seeder
            .add_torrent(AddTorrent {
                space: Some("vpn".into()),
                ..AddTorrent::new(fx.torrent.clone(), seed_dir.path().to_path_buf())
            })
            .unwrap();
        seed.wait_finished().await;
        let everywhere = seeder.uplinks(None)[0].peer_port;
        let own = seeder.uplinks(Some("vpn"))[0].peer_port;
        assert_ne!(everywhere, own);

        // Whether a peer that knows this port gets anything.
        let reached = async |port: u16| {
            let dir = tempfile::tempdir().unwrap();
            let leecher = Session::start(SessionConfig {
                encryption,
                utp,
                ..local_config()
            })
            .await
            .unwrap();
            let leech = leecher
                .add_torrent(AddTorrent {
                    peers: vec![std::net::SocketAddr::from(([127, 0, 0, 1], port)).into()],
                    ..AddTorrent::new(fx.torrent.clone(), dir.path().to_path_buf())
                })
                .unwrap();
            tokio::time::timeout(Duration::from_secs(4), leech.wait_finished())
                .await
                .is_ok()
        };
        assert!(
            !reached(everywhere).await,
            "found on the server's interface"
        );
        assert!(reached(own).await, "not found on its own interface");

        // The space follows the server's from now on, without a restart.
        seeder.set_networks(set(None)).unwrap();
        assert!(reached(everywhere).await, "not found on the server's");
    }
}

/// While the server uses any interface and a space a single one, they can't both have the
/// peer port, except on Windows. The one that went without gets it once the other is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_peer_port_comes_back_when_it_is_free() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap()
        .port();
    let own = NetworkSet::only(to(&loopback_name()));
    let session = Session::start(SessionConfig {
        listen: vec![([0, 0, 0, 0], port).into()],
        networks: Networks {
            server: NetworkSet::default(),
            spaces: std::iter::once(("vpn".to_owned(), own.clone())).collect(),
        },
        ..local_config()
    })
    .await
    .unwrap();
    wait_for("both to listen", || session.listen_addrs().len() == 2).await;
    assert_eq!(session.uplinks(None)[0].peer_port, port);
    // Windows lets both have it: a connection goes to the socket bound to the address it is
    // for.
    let both = session.uplinks(Some("vpn"))[0].peer_port == port;
    assert_eq!(both, cfg!(windows));

    session.set_networks(server(own)).unwrap();
    let at: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
    wait_for("the port to come back", || session.listen_addrs() == [at]).await;
    wait_for("uTP on it", || session.utp_addrs() == [at]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_session_stops_and_resumes_over_tcp() {
    stops_and_resumes_with_its_interface(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_session_stops_and_resumes_over_utp() {
    stops_and_resumes_with_its_interface(true).await;
}

/// A dial takes a connection slot, but counts as a connection only once the peer has shaken
/// hands: one that never answers never does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finished_handshakes_count_as_connections() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    // Takes connections (the system does, up to its backlog) and says nothing.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let leecher = Session::start(SessionConfig {
        utp: false,
        // Slow enough that the seeder is still connected when we look.
        download_rate: 16 * 1024,
        ..local_config()
    })
    .await
    .unwrap();
    let _leech = leecher
        .add_torrent(AddTorrent {
            peers: vec![
                silent.local_addr().unwrap().into(),
                seeder.listen_addr().into(),
            ],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while (leecher.connections(), leecher.connection_slots()) != (1, 2) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("one connection and one attempt");
    assert_eq!(leecher.half_open(), 1);
}

/// With a session limit of one connection, two seeders are never connected at once, and
/// the download still completes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connection_limit_holds() {
    let fx = fixture(Version::V1);
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (a, _a) = seed_fixture(&fx, a_dir.path()).await;
    let (b, _b) = seed_fixture(&fx, b_dir.path()).await;
    let leecher = Session::start(SessionConfig {
        max_connections: 1,
        ..local_config()
    })
    .await
    .unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![a.listen_addr().into(), b.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let peak = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sampler = {
        let (leecher, peak) = (leecher.clone(), peak.clone());
        tokio::spawn(async move {
            loop {
                peak.fetch_max(
                    leecher.connection_slots(),
                    std::sync::atomic::Ordering::Relaxed,
                );
                tokio::time::sleep(Duration::from_micros(200)).await;
            }
        })
    };
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    sampler.abort();
    assert_eq!(peak.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_files(leech_dir.path(), &fx);
}

async fn magnet_then_download(version: Version) {
    use apitorrent_metainfo::Magnet;

    let fx = fixture(version);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;

    // A magnet link with only the v1 hash (btih) and the seeder as an `x.pe` peer, as
    // most real links look.
    let hashes = fx.torrent.info.info_hashes();
    let v1 = hashes.get_v1().unwrap().to_hex();
    let uri = format!(
        "magnet:?xt=urn:btih:{v1}&dn=pack&x.pe={}",
        seeder.listen_addr()
    );
    let magnet = Magnet::parse(&uri).unwrap();

    let leecher = Session::start(local_config()).await.unwrap();
    let mut fetch = leecher.fetch_metadata(&magnet, None, Via::Internet);
    let fetched = tokio::time::timeout(Duration::from_secs(30), fetch.wait())
        .await
        .unwrap_or_else(|_| panic!("metadata fetch timed out: {:?}", fetch.status()))
        .expect("fetch finished");
    assert_eq!(
        fetched.info[..],
        fx.torrent.info.raw().unwrap()[..],
        "{version:?}"
    );
    assert!(fetched.peers.contains(&seeder.listen_addr().into()));

    let bytes = apitorrent_engine::metadata::torrent_file(&fetched.info, &[], &[]);
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());
    assert_eq!(torrent.info.info_hashes(), hashes);
    let pieces = u32::try_from(torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: fetched.peers,
            ..AddTorrent::new(torrent, leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("{version:?} download timed out: {:?}", leech.stats()));
    assert_files(leech_dir.path(), &fx);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn magnet_v1() {
    magnet_then_download(Version::V1).await;
}

/// A hybrid torrent fetched by its v1 hash: the info dictionary has no piece layers (they
/// aren't part of it), so pieces verify by their v1 hashes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn magnet_hybrid() {
    magnet_then_download(Version::Hybrid).await;
}

/// A fetch that runs into a peer serving the wrong dictionary keeps going and gets the
/// right one from another peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn magnet_ignores_peers_without_the_torrent() {
    use apitorrent_metainfo::Magnet;

    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;
    let v1 = fx.torrent.info.info_hashes().get_v1().unwrap().to_hex();
    // A port nobody listens on, then the real seeder.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_addr = dead.local_addr().unwrap();
    drop(dead);
    let uri = format!(
        "magnet:?xt=urn:btih:{v1}&x.pe={dead_addr}&x.pe={}",
        seeder.listen_addr()
    );
    let leecher = Session::start(local_config()).await.unwrap();
    let mut fetch = leecher.fetch_metadata(&Magnet::parse(&uri).unwrap(), None, Via::Internet);
    let fetched = tokio::time::timeout(Duration::from_secs(30), fetch.wait())
        .await
        .expect("metadata fetch timed out")
        .expect("fetch finished");
    assert_eq!(fetched.info[..], fx.torrent.info.raw().unwrap()[..]);
}

/// Peer exchange: B only knows A, A knows the seeder. B learns of the seeder from A and
/// connects to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pex_spreads_peers() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let a_dir = tempfile::tempdir().unwrap();
    let b_dir = tempfile::tempdir().unwrap();
    let (seeder, seed) = seed_fixture(&fx, seed_dir.path()).await;
    let fast_pex = || SessionConfig {
        pex_interval: Duration::from_secs(1),
        ..local_config()
    };
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let a_session = Session::start(fast_pex()).await.unwrap();
    // A downloads slowly, so it is still a leecher (and connected to the seeder) while
    // B arrives.
    let a = a_session
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            limits: apitorrent_engine::limits::TorrentLimits {
                download_rate: 100_000,
                ..Default::default()
            },
            ..AddTorrent::new(fx.torrent.clone(), a_dir.path().to_path_buf())
        })
        .unwrap();
    wait_for("A to connect to the seeder", || a.stats().peers > 0).await;
    let b_session = Session::start(fast_pex()).await.unwrap();
    let b = b_session
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![a_session.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), b_dir.path().to_path_buf())
        })
        .unwrap();
    // The seeder sees a second leecher only if B learned its address by PEX.
    let mut watch = seed.watch();
    tokio::time::timeout(Duration::from_secs(30), watch.wait_for(|s| s.peers >= 2))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "B never reached the seeder: {:?} {:?}",
                b.stats(),
                seed.stats()
            )
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), b.wait_finished())
        .await
        .expect("B's download timed out");
    assert_files(b_dir.path(), &fx);
}

/// LSD: the session announces its torrent, and connects to a peer it hears about. A plain
/// UDP socket on loopback stands in for the multicast group and the other client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_service_discovery() {
    use apitorrent_engine::lsd::{self, LsdConfig};

    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let (seeder, _seed) = seed_fixture(&fx, seed_dir.path()).await;

    let other = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let leecher = Session::start(SessionConfig {
        lsd: Some(LsdConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            target: other.local_addr().unwrap(),
            group: None,
        }),
        ..local_config()
    })
    .await
    .unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let hash = fx.torrent.info.info_hashes().get_v1().unwrap();

    // The session announces the new torrent within a few seconds.
    let mut buf = [0u8; 1500];
    let (n, _) = tokio::time::timeout(Duration::from_secs(15), other.recv_from(&mut buf))
        .await
        .expect("no LSD announce")
        .unwrap();
    let announce = lsd::decode(&buf[..n]).expect("a valid announce");
    assert_eq!(announce.info_hashes, [hash]);
    assert_eq!(announce.port, leecher.listen_addr().port());

    // Another client announces the same torrent, at the seeder's port.
    let msg = lsd::encode(
        other.local_addr().unwrap(),
        seeder.listen_addr().port(),
        &[hash],
        "someone-else",
    );
    other
        .send_to(&msg, leecher.lsd_addr().unwrap())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("download via LSD timed out: {:?}", leech.stats()));
    assert_files(leech_dir.path(), &fx);
}

/// Fetch a v2-only torrent by its btmh magnet link: the info dictionary has no piece
/// layers, so they come from the seeder by hash requests (BEP 52) before pieces can be
/// downloaded and verified.
async fn v2_magnet(files: Vec<(Vec<String>, Vec<u8>)>, piece_length: u64) {
    use apitorrent_metainfo::Magnet;

    let mut b = TorrentBuilder::new("v2pack", Version::V2).piece_length(piece_length);
    for (path, bytes) in &files {
        let p: Vec<&str> = path.iter().map(String::as_str).collect();
        b = b.file(FileSource::from_bytes(&p, bytes.clone()));
    }
    let torrent = Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap());
    let fx = Fixture {
        torrent: torrent.clone(),
        files,
    };
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    for (path, (_, bytes)) in torrent_paths(seed_dir.path(), &torrent)
        .iter()
        .zip(&fx.files)
    {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), seed.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("v2 seeder check timed out: {:?}", seed.stats()));

    let v2 = torrent.info.info_hashes().get_v2().unwrap().to_hex();
    let uri = format!("magnet:?xt=urn:btmh:1220{v2}&x.pe={}", seeder.listen_addr());
    let leecher = Session::start(local_config()).await.unwrap();
    let mut fetch = leecher.fetch_metadata(&Magnet::parse(&uri).unwrap(), None, Via::Internet);
    let fetched = tokio::time::timeout(Duration::from_secs(30), fetch.wait())
        .await
        .expect("metadata fetch timed out")
        .expect("fetch finished");
    let bytes = apitorrent_engine::metadata::torrent_file(&fetched.info, &[], &[]);
    let fetched_torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());
    assert!(
        fetched_torrent.piece_layers.is_empty(),
        "magnets carry no piece layers"
    );
    let pieces = u32::try_from(fetched_torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: fetched.peers,
            ..AddTorrent::new(fetched_torrent, leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(90), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("v2 download timed out: {:?}", leech.stats()));
    for (path, (_, bytes)) in torrent_paths(leech_dir.path(), &torrent)
        .iter()
        .zip(&fx.files)
    {
        assert!(
            std::fs::read(path).unwrap() == *bytes,
            "{} differs",
            path.display()
        );
    }
}

/// Where each fixture file lives under `root`, by the torrent's own file paths (which
/// include the torrent's directory for multi-file torrents; pad entries skipped).
fn torrent_paths(root: &Path, torrent: &Torrent) -> Vec<std::path::PathBuf> {
    torrent
        .info
        .files
        .iter()
        .filter(|f| !f.is_pad())
        .map(|f| {
            let mut p = root.to_path_buf();
            for c in &f.path {
                p.push(c);
            }
            p
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_magnet_small_layers() {
    v2_magnet(
        vec![
            (vec!["a.bin".into()], data(1_500_000, 11)),
            (vec!["b.bin".into()], data(30_000, 12)),
        ],
        64 * 1024,
    )
    .await;
}

/// 640 pieces of 16 KiB: the layer is 1024 wide, fetched in two chunks with proofs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_magnet_chunked_layers() {
    v2_magnet(
        vec![(vec!["big.bin".into()], data(640 * 16 * 1024 - 7, 13))],
        16 * 1024,
    )
    .await;
}

/// A minimal HTTP/1.1 file server with `Range` support, for web seed tests. One request
/// per connection.
async fn serve_files(root: std::path::PathBuf) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn decode(path: &str) -> String {
        let bytes = path.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let root = root.clone();
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    req.extend_from_slice(&buf[..n]);
                }
                let text = String::from_utf8_lossy(&req).into_owned();
                let mut lines = text.lines();
                let path = lines.next().unwrap().split(' ').nth(1).unwrap().to_owned();
                let range = lines
                    .find_map(|l| {
                        l.strip_prefix("range: ")
                            .or_else(|| l.strip_prefix("Range: "))
                    })
                    .map(|r| r.trim_start_matches("bytes=").to_owned());
                let mut file = root.clone();
                for c in decode(&path).trim_start_matches('/').split('/') {
                    file.push(c);
                }
                let Ok(data) = std::fs::read(&file) else {
                    let _ = sock
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                };
                let (start, end) = match range {
                    Some(r) => {
                        let (a, b) = r.split_once('-').unwrap();
                        (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap())
                    }
                    None => (0, data.len() - 1),
                };
                let body = &data[start..=end];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len(),
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(body).await;
            });
        }
    });
    addr
}

/// A multi-file torrent downloaded from a web seed alone (its URL is a directory).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webseed_multi_file() {
    let files: Vec<(Vec<String>, Vec<u8>)> = vec![
        (vec!["big.bin".into()], data(700_000, 21)),
        (vec!["dir".into(), "a file.txt".into()], data(50_000, 22)),
    ];
    let seed_dir = tempfile::tempdir().unwrap();
    for (path, bytes) in &files {
        let mut p = seed_dir.path().join("pack");
        for c in path {
            p.push(c);
        }
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, bytes).unwrap();
    }
    let server = serve_files(seed_dir.path().to_path_buf()).await;
    let mut b = TorrentBuilder::new("pack", Version::V1)
        .piece_length(64 * 1024)
        .web_seed(format!("http://{server}/"));
    for (path, bytes) in &files {
        let p: Vec<&str> = path.iter().map(String::as_str).collect();
        b = b.file(FileSource::from_bytes(&p, bytes.clone()));
    }
    let torrent = Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap());
    let fx = Fixture { torrent, files };

    let leech_dir = tempfile::tempdir().unwrap();
    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("web seed download timed out: {:?}", leech.stats()));
    assert_files(leech_dir.path(), &fx);
}

/// A single-file torrent whose web seed URL names the file itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webseed_single_file() {
    let bytes = data(300_000, 31);
    let seed_dir = tempfile::tempdir().unwrap();
    std::fs::write(seed_dir.path().join("mirror.iso"), &bytes).unwrap();
    let server = serve_files(seed_dir.path().to_path_buf()).await;
    let torrent_bytes = TorrentBuilder::new("linux.iso", Version::V1)
        .piece_length(32 * 1024)
        .web_seed(format!("http://{server}/mirror.iso"))
        .file(FileSource::from_bytes(&[], bytes.clone()))
        .build()
        .unwrap();
    let torrent = Arc::new(Torrent::from_bytes(&torrent_bytes).unwrap());
    let leech_dir = tempfile::tempdir().unwrap();
    let leecher = Session::start(local_config()).await.unwrap();
    let pieces = u32::try_from(torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            ..AddTorrent::new(torrent, leech_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("web seed download timed out: {:?}", leech.stats()));
    assert_eq!(
        std::fs::read(leech_dir.path().join("linux.iso")).unwrap(),
        bytes
    );
}

/// A magnet link with no trackers and no peers, found through the DHT: the seeder
/// announces its torrent there, and the leecher's metadata fetch looks it up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn magnet_found_through_the_dht() {
    use apitorrent_dht::{Dht, DhtConfig, NodeConfig};
    use apitorrent_metainfo::Magnet;

    let dht_config = |bootstrap: Vec<String>| DhtConfig {
        bind_v4: Some("127.0.0.1:0".parse().unwrap()),
        bind_v6: None,
        bootstrap,
        state: None,
        node: NodeConfig {
            query_timeout: Duration::from_secs(2),
            ..NodeConfig::default()
        },
    };
    // A plain DHT node that both sides bootstrap from, and that stores the announce.
    let boot = Dht::start(&Net::unbound(), dht_config(Vec::new()))
        .await
        .unwrap();
    let boot_addr = boot.local_addr_v4().unwrap().to_string();

    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let seeder = Session::start(SessionConfig {
        dht: Some(dht_config(vec![boot_addr.clone()])),
        ..local_config()
    })
    .await
    .unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            fx.torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    seed.wait_finished().await;

    let leecher = Session::start(SessionConfig {
        dht: Some(dht_config(vec![boot_addr])),
        ..local_config()
    })
    .await
    .unwrap();
    let v1 = fx.torrent.info.info_hashes().get_v1().unwrap().to_hex();
    let magnet = Magnet::parse(&format!("magnet:?xt=urn:btih:{v1}")).unwrap();
    let mut fetch = leecher.fetch_metadata(&magnet, None, Via::Internet);
    let fetched = tokio::time::timeout(Duration::from_secs(60), fetch.wait())
        .await
        .unwrap_or_else(|_| panic!("no metadata via the DHT: {:?}", fetch.status()))
        .expect("fetch finished");
    assert_eq!(fetched.info[..], fx.torrent.info.raw().unwrap()[..]);
    assert!(fetched.peers.contains(&seeder.listen_addr().into()));
    assert!(leecher.uplinks(None)[0].dht.is_some());
    assert!(leecher.dht_state().await.is_some_and(|s| !s.is_empty()));
}

/// How a connection between a seeder and a leecher with these configurations ends up: the
/// leecher's view and the seeder's view of (uTP, encrypted), after a full download. `None`
/// when they never connect within `patience`.
async fn link_between(
    seed_config: SessionConfig,
    leech_config: SessionConfig,
    patience: Duration,
) -> Option<((bool, bool), (bool, bool))> {
    link_via(seed_config, leech_config, patience, Session::listen_addr).await
}

/// [`link_between`], with the leecher told of the seeder at `seed_addr(&seeder)`.
async fn link_via(
    seed_config: SessionConfig,
    leech_config: SessionConfig,
    patience: Duration,
    seed_addr: fn(&Session) -> std::net::SocketAddr,
) -> Option<((bool, bool), (bool, bool))> {
    // These tests check which link is chosen, not how fast it is made. Under load, the
    // default 5 s uTP connect timed out and the leecher fell back to TCP (seen as a
    // flake, with "uTP: connect failed: the connection timed out" in the log). So when
    // the seeder has uTP to answer, the leecher waits for it as long as the test does.
    let leech_config = if seed_config.utp {
        SessionConfig {
            utp_connect_timeout: patience,
            ..leech_config
        }
    } else {
        leech_config
    };
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    write_files(seed_dir.path(), &fx);
    let seeder = Session::start(seed_config).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            fx.torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    seed.wait_finished().await;
    let leecher = Session::start(leech_config).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seed_addr(&seeder).into()],
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    // Both ends report the link while they are connected.
    let views = tokio::time::timeout(patience, async {
        loop {
            let ours = leech.peers().await;
            let theirs = seed.peers().await;
            if let (Some(a), Some(b)) = (ours.first(), theirs.first()) {
                let utp = |p: &apitorrent_engine::PeerInfo| p.transport == Transport::Utp;
                return ((utp(a), a.encrypted), (utp(b), b.encrypted));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .ok();
    if views.is_some() {
        tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
            .await
            .expect("download timed out");
        assert!(leech.shutdown().await.unwrap().is_full());
        assert_files(leech_dir.path(), &fx);
    } else {
        assert_eq!(leech.stats().pieces_have, 0);
        leech.shutdown().await;
    }
    seed.shutdown().await;
    views
}

const CONNECT_PATIENCE: Duration = Duration::from_secs(30);

#[tokio::test]
async fn default_links_are_encrypted_utp() {
    let views = link_between(local_config(), local_config(), CONNECT_PATIENCE).await;
    assert_eq!(views, Some(((true, true), (true, true))));
}

/// The peer port takes both families on one port number, and IPv6 peers connect over uTP
/// and TCP alike.
#[tokio::test]
async fn ipv6_peers_connect_over_utp_and_tcp() {
    let session = Session::start(dual_stack_config()).await.unwrap();
    let addrs = session.listen_addrs();
    assert_eq!(addrs.len(), 2, "{addrs:?}");
    assert!(addrs[0].is_ipv4() && addrs[1].is_ipv6(), "{addrs:?}");
    assert_eq!(addrs[0].port(), addrs[1].port());
    assert_eq!(session.utp_addrs(), addrs, "uTP on the same addresses");
    let report = session.reachability();
    for family in [&report.ipv4, &report.ipv6] {
        assert!(family.tcp.is_some() && family.utp.is_some(), "{report:?}");
    }
    drop(session);

    let views = link_via(
        dual_stack_config(),
        dual_stack_config(),
        CONNECT_PATIENCE,
        ipv6_addr,
    )
    .await;
    assert_eq!(views, Some(((true, true), (true, true))));
    let leech = SessionConfig {
        prefer_utp: false,
        ..dual_stack_config()
    };
    let views = link_via(dual_stack_config(), leech, CONNECT_PATIENCE, ipv6_addr).await;
    assert_eq!(views, Some(((false, true), (false, true))));
}

/// Listen addresses with different ports are refused rather than half used.
#[tokio::test]
async fn listen_addresses_share_one_port() {
    let config = SessionConfig {
        listen: vec![
            "127.0.0.1:0".parse().unwrap(),
            "[::1]:6881".parse().unwrap(),
        ],
        ..SessionConfig::default()
    };
    let e = Session::start(config).await.unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "{e}");
}

#[tokio::test]
async fn tcp_when_utp_is_not_preferred() {
    let leech = SessionConfig {
        prefer_utp: false,
        ..local_config()
    };
    let views = link_between(local_config(), leech, CONNECT_PATIENCE).await;
    assert_eq!(views, Some(((false, true), (false, true))));
}

#[tokio::test]
async fn falls_back_to_tcp_when_the_peer_has_no_utp() {
    let seed = SessionConfig {
        utp: false,
        ..local_config()
    };
    let views = link_between(seed, local_config(), CONNECT_PATIENCE).await;
    assert_eq!(views, Some(((false, true), (false, true))));
}

#[tokio::test]
async fn plaintext_when_we_disable_encryption() {
    let leech = SessionConfig {
        encryption: apitorrent_mse::Policy::Disabled,
        ..local_config()
    };
    let views = link_between(local_config(), leech, CONNECT_PATIENCE).await;
    assert_eq!(views, Some(((true, false), (true, false))));
}

#[tokio::test]
async fn retries_in_plaintext_when_the_peer_refuses_encryption() {
    let seed = SessionConfig {
        encryption: apitorrent_mse::Policy::Disabled,
        ..local_config()
    };
    let views = link_between(seed, local_config(), CONNECT_PATIENCE).await;
    assert_eq!(views, Some(((true, false), (true, false))));
}

#[tokio::test]
async fn obfuscation_only_when_both_prefer_plaintext() {
    let plain = || SessionConfig {
        encryption: apitorrent_mse::Policy::Enabled(apitorrent_mse::Preference::Plaintext),
        ..local_config()
    };
    let views = link_between(plain(), plain(), CONNECT_PATIENCE).await;
    assert_eq!(views, Some(((true, false), (true, false))));
}

#[tokio::test]
async fn required_encryption_refuses_plaintext_peers() {
    let required = || SessionConfig {
        encryption: apitorrent_mse::Policy::Required,
        ..local_config()
    };
    let disabled = || SessionConfig {
        encryption: apitorrent_mse::Policy::Disabled,
        ..local_config()
    };
    let patience = Duration::from_secs(4);
    assert_eq!(link_between(required(), disabled(), patience).await, None);
    assert_eq!(link_between(disabled(), required(), patience).await, None);
    let views = link_between(required(), local_config(), CONNECT_PATIENCE).await;
    assert_eq!(views, Some(((true, true), (true, true))));
}

#[tokio::test]
async fn encryption_can_change_while_running() {
    // A running seeder switched to required encryption shuts out a plaintext-only peer...
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let (seeder, seed) = seed_fixture(&fx, seed_dir.path()).await;
    seeder.set_encryption(apitorrent_mse::Policy::Required);
    assert_eq!(seeder.encryption(), apitorrent_mse::Policy::Required);
    let leech_dir = tempfile::tempdir().unwrap();
    let leecher = Session::start(SessionConfig {
        encryption: apitorrent_mse::Policy::Disabled,
        ..local_config()
    })
    .await
    .unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let add = |dir: &Path| AddTorrent {
        have: Some(Bitfield::new(pieces)),
        peers: vec![seeder.listen_addr().into()],
        ..AddTorrent::new(fx.torrent.clone(), dir.to_path_buf())
    };
    let leech = leecher.add_torrent(add(leech_dir.path())).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(seed.peers().await.is_empty());
    assert_eq!(leech.stats().pieces_have, 0);
    leech.shutdown().await;
    // ...and switched back, lets the next one in.
    seeder.set_encryption(apitorrent_mse::Policy::default());
    let leech_dir2 = tempfile::tempdir().unwrap();
    let leech = leecher.add_torrent(add(leech_dir2.path())).unwrap();
    tokio::time::timeout(Duration::from_secs(60), leech.wait_finished())
        .await
        .expect("download timed out");
    assert!(leech.shutdown().await.unwrap().is_full());
    seed.shutdown().await;
}

/// Resume data can be behind the files: the pieces it lacks are checked, and only those. A
/// damaged piece it says is there shows that: it isn't read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_missing_pieces_are_checked() {
    let fx = fixture(Version::V1);
    let dir = tempfile::tempdir().unwrap();
    let (session, seed) = seed_fixture(&fx, dir.path()).await;
    seed.shutdown().await;
    // The first byte of big.bin, in piece 0.
    let path = dir.path().join("pack/big.bin");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&path, bytes).unwrap();

    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    for (known, found) in [(true, pieces), (false, pieces - 1)] {
        let mut have = Bitfield::new(pieces);
        if known {
            have.set(0);
        }
        let t = session
            .add_torrent(AddTorrent {
                have: Some(have),
                check_missing: true,
                paused: true,
                ..AddTorrent::new(fx.torrent.clone(), dir.path().to_path_buf())
            })
            .unwrap();
        let have = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if let Some(have) = t.checked() {
                    break have;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the check timed out");
        assert_eq!((have.get(0), have.count_ones()), (known, found));
        t.shutdown().await;
    }
}

/// With a file order, files complete in that order; a completed file can be moved out of
/// the save directory while the rest still downloads, and is seeded from its new place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_complete_in_order_and_move_while_seeding() {
    let fx = fixture(Version::V1);
    let seed_dir = tempfile::tempdir().unwrap();
    let leech_dir = tempfile::tempdir().unwrap();
    let public = tempfile::tempdir().unwrap();
    let (seeder, seed) = seed_fixture(&fx, seed_dir.path()).await;
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();

    let leecher = Session::start(local_config()).await.unwrap();
    let mut events = leecher.file_events();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![seeder.listen_addr().into()],
            // tail.bin, then small.txt, then big.bin.
            file_order: Some(vec![3, 1, 0]),
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let moved_to = public.path().join("tail.bin");
    let mut completed = Vec::new();
    tokio::time::timeout(Duration::from_secs(60), async {
        while completed.len() < 3 {
            let e = events.recv().await.expect("file events");
            assert_eq!(e.torrent, leech.info_hashes());
            if e.file == 3 {
                leech.relocate_file(3, moved_to.clone()).await.unwrap();
            }
            completed.push(e.file);
        }
    })
    .await
    .expect("files did not complete");
    // On loopback every piece is requested almost at once, so the two small files may
    // finish either way round (exact order is the picker tests' job); big.bin, last in the
    // order, finishes last.
    assert_eq!(completed.last(), Some(&0), "{completed:?}");
    completed.sort_unstable();
    assert_eq!(completed, [0, 1, 3]);
    leech.wait_finished().await;
    let root = leech_dir.path().join("pack");
    assert!(!root.join("tail.bin").exists());
    assert_eq!(std::fs::read(&moved_to).unwrap(), fx.files[3].1);
    assert_eq!(
        leech.file_paths()[3]
            .as_deref()
            .map(std::fs::canonicalize)
            .transpose()
            .unwrap(),
        Some(std::fs::canonicalize(&moved_to).unwrap())
    );
    seed.shutdown().await;
    drop(seeder);

    // A second leecher gets everything, tail.bin included, from the first.
    let second_dir = tempfile::tempdir().unwrap();
    let second = Session::start(local_config()).await.unwrap();
    let other = second
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            peers: vec![leecher.listen_addr().into()],
            ..AddTorrent::new(fx.torrent.clone(), second_dir.path().to_path_buf())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), other.wait_finished())
        .await
        .expect("second download timed out");
    other.shutdown().await;
    assert_files(second_dir.path(), &fx);
    leech.shutdown().await;
}

/// A relocated file is found where it was moved when the torrent is added again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relocated_files_are_found_again() {
    let fx = fixture(Version::V1);
    let dir = tempfile::tempdir().unwrap();
    let public = tempfile::tempdir().unwrap();
    let (session, seed) = seed_fixture(&fx, dir.path()).await;
    let moved_to = public.path().join("sub").join("big.bin");
    seed.relocate_file(0, moved_to.clone()).await.unwrap();
    assert!(
        seed.relocate_file(0, dir.path().join("pack").join("tail.bin"))
            .await
            .is_err(),
        "never over an existing file"
    );
    seed.shutdown().await;
    drop(session);

    let mut locations = vec![None; fx.torrent.info.files.len()];
    locations[0] = Some(moved_to);
    let session = Session::start(local_config()).await.unwrap();
    let again = session
        .add_torrent(AddTorrent {
            have: None,
            file_locations: Some(locations),
            ..AddTorrent::new(fx.torrent.clone(), dir.path().to_path_buf())
        })
        .unwrap();
    let stats = tokio::time::timeout(Duration::from_secs(30), again.wait_finished())
        .await
        .expect("check timed out");
    assert_eq!(stats.pieces_have, stats.pieces_total, "every piece found");
    again.shutdown().await;
}

/// A recheck reads every piece again: damage on disk shows up as missing pieces, and
/// repairing it brings them back. A paused torrent stays paused through it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recheck_finds_damaged_and_repaired_pieces() {
    use std::io::{Seek, SeekFrom, Write};

    let fx = fixture(Version::V1);
    let dir = tempfile::tempdir().unwrap();
    let (_session, seed) = seed_fixture(&fx, dir.path()).await;
    let total = seed.stats().pieces_total;
    assert_eq!(seed.stats().pieces_have, total);
    seed.pause().await;
    wait_for("paused", || seed.stats().state == TorrentState::Paused).await;

    let big = dir.path().join("pack").join("big.bin");
    let damage = |byte: u8| {
        let mut f = std::fs::OpenOptions::new().write(true).open(&big).unwrap();
        f.seek(SeekFrom::Start(200_000)).unwrap();
        f.write_all(&[byte; 1000]).unwrap();
    };
    damage(0xAB);
    seed.recheck().await;
    wait_for("a short recheck", || {
        let s = seed.stats();
        s.state == TorrentState::Paused && s.pieces_have < total
    })
    .await;
    assert_eq!(
        seed.stats().pieces_have,
        total - 1,
        "one piece holds the damage"
    );
    assert!(seed.have().await.is_some_and(|h| !h.is_full()));

    // Put the original bytes back.
    let original = &fx.files[0].1[200_000..201_000];
    {
        let mut f = std::fs::OpenOptions::new().write(true).open(&big).unwrap();
        f.seek(SeekFrom::Start(200_000)).unwrap();
        f.write_all(original).unwrap();
    }
    seed.recheck().await;
    wait_for("a full recheck", || {
        let s = seed.stats();
        s.state == TorrentState::Paused && s.pieces_have == total
    })
    .await;
    seed.resume().await;
    wait_for("seeding again", || {
        seed.stats().state == TorrentState::Seeding
    })
    .await;
}

/// A recheck of a running, seeding torrent reads every piece again too: damage on disk
/// shows up as a missing piece without pausing first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recheck_of_a_seeding_torrent_finds_damage() {
    use std::io::{Seek, SeekFrom, Write};

    let fx = fixture(Version::V1);
    let dir = tempfile::tempdir().unwrap();
    let (_session, seed) = seed_fixture(&fx, dir.path()).await;
    let total = seed.stats().pieces_total;
    wait_for("seeding", || seed.stats().state == TorrentState::Seeding).await;

    let big = dir.path().join("pack").join("big.bin");
    {
        let mut f = std::fs::OpenOptions::new().write(true).open(&big).unwrap();
        f.seek(SeekFrom::Start(200_000)).unwrap();
        f.write_all(&[0xAB; 1000]).unwrap();
    }
    seed.recheck().await;
    wait_for("the recheck to find the damage", || {
        seed.stats().pieces_have == total - 1
    })
    .await;
}

/// Blocks of a piece still downloading are only in memory. A stop saves them, and the next
/// start picks them up: only the rest of the piece is downloaded again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_keeps_the_blocks_of_a_piece_in_progress() {
    // One 1 MiB piece, from a seeder sending 256 KiB/s: a stop after a second lands
    // mid-piece.
    let bytes = data(1 << 20, 9);
    let torrent = Arc::new(
        Torrent::from_bytes(
            &TorrentBuilder::new("one.bin", Version::V1)
                .piece_length(1 << 20)
                .file(FileSource::from_bytes(&[], bytes.clone()))
                .build()
                .unwrap(),
        )
        .unwrap(),
    );
    let seed_dir = tempfile::tempdir().unwrap();
    std::fs::write(seed_dir.path().join("one.bin"), &bytes).unwrap();
    let seeder = Session::start(SessionConfig {
        upload_rate: 256 * 1024,
        ..local_config()
    })
    .await
    .unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(
            torrent.clone(),
            seed_dir.path().to_path_buf(),
        ))
        .unwrap();
    seed.wait_finished().await;

    let leech_dir = tempfile::tempdir().unwrap();
    let add = || AddTorrent {
        have: Some(Bitfield::new(1)),
        peers: vec![seeder.listen_addr().into()],
        ..AddTorrent::new(torrent.clone(), leech_dir.path().to_path_buf())
    };
    let first = Session::start(local_config()).await.unwrap();
    let leech = first.add_torrent(add()).unwrap();
    wait_for("some blocks", || leech.stats().downloaded >= 128 * 1024).await;
    let have = leech.shutdown().await.expect("stopped with its pieces");
    assert_eq!(have.count_ones(), 0, "the piece isn't done");
    drop(first);

    let id = torrent.info.info_hashes().id_string();
    let saved = apitorrent_engine::partial::path_for(
        &leech_dir
            .path()
            .join(".apitorrent")
            .join(format!("{id}.parts")),
    );
    let layout = apitorrent_engine::layout::Layout::from_info(&torrent.info);
    let started = apitorrent_engine::partial::load(&saved, &layout).unwrap();
    assert_eq!(started.len(), 1);
    let kept = started[0].blocks.len() as u64 * 16 * 1024;
    assert!(kept >= 128 * 1024, "kept {kept} bytes");

    let second = Session::start(local_config()).await.unwrap();
    let leech = second.add_torrent(add()).unwrap();
    let stats = tokio::time::timeout(Duration::from_secs(30), leech.wait_finished())
        .await
        .expect("download timed out");
    assert_eq!(stats.pieces_have, 1);
    assert!(
        stats.downloaded <= (1 << 20) - kept,
        "downloaded {} after keeping {kept}",
        stats.downloaded
    );
    assert_eq!(
        std::fs::read(leech_dir.path().join("one.bin")).unwrap(),
        bytes
    );
    assert!(!saved.exists(), "read once, then removed");
    leech.shutdown().await;
    seed.shutdown().await;
}

/// Peers added by hand obey what others do, and what stops one is said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn peers_added_by_hand_say_what_stops_them() {
    use apitorrent_engine::ByHand;
    use apitorrent_engine::ban::Blocked;
    async fn end(answer: ByHand) -> Result<(), Text> {
        let ByHand::Dialing(end) = answer else {
            panic!("not dialed: {answer:?}");
        };
        tokio::time::timeout(Duration::from_secs(30), end)
            .await
            .expect("it says nothing")
            .expect("forgotten")
    }
    let fx = fixture(Version::V1);
    let (dir, other_dir, leech_dir) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let (seeder, _seed) = seed_fixture(&fx, dir.path()).await;
    let (other, _other_seed) = seed_fixture(&fx, other_dir.path()).await;
    let leecher = Session::start(SessionConfig {
        max_connections: 1,
        ..local_config()
    })
    .await
    .unwrap();
    let (list, _) = apitorrent_engine::ban::Blocklist::parse("test:192.0.2.0-192.0.2.9");
    leecher.set_blocklist(apitorrent_engine::ban::BlocklistSource::Settings, list);
    leecher.ban(&"192.0.2.50".parse().unwrap());
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let leech = leecher
        .add_torrent(AddTorrent {
            have: Some(Bitfield::new(pieces)),
            paused: true,
            limits: apitorrent_engine::limits::TorrentLimits {
                download_rate: 200_000,
                ..Default::default()
            },
            ..AddTorrent::new(fx.torrent.clone(), leech_dir.path().to_path_buf())
        })
        .unwrap();
    let entry = leech.stats().entries[0].key;
    let add = async |peers: &[std::net::SocketAddr]| {
        leech
            .add_peers_by_hand(entry, peers.to_vec())
            .await
            .unwrap()
    };
    let [listed, banned, kept] = <[ByHand; 3]>::try_from(
        add(&[
            "[::ffff:192.0.2.1]:1".parse().unwrap(),
            "192.0.2.50:1".parse().unwrap(),
            seeder.listen_addr(),
        ])
        .await,
    )
    .unwrap();
    assert!(matches!(listed, ByHand::Blocked(Blocked::Listed)));
    assert!(matches!(banned, ByHand::Blocked(Blocked::Banned)));
    assert!(matches!(kept, ByHand::NotRunning));

    // It is remembered, and there is no room for another.
    leech.resume().await;
    wait_for("the peer", || leech.stats().peers == 1).await;
    let answers = add(&[seeder.listen_addr(), other.listen_addr()]).await;
    assert!(
        matches!(answers[..], [ByHand::AlreadyConnected, ByHand::NoSlot]),
        "{answers:?}"
    );
    leecher.set_connection_limits(10, 10, 0);
    let [now] = <[ByHand; 1]>::try_from(add(&[other.listen_addr()]).await).unwrap();
    assert_eq!(end(now).await, Ok(()));

    // Nobody is there. The port stays taken meanwhile, without listening: a session of another
    // test could get it, and has the same torrent.
    let taken = tokio::net::TcpSocket::new_v4().unwrap();
    taken.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let gone = taken.local_addr().unwrap();
    let [failed] = <[ByHand; 1]>::try_from(add(&[gone]).await).unwrap();
    assert!(end(failed).await.is_err_and(|why| !why.is_empty()));
    drop(taken);
    // Nor are we somebody.
    let [own] = <[ByHand; 1]>::try_from(add(&[leecher.listen_addr()]).await).unwrap();
    assert!(end(own).await.is_err());

    leecher
        .set_networks(server(NetworkSet::only(to(MISSING))))
        .unwrap();
    wait_for("the interface to go", || leech.stats().peers == 0).await;
    let answers = add(&[seeder.listen_addr()]).await;
    assert!(matches!(answers[..], [ByHand::NoNetwork]), "{answers:?}");
    // The same with nothing but a backup.
    let mut backup = NetworkSet::only(to(MISSING));
    backup.members[0].backup = true;
    leecher.set_networks(server(backup)).unwrap();
    let answers = add(&[seeder.listen_addr()]).await;
    assert!(matches!(answers[..], [ByHand::NoNetwork]), "{answers:?}");
}

/// A stored `.torrent` that counts its reads, and can be lost.
struct Stored {
    bytes: std::sync::Mutex<Option<Vec<u8>>>,
    reads: std::sync::atomic::AtomicUsize,
}

impl apitorrent_metainfo::TorrentSource for Stored {
    fn read(&self) -> std::io::Result<Vec<u8>> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let bytes = self.bytes.lock().unwrap().clone();
        bytes.ok_or_else(|| std::io::Error::other("lost"))
    }
}

/// A seed's piece hashes leave memory. They come back, once, for a peer that asks for the
/// metadata and for a recheck; when they can't be read, that is an error, not missing data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seed_lets_go_of_its_piece_hashes() {
    use apitorrent_metainfo::Magnet;

    // Over 16 KiB of metadata, so a peer asks for more than one piece of it.
    let content = data(16 * 1024 * 1000, 7);
    let bytes = TorrentBuilder::new("big.bin", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], content.clone()))
        .build()
        .unwrap();
    let torrent = Arc::new(Torrent::from_bytes(&bytes).unwrap());
    let whole = torrent.info.raw().unwrap().to_vec();
    let stored = Arc::new(Stored {
        bytes: std::sync::Mutex::new(Some(bytes)),
        reads: std::sync::atomic::AtomicUsize::new(0),
    });
    let reads = || stored.reads.load(std::sync::atomic::Ordering::Relaxed);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big.bin"), &content).unwrap();
    let seeder = Session::start(local_config()).await.unwrap();
    let seed = seeder
        .add_torrent(AddTorrent::new(torrent.clone(), dir.path().to_path_buf()))
        .unwrap();
    torrent.info.shelve(stored.clone(), &[]);
    seed.wait_finished().await;
    wait_for("the hashes to go", || {
        torrent.info.raw_in_memory().is_none()
    })
    .await;
    assert_eq!(reads(), 0, "the first check had them");

    let magnet = Magnet::parse(&format!(
        "magnet:?xt=urn:btih:{}&x.pe={}",
        torrent.info.info_hashes().get_v1().unwrap().to_hex(),
        seeder.listen_addr()
    ))
    .unwrap();
    let leecher = Session::start(local_config()).await.unwrap();
    let mut fetch = leecher.fetch_metadata(&magnet, None, Via::Internet);
    let fetched = tokio::time::timeout(Duration::from_secs(30), fetch.wait())
        .await
        .expect("metadata fetch timed out")
        .expect("fetch finished");
    assert_eq!(fetched.info[..], whole[..]);
    assert_eq!(reads(), 1, "one read for all its pieces");

    seed.recheck().await;
    wait_for("the recheck", || {
        seed.stats().state == TorrentState::Seeding && seed.stats().pieces_have == 1000
    })
    .await;
    seed.shutdown().await;

    // Lost: the check fails, rather than finding nothing.
    let again = seeder
        .add_torrent(AddTorrent {
            have: Some(Bitfield::full(1000)),
            ..AddTorrent::new(torrent.clone(), dir.path().to_path_buf())
        })
        .unwrap();
    again.wait_finished().await;
    wait_for("the hashes to go again", || {
        torrent.info.raw_in_memory().is_none()
    })
    .await;
    *stored.bytes.lock().unwrap() = None;
    again.recheck().await;
    wait_for("the error", || again.stats().state == TorrentState::Error).await;
}
