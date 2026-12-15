//! Adding many torrents: a library of same-length files costs about what one of distinct
//! lengths does.

use std::path::Path;
use std::time::{Duration, Instant};

use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest, UnwantedPolicy};
use base64::Engine as _;

const N: u32 = 1000;
/// The last adds are timed.
const TIMED: u32 = 200;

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

/// Add `torrents` (paused, so checks don't add noise) and time the last [`TIMED`] adds.
async fn last_adds(torrents: &[Vec<u8>]) -> Duration {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let mut started = Instant::now();
    for (k, bytes) in torrents.iter().enumerate() {
        if k == (N - TIMED) as usize {
            started = Instant::now();
        }
        let req = AddTorrentRequest {
            source: AddSource::TorrentFile {
                data: base64::engine::general_purpose::STANDARD.encode(bytes),
            },
            save_path: None,
            paused: true,
            label: None,
            file_priorities: None,
            unwanted_policy: UnwantedPolicy::Hold,
        };
        core.add(DEFAULT_SPACE, req).await.unwrap();
    }
    let took = started.elapsed();
    core.shutdown().await.unwrap();
    took
}

/// Every torrent with a file of a wanted length is a candidate for content-library reuse.
/// Asking each one's actor for its state made the n-th add cost n round trips when all
/// files had one length (adding 10,000 took over 3 minutes). Candidates whose piece hashes
/// can't match are now ruled out first, so the same-length library adds about as fast as
/// one whose lengths all differ (which never had candidates).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn same_length_torrents_add_as_fast_as_distinct_ones() {
    let same: Vec<Vec<u8>> = (0..N).map(|i| torrent(i, 64 * 1024)).collect();
    let distinct: Vec<Vec<u8>> = (0..N).map(|i| torrent(i, 64 * 1024 + i + 1)).collect();
    let same = last_adds(&same).await;
    let distinct = last_adds(&distinct).await;
    eprintln!("last {TIMED} adds: same length {same:?}, distinct lengths {distinct:?}");
    assert!(
        same < distinct * 3 + Duration::from_millis(200),
        "same length {same:?}, distinct lengths {distinct:?}"
    );
}
