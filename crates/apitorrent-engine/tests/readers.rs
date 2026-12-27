//! Reading files while they download (see `FileReader`).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::{AddTorrent, CantRead, Session, SessionConfig, TorrentHandle};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};

const PIECE: usize = 64 * 1024;
const FILM: usize = 256 * PIECE - 1000;

const NOTES_FILE: &str = "a notes.txt";
const FILM_FILE: &str = "film.bin";

fn data(len: usize, seed: u64) -> Vec<u8> {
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
    notes: Vec<u8>,
    film: Vec<u8>,
}

fn fixture(version: Version) -> Fixture {
    let (notes, film) = (data(PIECE + 500, 1), data(FILM, 2));
    let bytes = TorrentBuilder::new("pack", version)
        .piece_length(PIECE as u64)
        .file(FileSource::from_bytes(&[NOTES_FILE], notes.clone()))
        .file(FileSource::from_bytes(&[FILM_FILE], film.clone()))
        .build()
        .unwrap();
    Fixture {
        torrent: Arc::new(Torrent::from_bytes(&bytes).unwrap()),
        notes,
        film,
    }
}

fn config() -> SessionConfig {
    SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        ..SessionConfig::default()
    }
}

struct Pair {
    fx: Fixture,
    /// Which file of the torrent the film is (padding files count).
    film: usize,
    _seeder: (Session, TorrentHandle, tempfile::TempDir),
    _leecher: (Session, tempfile::TempDir),
    leech: TorrentHandle,
}

/// Writes the film at the size the torrent names, whichever file number it has.
fn write(root: &Path, fx: &Fixture) {
    std::fs::create_dir_all(root.join("pack")).unwrap();
    std::fs::write(root.join("pack").join(NOTES_FILE), &fx.notes).unwrap();
    std::fs::write(root.join("pack").join(FILM_FILE), &fx.film).unwrap();
}

/// A seeder that sends `rate` bytes a second, and a leecher that has nothing yet.
async fn pair(version: Version, rate: u64, change: impl FnOnce(&mut AddTorrent)) -> Pair {
    // As patient as by default: on a busy machine, what comes can take seconds.
    pair_with(config(), version, rate, change).await
}

/// The same, with the leecher's settings.
async fn pair_with(
    leecher: SessionConfig,
    version: Version,
    rate: u64,
    change: impl FnOnce(&mut AddTorrent),
) -> Pair {
    let fx = fixture(version);
    let seed_dir = tempfile::tempdir().unwrap();
    write(seed_dir.path(), &fx);
    let seeder = Session::start(config()).await.unwrap();
    seeder.set_rate_limits(0, rate);
    let seed = seeder
        .add_torrent(AddTorrent::new(fx.torrent.clone(), seed_dir.path()))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), seed.wait_finished())
        .await
        .expect("seeder check timed out");

    let dir = tempfile::tempdir().unwrap();
    let leecher = Session::start(leecher).await.unwrap();
    let pieces = u32::try_from(fx.torrent.info.piece_count()).unwrap();
    let mut add = AddTorrent {
        have: Some(Bitfield::new(pieces)),
        peers: vec![seeder.listen_addr().into()],
        ..AddTorrent::new(fx.torrent.clone(), dir.path())
    };
    change(&mut add);
    let leech = leecher.add_torrent(add).unwrap();
    let files = &fx.torrent.info.files;
    let film = files
        .iter()
        .position(|f| f.path.last().is_some_and(|n| n == FILM_FILE))
        .unwrap();
    Pair {
        fx,
        film,
        _seeder: (seeder, seed, seed_dir),
        _leecher: (leecher, dir),
        leech,
    }
}

const RATE: u64 = 4 * 1024 * 1024;

