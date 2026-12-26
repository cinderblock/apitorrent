//! Adding many torrents: a library of same-length files costs about what one of distinct
//! lengths does.

use std::path::Path;
use std::time::{Duration, Instant};

use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest};
use base64::Engine as _;

const N: u32 = 1000;
/// The last adds are timed, in batches.
const TIMED: u32 = 200;
const BATCH: usize = 20;
/// What a same-length batch may take beyond three distinct-length ones. Ruling out candidates
/// reads every torrent's metadata, which took up to 70 ms beyond that on a busy machine;
/// asking every candidate for its state takes over 600 ms.
const ALLOWED: Duration = Duration::from_millis(150);

fn config(root: &Path) -> CoreConfig {
    CoreConfig {
        data_dir: root.join("data"),
        download_dir: root.join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    }
}

/// Torrent `i`: one file of `length` bytes whose pieces differ from every other torrent's.
fn torrent(i: u32, length: u32) -> Vec<u8> {
    let mut data: Vec<u8> = (0..length)
        .map(|b| u8::try_from(b.wrapping_mul(7).wrapping_add(i) % 251).unwrap())
        .collect();
    for piece in data.chunks_mut(16 * 1024) {
        let n = piece.len().min(4);
        piece[..n].copy_from_slice(&i.to_le_bytes()[..n]);
    }
    let name = format!("t{i:05}.bin");
    TorrentBuilder::new(&name, Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[name.as_str()], data))
        .build()
        .unwrap()
}

/// Add `torrents`, paused so checks don't add noise, and say how long it took.
async fn add_all(core: &Core, torrents: &[Vec<u8>]) -> Duration {
    let started = Instant::now();
    for bytes in torrents {
        let req = AddTorrentRequest {
            paused: true,
            ..AddTorrentRequest::new(AddSource::TorrentFile {
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            })
        };
        core.add(DEFAULT_SPACE, req).await.unwrap();
    }
    started.elapsed()
}

/// Every torrent with a file of a wanted length is a candidate for content-library reuse.
/// Asking each one's actor for its state made the n-th add cost n round trips when all
/// files had one length (adding 10,000 took over 3 minutes). Candidates whose piece hashes
/// can't match are now ruled out first, so the same-length library adds about as fast as
/// one whose lengths all differ (which never had candidates).
///
/// The two libraries take turns, and each one's fastest batch counts: other work on the
/// machine slows some batches of either, while a slow add path slows every batch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn same_length_torrents_add_as_fast_as_distinct_ones() {
    let same: Vec<Vec<u8>> = (0..N).map(|i| torrent(i, 64 * 1024)).collect();
    let distinct: Vec<Vec<u8>> = (0..N).map(|i| torrent(i, 64 * 1024 + i + 1)).collect();
    let (same_root, distinct_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let same_core = Core::start(config(same_root.path())).await.unwrap();
    let distinct_core = Core::start(config(distinct_root.path())).await.unwrap();

    let (same_first, same_timed) = same.split_at((N - TIMED) as usize);
    let (distinct_first, distinct_timed) = distinct.split_at((N - TIMED) as usize);
    add_all(&same_core, same_first).await;
    add_all(&distinct_core, distinct_first).await;

    let (mut same_best, mut distinct_best) = (Duration::MAX, Duration::MAX);
    for (same, distinct) in same_timed.chunks(BATCH).zip(distinct_timed.chunks(BATCH)) {
        same_best = same_best.min(add_all(&same_core, same).await);
        distinct_best = distinct_best.min(add_all(&distinct_core, distinct).await);
    }
    same_core.shutdown().await.unwrap();
    distinct_core.shutdown().await.unwrap();

    eprintln!(
        "fastest {BATCH} adds: same length {same_best:?}, distinct lengths {distinct_best:?}"
    );
    assert!(
        same_best < distinct_best * 3 + ALLOWED,
        "same length {same_best:?}, distinct lengths {distinct_best:?}"
    );
}
