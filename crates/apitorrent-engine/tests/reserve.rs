//! Torrents that reserve their files' whole space before they download.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use apitorrent_engine::bitfield::Bitfield;
use apitorrent_engine::{
    AddTorrent, Session, SessionConfig, SpaceState, TorrentHandle, TorrentState, TorrentStats,
};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};

const PIECE: usize = 64 * 1024;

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
    files: Vec<(&'static str, Vec<u8>)>,
}

fn fixture(version: Version) -> Fixture {
    let files = vec![
        ("big.bin", data(3_000_000, 1)),
        ("dir/more.bin", data(1_000_000, 2)),
        ("tail.bin", data(70_000, 3)),
    ];
    let mut b = TorrentBuilder::new("pack", version).piece_length(PIECE as u64);
    for (path, bytes) in &files {
        let parts: Vec<&str> = path.split('/').collect();
        b = b.file(FileSource::from_bytes(&parts, bytes.clone()));
    }
    let torrent = Arc::new(Torrent::from_bytes(&b.build().unwrap()).unwrap());
    Fixture { torrent, files }
}

impl Fixture {
    fn at(root: &Path, file: &str) -> PathBuf {
        file.split('/').fold(root.join("pack"), |p, c| p.join(c))
    }

    fn write(&self, root: &Path) {
        for (path, bytes) in &self.files {
            let at = Self::at(root, path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, bytes).unwrap();
        }
    }

    fn assert_complete(&self, root: &Path) {
        for (path, bytes) in &self.files {
            assert!(
                std::fs::read(Self::at(root, path)).unwrap() == *bytes,
                "{path} differs"
            );
        }
    }

