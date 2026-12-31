//! Moving completed files by a default (the server's, a space's or a label's): it moves what
//! completes from then on, and nothing that was complete before.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::{AddTorrent, Session, SessionConfig, TorrentHandle};
use apitorrent_metainfo::{FileSource, Torrent, TorrentBuilder, Version};
use apitorrent_types::bulk::BulkEdit;
use apitorrent_types::files::{MoveCompleted, MoveWhen};
use apitorrent_types::spaces::{
    CreateSpaceRequest, DEFAULT_SPACE, SpaceId, SpaceSettings, UpdateSpaceRequest,
};
use apitorrent_types::{AddSource, AddTorrentRequest, GroupSettings};
use base64::Engine as _;

/// How long nothing may happen before "it stays" is believed.
const QUIET: Duration = Duration::from_millis(700);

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

fn to(dir: &Path) -> MoveCompleted {
    MoveCompleted {
        enabled: true,
        to: dir.to_string_lossy().into_owned(),
        when: MoveWhen::WholeTorrent,
        ..MoveCompleted::default()
    }
}

/// A tracker that hands out one peer (an IPv4 address) to everyone.
async fn tracker_with_peer(peer: std::net::SocketAddr) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let std::net::SocketAddr::V4(v4) = peer else {
        panic!("IPv4 only")
    };
    let mut body = b"d8:intervali60e5:peers6:".to_vec();
    body.extend_from_slice(&v4.ip().octets());
    body.extend_from_slice(&v4.port().to_be_bytes());
    body.push(b'e');
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            });
        }
    });
    format!("http://{addr}/announce")
}

/// Someone else who has every torrent made here.
struct Seeder {
    session: Session,
    tracker: String,
    dir: tempfile::TempDir,
    seeding: Vec<TorrentHandle>,
}

impl Seeder {
    async fn new() -> Self {
        let session = Session::start(SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        })
        .await
        .unwrap();
        let tracker = tracker_with_peer(session.listen_addr()).await;
        Self {
            session,
            tracker,
            dir: tempfile::tempdir().unwrap(),
            seeding: Vec::new(),
        }
    }

    /// A torrent of one file, `<name>/<name>.bin`, that it seeds.
    async fn torrent(&mut self, name: &str) -> Vec<u8> {
        let seed = name.bytes().fold(0usize, |a, b| a + usize::from(b));
        let data: Vec<u8> = (0..60_000)
            .map(|i| u8::try_from((i * 7 + seed) % 251).unwrap())
            .collect();
        let file = format!("{name}.bin");
        let bytes = TorrentBuilder::new(name, Version::V1)
            .piece_length(16 * 1024)
            .file(FileSource::from_bytes(&[file.as_str()], data.clone()))
            .tracker_tier(vec![self.tracker.clone()])
            .build()
            .unwrap();
        let dir = self.dir.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), &data).unwrap();
        let handle = self
            .session
            .add_torrent(AddTorrent::new(
                Arc::new(Torrent::from_bytes(&bytes).unwrap()),
                self.dir.path().to_path_buf(),
            ))
            .unwrap();
        handle.wait_finished().await;
        self.seeding.push(handle);
        bytes
    }

    async fn stop(self) {
        for handle in self.seeding {
            handle.shutdown().await;
        }
    }
}

async fn add(core: &Core, space: SpaceId, bytes: &[u8], label: Option<&str>) -> Key {
    let id = core
        .add(
            space,
            AddTorrentRequest {
                label: label.map(str::to_owned),
                ..AddTorrentRequest::new(AddSource::TorrentFile {
                    data: base64::engine::general_purpose::STANDARD.encode(bytes),
                })
            },
        )
        .await
        .unwrap();
    Key::new(space, id)
}

