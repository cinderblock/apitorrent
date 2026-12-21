//! The `.torrent` files of torrents that are here.

use std::io::Read as _;

use base64::Engine as _;

use apitorrent_core::{Core, CoreConfig, CoreError, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_types::spaces::{CreateSpaceRequest, DEFAULT_SPACE, SpaceId, SpaceSettings};
use apitorrent_types::{AddSource, AddTorrentRequest};

const OURS: &str = "https://tracker.invalid/ours-secret/announce";
const THEIRS: &str = "https://tracker.invalid/theirs-secret/announce";

/// A `.torrent` named `name`; `piece` tells torrents of the same name apart.
fn torrent(name: &str, tracker: &str, piece: u64) -> Vec<u8> {
    let bytes = TorrentBuilder::new(name, Version::Hybrid)
        .piece_length(piece * 1024)
        .file(FileSource::from_bytes(&["a"], vec![7; 50_000]))
        .file(FileSource::from_bytes(&["b"], vec![8; 5_000]))
        .build()
        .unwrap();
    apitorrent_core::import::with_trackers(&bytes, &[vec![tracker.to_owned()]]).unwrap()
}

async fn add(core: &Core, space: SpaceId, bytes: &[u8]) -> Key {
    let mut req = AddTorrentRequest::new(AddSource::TorrentFile {
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
    });
    req.paused = true;
    Key::new(space, core.add(space, req).await.unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_space_gets_its_own_file() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(CoreConfig {
        data_dir: root.path().join("data"),
        download_dir: root.path().join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    })
    .await
    .unwrap();
    let other = core
        .create_space(CreateSpaceRequest {
            slug: "other".into(),
            name: "Other".into(),
            description: String::new(),
            settings: SpaceSettings::default(),
        })
        .await
        .unwrap()
        .id;

    // The same torrent, from two people's accounts at one tracker.
    let (ours, theirs) = (torrent("Show", OURS, 16), torrent("Show", THEIRS, 16));
    let mine = add(&core, DEFAULT_SPACE, &ours).await;
    let his = add(&core, other, &theirs).await;
    assert_eq!(mine.id, his.id);
    // Byte for byte what was added.
    let (name, bytes) = core.export_torrent(&mine).await.unwrap();
    assert_eq!((&*name, &bytes), ("Show", &ours));
    assert_eq!(core.export_torrent(&his).await.unwrap().1, theirs);

    // With the trackers it has now, and the same info-hash.
    let tiers = vec![vec!["udp://new.invalid:6969/announce".to_owned()]];
    core.set_trackers(&mine, tiers.clone()).await.unwrap();
    let (_, bytes) = core.export_torrent(&mine).await.unwrap();
    let (now, before) = (
        Torrent::from_bytes(&bytes).unwrap(),
        Torrent::from_bytes(&ours).unwrap(),
    );
    assert_eq!(now.trackers, tiers);
    assert_eq!(now.info_hashes(), before.info_hashes());
    assert!(!String::from_utf8_lossy(&bytes).contains("secret"));

    // Several, two of them with one name, and one named twice.
    let twin = add(&core, DEFAULT_SPACE, &torrent("show", OURS, 32)).await;
    let zip = core
        .export_torrents(&[mine.clone(), twin.clone(), mine.clone()])
        .await
        .unwrap();
    let mut zip = zip::ZipArchive::new(zip).unwrap();
    let second = format!("{} show.torrent", &twin.id[..8]);
    let mut names = Vec::new();
    for i in 0..zip.len() {
        names.push(zip.by_index(i).unwrap().name().unwrap().into_owned());
    }
    assert_eq!(names, ["Show.torrent", &*second]);
    let mut read = Vec::new();
    zip.by_index(0).unwrap().read_to_end(&mut read).unwrap();
    assert_eq!(read, bytes);

    // A magnet link without its metadata has none, alone or among others.
    let mut req = AddTorrentRequest::new(AddSource::Magnet {
        uri: format!("magnet:?xt=urn:btih:{}&dn=Nowhere", "c".repeat(40)),
    });
    req.paused = true;
    let magnet = Key::new(DEFAULT_SPACE, core.add(DEFAULT_SPACE, req).await.unwrap());
    let alone = core.export_torrent(&magnet).await.unwrap_err();
    let among = core
        .export_torrents(&[mine.clone(), magnet])
        .await
        .unwrap_err();
    for e in [alone, among] {
        assert!(matches!(e, CoreError::InvalidRequest(_)), "{e:?}");
        assert!(e.to_string().contains("metadata"), "{e}");
    }
    let missing = Key::new(other, twin.id);
    let e = core.export_torrents(&[mine, missing]).await.unwrap_err();
    assert!(matches!(e, CoreError::NotFound), "{e:?}");
    assert!(core.export_torrents(&[]).await.is_err());
    core.shutdown().await.unwrap();
}