    /// Priorities that leave out the files named.
    fn without(&self, skip: &[&str]) -> Vec<u8> {
        self.torrent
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

    fn nothing(&self) -> Bitfield {
        Bitfield::new(u32::try_from(self.torrent.info.piece_count()).unwrap())
    }
}

async fn session(upload_rate: u64) -> Session {
    Session::start(SessionConfig {
        listen: vec!["127.0.0.1:0".parse().unwrap()],
        upload_rate,
        ..SessionConfig::default()
    })
    .await
    .unwrap()
}

/// Someone who has it all and gives `upload_rate` bytes a second (0: as many as fit).
async fn seeder(fx: &Fixture, dir: &Path, upload_rate: u64) -> (Session, TorrentHandle) {
    fx.write(dir);
    let s = session(upload_rate).await;
    let h = s
        .add_torrent(AddTorrent::new(fx.torrent.clone(), dir.to_path_buf()))
        .unwrap();
    h.wait_finished().await;
    (s, h)
}

async fn wait(h: &TorrentHandle, what: &str, ok: impl Fn(&TorrentStats) -> bool) -> TorrentStats {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let s = h.stats();
            if ok(&s) {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}: {:?}", h.stats()))
}

fn length(path: &Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.len())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_have_their_size_from_the_start() {
    tokio::join!(
        sizes_from_the_start(Version::V1),
        sizes_from_the_start(Version::V2),
        sizes_from_the_start(Version::Hybrid)
    );
}

async fn sizes_from_the_start(version: Version) {
    let fx = fixture(version);
    let (theirs, mine) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (seed, _have) = seeder(&fx, theirs.path(), 0).await;
    let s = session(0).await;
    // Nobody to download from yet.
    let h = s
        .add_torrent(AddTorrent {
            have: Some(fx.nothing()),
            reserve_space: true,
            file_priorities: Some(fx.without(&["tail.bin"])),
            ..AddTorrent::new(fx.torrent.clone(), mine.path().to_path_buf())
        })
        .unwrap();
    wait(&h, "the space", |s| s.space == SpaceState::Reserved).await;
    let at = |file| Fixture::at(mine.path(), file);
    assert_eq!(length(&at("big.bin")), Some(3_000_000));
    assert_eq!(length(&at("dir/more.bin")), Some(1_000_000));
    assert_eq!(length(&at("tail.bin")), None, "skipped");

    // Selected after all.
    h.set_file_priorities(fx.without(&[])).await;
    wait(&h, "the last file's space", |s| {
        s.space == SpaceState::Reserved && length(&at("tail.bin")) == Some(70_000)
    })
    .await;
    h.add_peers(vec![seed.listen_addr()]).await;
    let stats = tokio::time::timeout(Duration::from_secs(60), h.wait_finished())
        .await
        .unwrap_or_else(|_| panic!("{version:?} timed out: {:?}", h.stats()));
    assert_eq!(stats.space, SpaceState::None, "nothing left to say");
    fx.assert_complete(mine.path());
    // A check finds what is damaged, and only that downloads again.
    let mut damaged = fx.files[0].1.clone();
    damaged[PIECE + 1] ^= 1;
    std::fs::write(at("big.bin"), damaged).unwrap();
    h.recheck().await;
    let again = wait(&h, "the piece again", |s| {
        s.finished && s.downloaded > stats.downloaded
    })
    .await;
    assert!(again.downloaded <= stats.downloaded + 2 * PIECE as u64);
    fx.assert_complete(mine.path());
    assert!(h.shutdown().await.unwrap().is_full());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_waits_for_room_above_the_floor() {
    let fx = fixture(Version::V1);
    let (theirs, mine) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (seed, _have) = seeder(&fx, theirs.path(), 0).await;
    let s = session(0).await;
    s.set_min_free_space(1 << 60);
    let add = || AddTorrent {
        have: Some(fx.nothing()),
        reserve_space: true,
        peers: vec![seed.listen_addr().into()],
        ..AddTorrent::new(fx.torrent.clone(), mine.path().to_path_buf())
    };
    let h = s.add_torrent(add()).unwrap();
    wait(&h, "it to see that", |s| s.space == SpaceState::NoRoom).await;
    let stats = wait(&h, "a peer", |s| s.peers > 0).await;
    assert_eq!((stats.downloaded, stats.error), (0, None));
    assert!(!mine.path().join("pack").exists());
    // Paused, it still knows, and notices when there is room, which it leaves alone.
    h.pause().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.stats().space, SpaceState::NoRoom);
    s.set_min_free_space(1);
    wait(&h, "it to see that too", |s| s.space == SpaceState::None).await;
    assert!(!mine.path().join("pack").exists());
    s.set_min_free_space(1 << 60);
    h.resume().await;
    wait(&h, "none again", |s| s.space == SpaceState::NoRoom).await;
    s.set_min_free_space(1);
    tokio::time::timeout(Duration::from_secs(60), h.wait_finished())
        .await
        .expect("it goes on by itself");
    fx.assert_complete(mine.path());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paused_it_takes_nothing() {
    let fx = fixture(Version::V1);
    let mine = tempfile::tempdir().unwrap();
    let s = session(0).await;
    let h = s
        .add_torrent(AddTorrent {
            have: Some(fx.nothing()),
            reserve_space: true,
            paused: true,
            ..AddTorrent::new(fx.torrent.clone(), mine.path().to_path_buf())
        })
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(h.stats().space, SpaceState::None);
    assert!(!mine.path().join("pack").exists());
    h.resume().await;
    wait(&h, "the space", |s| s.space == SpaceState::Reserved).await;
    assert!(mine.path().join("pack").exists());
}

/// A plain file is where the torrent's folder should go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_error_stops_it_and_resuming_tries_again() {
    let fx = fixture(Version::V1);
    let mine = tempfile::tempdir().unwrap();
    let pack = mine.path().join("pack");
    std::fs::write(&pack, b"in the way").unwrap();
    let s = session(0).await;
    let h = s
        .add_torrent(AddTorrent {
            have: Some(fx.nothing()),
            reserve_space: true,
            ..AddTorrent::new(fx.torrent.clone(), mine.path().to_path_buf())
        })
        .unwrap();
    let stats = wait(&h, "the error", |s| s.state == TorrentState::Error).await;
    assert!(
        stats
            .error
            .unwrap()
            .to_string()
            .contains("could not reserve space")
    );
    assert_eq!(std::fs::read(&pack).unwrap(), b"in the way");
    std::fs::remove_file(&pack).unwrap();
    h.resume().await;
    wait(&h, "the space", |s| s.space == SpaceState::Reserved).await;
}

/// Deselecting deletes a file that has only its space, and keeps one that has data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deselected_files() {
    let fx = fixture(Version::V1);
    let (theirs, mine) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (seed, _have) = seeder(&fx, theirs.path(), 0).await;
    let held = mine.path().join("held");
    let s = session(0).await;
    let h = s
        .add_torrent(AddTorrent {
            have: Some(fx.nothing()),
            reserve_space: true,
            held_path: Some(held.clone()),
            parts_path: Some(mine.path().join("t.parts")),
            ..AddTorrent::new(fx.torrent.clone(), mine.path().to_path_buf())
        })
        .unwrap();
    wait(&h, "the space", |s| s.space == SpaceState::Reserved).await;
    let at = |file| Fixture::at(mine.path(), file);
    h.set_file_priorities(fx.without(&["more.bin"])).await;
    wait(&h, "it to go", |_| !at("dir/more.bin").exists()).await;
    assert!(!held.exists(), "it had nothing to keep");