async fn until(what: &str, ok: impl AsyncFn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !ok().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn moved(core: &Core, key: &Key) -> Option<PathBuf> {
    let d = core.detail(key).await.unwrap();
    d.files[0].moved_to.as_deref().map(PathBuf::from)
}

async fn complete(core: &Core, key: &Key) {
    until("its completion", async || {
        core.store()
            .get(key)
            .is_some_and(|s| s.completed_at.is_some())
    })
    .await;
}

/// Wait until its file is in `dir`.
async fn moves_to(core: &Core, key: &Key, dir: &Path, name: &str) {
    let to = dir.join(name).join(format!("{name}.bin"));
    until(&format!("the move to {}", to.display()), async || {
        moved(core, key).await.as_deref() == Some(&to)
    })
    .await;
    assert!(to.exists());
}

async fn set_space_move(core: &Core, space: SpaceId, m: Option<MoveCompleted>) {
    let s = core.space(space).unwrap();
    core.update_space(
        space,
        UpdateSpaceRequest {
            name: s.name,
            description: s.description,
            settings: SpaceSettings {
                move_completed: m,
                ..s.settings
            },
        },
    )
    .await
    .unwrap();
}

async fn move_finished(core: &Core, key: &Key) -> Result<(), String> {
    let report = core
        .bulk_edit(
            key.space,
            BulkEdit {
                ids: vec![key.id.clone()],
                move_finished: true,
                ..BulkEdit::default()
            },
        )
        .await;
    if let Some(f) = report.failed.first() {
        return Err(f.message.to_string());
    }
    assert_eq!(report.updated, std::slice::from_ref(&key.id));
    Ok(())
}

/// Each space sends what completes in it to its own folder. A setting that is turned on or
/// changed leaves what is complete alone, unless someone asks for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_space_moves_what_completes_from_then_on() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let dir = |name: &str| root.path().join(name);
    let mut seeder = Seeder::new().await;
    let core = Core::start(cfg.clone()).await.unwrap();
    let mut spaces = Vec::new();
    for slug in ["films", "music"] {
        let space = core
            .create_space(CreateSpaceRequest {
                slug: slug.into(),
                name: slug.into(),
                description: String::new(),
                settings: SpaceSettings::default(),
            })
            .await
            .unwrap();
        spaces.push(space.id);
    }
    let (films, music) = (spaces[0], spaces[1]);

    // No setting moves it, so it stays when one is turned on.
    let early = add(&core, films, &seeder.torrent("early").await, None).await;
    complete(&core, &early).await;
    set_space_move(&core, films, Some(to(&dir("films done")))).await;
    set_space_move(&core, music, Some(to(&dir("music done")))).await;

    let film = add(&core, films, &seeder.torrent("film").await, None).await;
    let song = add(&core, music, &seeder.torrent("song").await, None).await;
    let other = add(&core, DEFAULT_SPACE, &seeder.torrent("other").await, None).await;
    moves_to(&core, &film, &dir("films done"), "film").await;
    moves_to(&core, &song, &dir("music done"), "song").await;
    complete(&core, &other).await;
    let d = core.detail(&film).await.unwrap();
    assert_eq!(d.move_completed, None);
    assert_eq!(d.effective_move_completed, to(&dir("films done")));

    // Another folder is for what completes next, also after a restart.
    set_space_move(&core, films, Some(to(&dir("films later")))).await;
    let next = add(&core, films, &seeder.torrent("next").await, None).await;
    moves_to(&core, &next, &dir("films later"), "next").await;
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg).await.unwrap();
    tokio::time::sleep(QUIET).await;
    assert_eq!(moved(&core, &early).await, None);
    assert_eq!(moved(&core, &other).await, None);
    moves_to(&core, &film, &dir("films done"), "film").await;

    // Asked for, they move.
    assert_eq!(
        move_finished(&core, &other).await,
        Err("no folder is set for its completed files".to_owned())
    );
    until("the torrents to be checked", async || {
        move_finished(&core, &early).await.is_ok()
    })
    .await;
    moves_to(&core, &early, &dir("films later"), "early").await;
    assert_eq!(moved(&core, &film).await.map(|p| p.exists()), Some(true));
    core.shutdown().await.unwrap();
    seeder.stop().await;
}

/// The same for a label's setting and the server's, and for files someone moved after they
/// completed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_torrents_stay_when_a_default_changes() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let dir = |name: &str| root.path().join(name);
    let mut seeder = Seeder::new().await;
    let core = Core::start(cfg.clone()).await.unwrap();
    let done = add(&core, DEFAULT_SPACE, &seeder.torrent("done").await, None).await;
    let sorted = add(&core, DEFAULT_SPACE, &seeder.torrent("sorted").await, None).await;
    complete(&core, &done).await;
    complete(&core, &sorted).await;
    let by_hand = dir("by hand");
    core.move_storage(&sorted, &by_hand.to_string_lossy())
        .await
        .unwrap();
    let sorted_file = by_hand.join("sorted").join("sorted.bin");
    until("the move by hand", async || sorted_file.exists()).await;

    let mut s = core.settings();
    s.move_completed = to(&dir("server"));
    s.groups.push(GroupSettings {
        name: "shows".into(),
        labels: vec!["shows".into()],
        download_rate: 0,
        upload_rate: 0,
        max_connections: 0,
        seed_limits: None,
        file_order: None,
        move_completed: Some(to(&dir("shows"))),
        unpack: None,
    });
    core.set_settings(s).await.unwrap();
    // A label given to a finished torrent brings its setting for what completes later.
    core.set_label(&done, Some("shows".into())).await.unwrap();
    let show = add(
        &core,
        DEFAULT_SPACE,
        &seeder.torrent("show").await,
        Some("shows"),
    )
    .await;
    let plain = add(&core, DEFAULT_SPACE, &seeder.torrent("plain").await, None).await;
    moves_to(&core, &show, &dir("shows"), "show").await;
    moves_to(&core, &plain, &dir("server"), "plain").await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(moved(&core, &done).await, None);
    assert_eq!(moved(&core, &sorted).await, None);
    assert!(sorted_file.exists());

    // Its own setting is a choice about this torrent, made now.
    core.set_move_completed(&done, Some(to(&dir("own"))))
        .await
        .unwrap();
    moves_to(&core, &done, &dir("own"), "done").await;
    core.shutdown().await.unwrap();
    seeder.stop().await;
}