async fn reads_while_downloading(version: Version) {
    let p = pair(version, RATE, |_| {}).await;
    let film = &p.fx.film;
    let reader = p.leech.read_file(p.film);
    // The end first, as players do, then the start, then a jump.
    for (from, len) in [
        (FILM - 5000, 5000),
        (0, 200_000),
        (200_000, 100_000),
        (150 * PIECE + 77, 150_000),
    ] {
        let got = reader.read(from as u64, len).await.unwrap();
        assert!(got == film[from..from + len], "{version:?} {from}+{len}");
    }
    let stats = p.leech.stats();
    assert!(
        stats.pieces_have < stats.pieces_total * 3 / 4,
        "{version:?}: {} of {} pieces came first",
        stats.pieces_have,
        stats.pieces_total
    );
    // Reading on to the end works, across everything not here yet.
    let mut at = 160 * PIECE;
    while at < FILM {
        let len = (FILM - at).min(256 * 1024);
        assert!(reader.read(at as u64, len).await.unwrap() == film[at..at + len]);
        at += len;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_while_downloading_v1() {
    reads_while_downloading(Version::V1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_while_downloading_v2() {
    reads_while_downloading(Version::V2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_while_downloading_hybrid() {
    reads_while_downloading(Version::Hybrid).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_readers_share_a_torrent() {
    let p = pair(Version::V1, RATE, |_| {}).await;
    let film = &p.fx.film;
    let (a, b) = (p.leech.read_file(p.film), p.leech.read_file(p.film));
    let half = 128 * PIECE;
    let (got_a, got_b) = tokio::join!(a.read(0, 300_000), b.read(half as u64, 300_000));
    assert!(got_a.unwrap() == film[..300_000]);
    assert!(got_b.unwrap() == film[half..half + 300_000]);
    assert!(p.leech.stats().pieces_have < 128, "{:?}", p.leech.stats());
}

/// Once its reader is gone, a file isn't fetched first any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_reader_ends_its_priority() {
    let p = pair(Version::V1, RATE / 2, |_| {}).await;
    p.leech.set_stream(p.film, Some(0)).await;
    let from = 128 * PIECE;
    let reader = p.leech.read_file(p.film);
    reader.read(from as u64, 100_000).await.unwrap();
    drop(reader);
    // A tick notices, and what was asked for already arrives.
    tokio::time::sleep(Duration::from_millis(1800)).await;
    let before = p.leech.have().await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let after = p.leech.have().await.unwrap();
    let new: Vec<u32> = (0..after.len())
        .filter(|&i| after.get(i) && !before.get(i))
        .collect();
    // In order from the start again (the file's end comes early too, for players).
    assert!(!new.is_empty());
    assert!(!new.iter().any(|i| (128..220).contains(i)), "{new:?}");
}

/// A reader can say where what it needs ends, and ask for something without waiting for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_reader_fetches_no_more_than_it_says() {
    // In order from the start, but for what is read, and the end, which players want early.
    let p = pair(Version::V1, RATE / 2, |a| a.streams = vec![(1, 0)]).await;
    assert_eq!(p.film, 1);
    let film = &p.fx.film;
    let header = p.leech.read_file(p.film);
    let from = 128 * PIECE + 10;
    let got = header.read_until(from as u64, 100, 0).await.unwrap();
    assert!(got == film[from..from + 100]);
    let later = p.leech.read_file(p.film);
    let (start, end) = (200 * PIECE as u64, 204 * PIECE as u64);
    // Before anything asks for it: once prepared, it can be here in no time.
    assert_eq!(
        later.read_here(start, 100).await,
        Err(CantRead::Stopped),
        "it was waited for"
    );
    later.prepare(start, end).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let have = p.leech.have().await.unwrap();
    // The notes are two pieces, the second of which the film starts in.
    let first = |byte: usize| u32::try_from((p.fx.notes.len() + byte) / PIECE).unwrap();
    let prepared = first(200 * PIECE)..=first(204 * PIECE - 1);
    assert!(prepared.clone().all(|i| have.get(i)));
    let others = |from: usize, to: usize| {
        (first(from)..=first(to))
            .filter(|&i| have.get(i))
            .collect::<Vec<_>>()
    };
    assert_eq!(others(130 * PIECE, 199 * PIECE), [0; 0]);
    assert_eq!(others(205 * PIECE, 220 * PIECE), [0; 0]);
    assert_eq!(
        later.prepare(FILM as u64, u64::MAX).await,
        Err(CantRead::OutOfRange)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_torrent_serves_what_it_has() {
    let p = pair(Version::V1, RATE, |_| {}).await;
    let reader = p.leech.read_file(p.film);
    reader.read(0, 1000).await.unwrap();
    p.leech.pause().await;
    assert!(reader.read(0, 1000).await.unwrap() == p.fx.film[..1000]);
    let end = (FILM - 1000) as u64;
    assert_eq!(reader.read(end, 1000).await, Err(CantRead::Stopped));
    // One that fetches nothing gets what is here, on a running torrent too.
    p.leech.resume().await;
    assert!(reader.read_here(0, 1000).await.unwrap() == p.fx.film[..1000]);
    let middle = (100 * PIECE) as u64;
    assert_eq!(reader.read_here(middle, 1000).await, Err(CantRead::Stopped));
    p.leech.pause().await;
    assert_eq!(reader.read(end, 1001).await, Err(CantRead::OutOfRange));
    assert_eq!(reader.read(u64::MAX, 1000).await, Err(CantRead::OutOfRange));
    // Stopping answers one who waits already.
    p.leech.resume().await;
    let stop = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        p.leech.pause().await;
    };
    let started = Instant::now();
    let (answer, ()) = tokio::join!(reader.read(0, FILM), stop);
    assert_eq!(answer, Err(CantRead::Stopped));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reader_without_peers_gets_an_answer() {
    let impatient = SessionConfig {
        reader_patience: Duration::from_secs(2),
        ..config()
    };
    let p = pair_with(impatient, Version::V1, RATE, |a| a.peers.clear()).await;
    let reader = p.leech.read_file(p.film);
    let started = Instant::now();
    assert_eq!(reader.read(0, 1000).await, Err(CantRead::NoPeers));
    assert!(started.elapsed() >= Duration::from_secs(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skipped_file_is_not_waited_for() {
    // All but the notes, which come first; a v2 torrent has padding between its files.
    let p = pair(Version::V2, RATE, |a| {
        a.file_priorities = Some(vec![4, 0, 0]);
    })
    .await;
    assert_eq!(
        p.leech.read_file(p.film).read(0, 1000).await,
        Err(CantRead::Skipped)
    );
    let notes = p.leech.read_file(0).read(0, 1000).await.unwrap();
    assert!(notes == p.fx.notes[..1000]);
    assert_eq!(
        p.leech.read_file(99).read(0, 1).await,
        Err(CantRead::OutOfRange)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_file_is_still_read() {
    let p = pair(Version::V1, 0, |_| {}).await;
    let reader = p.leech.read_file(p.film);
    reader.read(0, 1000).await.unwrap();
    p.leech.wait_finished().await;
    let old = p.leech.file_paths()[p.film].clone().unwrap();
    let new = old.with_file_name("renamed.bin");
    p.leech.relocate_file(p.film, new.clone()).await.unwrap();
    assert!(new.exists());
    let end = FILM - 1000;
    assert!(reader.read(end as u64, 1000).await.unwrap() == p.fx.film[end..]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_torrent_is_gone() {
    let p = pair(Version::V1, RATE, |a| a.peers.clear()).await;
    let reader = p.leech.read_file(p.film);
    let remove = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        p.leech.shutdown().await;
    };
    let (answer, ()) = tokio::join!(reader.read(0, 1000), remove);
    assert_eq!(answer, Err(CantRead::Gone));
    assert_eq!(reader.read(0, 1000).await, Err(CantRead::Gone));
}