    h.add_peers(vec![seed.listen_addr()]).await;
    wait(&h, "the others", |s| s.finished).await;
    h.set_file_priorities(fx.without(&["more.bin", "big.bin"]))
        .await;
    let kept = held.join("pack").join("big.bin");
    wait(&h, "the complete one to be held", |_| {
        std::fs::read(&kept).is_ok_and(|b| b == fx.files[0].1)
    })
    .await;
    h.set_file_priorities(fx.without(&[])).await;
    wait(&h, "all of it", |s| {
        s.finished && s.wanted_have == s.pieces_total
    })
    .await;
    wait(&h, "the held one to be back", |_| at("big.bin").exists()).await;
    fx.assert_complete(mine.path());
}

/// Stopped halfway, it goes on with what it has, even when some of the space is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopped_halfway() {
    let fx = fixture(Version::V1);
    let (theirs, mine) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (seed, _have) = seeder(&fx, theirs.path(), 1_500_000).await;
    let s = session(0).await;
    let add = |have| AddTorrent {
        have: Some(have),
        reserve_space: true,
        peers: vec![seed.listen_addr().into()],
        ..AddTorrent::new(fx.torrent.clone(), mine.path().to_path_buf())
    };
    let h = s.add_torrent(add(fx.nothing())).unwrap();
    wait(&h, "some of it", |s| s.pieces_have > 5).await;
    let have = h.shutdown().await.unwrap();
    assert!(have.count_ones() > 5 && !have.is_full());

    // As after a crash while it was reserving: the last file isn't there.
    let tail = Fixture::at(mine.path(), "tail.bin");
    let last = u32::try_from(fx.torrent.info.piece_count()).unwrap() - 1;
    if !have.get(last) && !have.get(last - 1) {
        std::fs::remove_file(&tail).unwrap();
    }
    let h = s.add_torrent(add(have.clone())).unwrap();
    let stats = wait(&h, "it to start", |s| s.state == TorrentState::Downloading).await;
    assert!(stats.pieces_have >= have.count_ones());
    tokio::time::timeout(Duration::from_secs(60), h.wait_finished())
        .await
        .expect("the rest");
    fx.assert_complete(mine.path());
}

/// Stopping doesn't leave a job behind that makes files again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_right_away() {
    let fx = fixture(Version::V1);
    for _ in 0..20 {
        let mine = tempfile::tempdir().unwrap();
        let s = session(0).await;
        let h = s
            .add_torrent(AddTorrent {
                have: Some(fx.nothing()),
                reserve_space: true,
                ..AddTorrent::new(fx.torrent.clone(), mine.path().to_path_buf())
            })
            .unwrap();
        h.shutdown().await;
        h.delete_data(Some(std::collections::HashSet::new()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!mine.path().join("pack").exists());
    }
}
