//! What torrents hold in memory once nothing uses them.

use std::path::Path;
use std::time::{Duration, Instant};

use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest};
use base64::Engine as _;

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

/// Wait until the torrents' metadata takes less than `bytes`.
async fn metadata_below(core: &Core, bytes: u64) {
    let started = Instant::now();
    loop {
        let usage = core
            .memory_usage(DEFAULT_SPACE, &[DEFAULT_SPACE], &[])
            .await;
        let held: u64 = usage.spaces.iter().map(|s| s.metadata).sum();
        if held > 0 && held < bytes {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the metadata still takes {held} bytes"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A torrent's piece hashes are most of its metadata. An idle one leaves them in the
/// database, once added and after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_torrent_leaves_its_piece_hashes_on_disk() {
    const PIECES: usize = 2000;
    let root = tempfile::tempdir().unwrap();
    let bytes = TorrentBuilder::new("a.bin", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], vec![3; PIECES * 16 * 1024]))
        .build()
        .unwrap();
    let hashes = PIECES as u64 * 20;
    assert!(bytes.len() as u64 > hashes);

    let core = Core::start(config(root.path())).await.unwrap();
    let request = AddTorrentRequest {
        paused: true,
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(&bytes),
        })
    };
    core.add(DEFAULT_SPACE, request).await.unwrap();
    metadata_below(&core, hashes / 4).await;
    core.shutdown().await.unwrap();

    let core = Core::start(config(root.path())).await.unwrap();
    metadata_below(&core, hashes / 4).await;
    core.shutdown().await.unwrap();
}