/// A move that couldn't be done when the torrent completed is due until it is, but not once
/// someone has moved the torrent themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_failed_is_tried_again() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let mut seeder = Seeder::new().await;
    let core = Core::start(cfg.clone()).await.unwrap();
    // A file is in the way of the folder.
    let blocked = root.path().join("blocked");
    std::fs::write(&blocked, b"in the way").unwrap();
    let target = blocked.join("done");
    set_space_move(&core, DEFAULT_SPACE, Some(to(&target))).await;
    let stuck = add(&core, DEFAULT_SPACE, &seeder.torrent("stuck").await, None).await;
    let taken = add(&core, DEFAULT_SPACE, &seeder.torrent("taken").await, None).await;
    for key in [&stuck, &taken] {
        complete(&core, key).await;
        until("the failure", async || {
            core.detail(key).await.unwrap().files[0]
                .move_error
                .is_some()
        })
        .await;
    }
    let by_hand = root.path().join("by hand");
    core.move_storage(&taken, &by_hand.to_string_lossy())
        .await
        .unwrap();
    let taken_file = by_hand.join("taken").join("taken.bin");
    until("the move by hand", async || {
        core.store()
            .get(&taken)
            .is_some_and(|s| Path::new(&s.save_path) == by_hand)
    })
    .await;
    core.shutdown().await.unwrap();
    drop(core);

    std::fs::remove_file(&blocked).unwrap();
    let core = Core::start(cfg).await.unwrap();
    moves_to(&core, &stuck, &target, "stuck").await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(moved(&core, &taken).await, None);
    assert!(taken_file.exists());
    core.shutdown().await.unwrap();
    seeder.stop().await;
}

/// Files that were all there when a torrent was added didn't complete here, so a default
/// leaves them. Its own setting moves them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_that_were_there_already_stay() {
    let root = tempfile::tempdir().unwrap();
    let cfg = config(root.path());
    let done = root.path().join("done");
    let mut seeder = Seeder::new().await;
    let core = Core::start(cfg.clone()).await.unwrap();
    set_space_move(&core, DEFAULT_SPACE, Some(to(&done))).await;
    let bytes = seeder.torrent("here").await;
    let file = cfg.download_dir.join("here").join("here.bin");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::copy(seeder.dir.path().join("here").join("here.bin"), &file).unwrap();
    let here = add(&core, DEFAULT_SPACE, &bytes, None).await;
    complete(&core, &here).await;
    core.shutdown().await.unwrap();
    drop(core);
    let core = Core::start(cfg).await.unwrap();
    complete(&core, &here).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(moved(&core, &here).await, None);
    assert!(file.exists());
    core.set_move_completed(&here, Some(to(&done)))
        .await
        .unwrap();
    moves_to(&core, &here, &done, "here").await;
    core.shutdown().await.unwrap();
    seeder.stop().await;
}

/// A space's destination has to be a full path inside its storage roots.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spaces_folder_is_inside_its_storage_roots() {
    let root = tempfile::tempdir().unwrap();
    let core = Core::start(config(root.path())).await.unwrap();
    let request = |m: MoveCompleted| CreateSpaceRequest {
        slug: "films".into(),
        name: "Films".into(),
        description: String::new(),
        settings: SpaceSettings {
            storage_roots: vec![root.path().join("films").to_string_lossy().into_owned()],
            move_completed: Some(m),
            ..SpaceSettings::default()
        },
    };
    for bad in [Path::new("done"), &root.path().join("elsewhere")] {
        assert!(core.create_space(request(to(bad))).await.is_err());
    }
    core.create_space(request(to(&root.path().join("films").join("done"))))
        .await
        .unwrap();
    core.shutdown().await.unwrap();
}
