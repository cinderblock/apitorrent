//! The read-only folder as other programs see it, mounted for real.
//!
//! It needs FUSE: `/dev/fuse`, and either `fusermount3` or root. So it runs only when asked to:
//!
//! ```sh
//! cargo test -p apitorrent-mount --test mount -- --ignored
//! ```
#![cfg(target_os = "linux")]

use std::io::{Cursor, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use apitorrent_core::{Core, CoreConfig, Key};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_mount::{Keeper, MountError, mount};
use apitorrent_types::read_only_folder::{
    ReadOnlyFolder, ReadOnlyFolderProblem, ReadOnlyFolderState, ReadOnlyFolderStatus,
};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest, TorrentState};
use base64::Engine as _;
use zip::write::SimpleFileOptions;

/// Bytes that don't get smaller, and differ all along.
fn data(len: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()[0]
    };
    (0..len).map(|_| next()).collect()
}

fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        out.start_file(*name, SimpleFileOptions::default()).unwrap();
        out.write_all(bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// Add the torrent `name`, whose files are here already.
async fn add(core: &Core, downloads: &Path, name: &str, files: &[(&str, &[u8])]) -> Key {
    let mut b = TorrentBuilder::new(name, Version::V1).piece_length(64 * 1024);
    for (path, bytes) in files {
        let at = downloads.join(name).join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
        let path: Vec<&str> = path.split('/').collect();
        b = b.file(FileSource::from_bytes(&path, bytes.to_vec()));
    }
    let data = base64::engine::general_purpose::STANDARD.encode(b.build().unwrap());
    let request = AddTorrentRequest::new(AddSource::TorrentFile { data });
    let id = core.add(DEFAULT_SPACE, request).await.unwrap();
    let key = Key::new(DEFAULT_SPACE, id);
    let until = tokio::time::Instant::now() + Duration::from_secs(30);
    while core.store().get(&key).unwrap().state != TorrentState::Seeding {
        assert!(tokio::time::Instant::now() < until, "not checked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    key
}

fn names(folder: &Path) -> Vec<String> {
    let all = std::fs::read_dir(folder).unwrap();
    let mut all: Vec<String> = all
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    all.sort();
    all
}

/// Programs' own calls block, and the folder is served by this runtime.
async fn like_a_program<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs FUSE"]
async fn other_programs_read_what_is_in_archives() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let core = Core::start(CoreConfig {
        data_dir: root.path().join("data"),
        download_dir: downloads.clone(),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    })
    .await
    .unwrap();
    let film = data(3_000_000);
    let archive = zipped(&[("film.mkv", &film), ("extras/cover.jpg", b"cover")]);
    let files: &[(&str, &[u8])] = &[("film.zip", &archive), ("Subs/en.srt", b"hello")];
    let key = add(&core, &downloads, "Show", files).await;

    let at = root.path().join("folder");
    let missing = mount(core.clone(), &at.join("deeper"), false).unwrap_err();
    assert!(matches!(missing, MountError::Folder(_)), "{missing}");
    std::fs::create_dir(&at).unwrap();
    std::fs::write(at.join("mine"), "").unwrap();
    let full = mount(core.clone(), &at, false).unwrap_err();
    assert!(matches!(full, MountError::NotEmpty), "{full}");
    std::fs::remove_file(at.join("mine")).unwrap();

    let mounted = mount(core.clone(), &at, false).unwrap();
    let slug = core.space(DEFAULT_SPACE).unwrap().slug;
    let show: PathBuf = at.join(&slug).join("Show");
    let (top, expected) = (at.clone(), film.clone());
    let seen = show.clone();
    like_a_program(move || {
        assert_eq!(names(&top), [slug]);
        assert_eq!(names(seen.parent().unwrap()), ["Show"]);
        assert_eq!(names(&seen), ["Subs", "film"]);
        assert_eq!(names(&seen.join("film")), ["extras", "film.mkv"]);
        let read = |path: &str| std::fs::read(seen.join(path)).unwrap();
        assert_eq!(read("Subs/en.srt"), b"hello");
        assert_eq!(read("film/extras/cover.jpg"), b"cover");
        assert!(read("film/film.mkv") == expected);

        // Here and there, as a player does.
        let mut f = std::fs::File::open(seen.join("film/film.mkv")).unwrap();
        assert_eq!(f.metadata().unwrap().len(), 3_000_000);
        for from in [2_900_000_usize, 10, 1_500_000, 1_400_000] {
            let mut some = [0; 5000];
            f.seek(SeekFrom::Start(from as u64)).unwrap();
            f.read_exact(&mut some).unwrap();
            assert!(some[..] == expected[from..from + 5000], "from {from}");
        }

        // The archive isn't there itself, and nothing can be changed.
        let none = std::fs::metadata(seen.join("film.zip")).unwrap_err();
        assert_eq!(none.kind(), ErrorKind::NotFound);
        for changed in [
            std::fs::write(seen.join("film/film.mkv"), "x"),
            std::fs::write(seen.join("new"), "x"),
            std::fs::remove_file(seen.join("Subs/en.srt")),
            std::fs::create_dir(seen.join("new")),
        ] {
            let why = changed.unwrap_err().kind();
            assert!(
                matches!(
                    why,
                    ErrorKind::ReadOnlyFilesystem | ErrorKind::PermissionDenied
                ),
                "{why:?}"
            );
        }
    })
    .await;

    // Another one with the same name, and then without the first.
    add(&core, &downloads, "Show", &[("b.txt", b"b")]).await;
    let space = show.parent().unwrap().to_owned();
    let until = tokio::time::Instant::now() + Duration::from_secs(30);
    let both = loop {
        let space = space.clone();
        let there = like_a_program(move || names(&space)).await;
        if there.len() == 2 {
            break there;
        }
        assert!(tokio::time::Instant::now() < until, "{there:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(both[0], "Show");
    assert!(both[1].starts_with("Show ["), "{both:?}");
    core.remove(&key, false).await.unwrap();
    loop {
        let film = show.join("film/film.mkv");
        let gone = like_a_program(move || std::fs::read(film)).await;
        if gone.is_err_and(|e| e.kind() == ErrorKind::NotFound) {
            break;
        }
        assert!(tokio::time::Instant::now() < until, "still there");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    like_a_program(move || drop(mounted)).await;
    assert_eq!(names(&at), [""; 0]);
    core.shutdown().await.unwrap();
}

/// Turn the folder on or off, and wait until that is done.
async fn turn(core: &Core, folder: ReadOnlyFolder) -> ReadOnlyFolderStatus {
    let mut settings = core.settings();
    settings.read_only_folder = folder;
    core.set_settings(settings).await.unwrap();
    settled(core).await
}

async fn settled(core: &Core) -> ReadOnlyFolderStatus {
    let until = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let status = core.read_only_folder_status();
        if status.state != ReadOnlyFolderState::Changing {
            return status;
        }
        assert!(tokio::time::Instant::now() < until, "still changing");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs FUSE"]
async fn the_setting_turns_the_folder_on_and_off() {
    let root = tempfile::tempdir().unwrap();
    let downloads = root.path().join("downloads");
    let core = Core::start(CoreConfig {
        data_dir: root.path().join("data"),
        download_dir: downloads.clone(),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    })
    .await
    .unwrap();
    add(&core, &downloads, "Show", &[("a.txt", b"a")]).await;
    let slug = core.space(DEFAULT_SPACE).unwrap().slug;
    let to = |path: &Path| ReadOnlyFolder {
        enabled: true,
        path: path.to_str().unwrap().to_owned(),
        everyone: false,
    };
    let at = root.path().join("folder");

    // Nobody is there to show it.
    let mut settings = core.settings();
    settings.read_only_folder = to(&at);
    core.set_settings(settings).await.unwrap_err();

    let keeper = Keeper::start(core.clone());
    assert_eq!(settled(&core).await.state, ReadOnlyFolderState::Off);

    // Not where torrents download to, nor around it.
    for wrong in [&downloads.join("folder"), root.path()] {
        let mut settings = core.settings();
        settings.read_only_folder = to(wrong);
        core.set_settings(settings).await.unwrap_err();
    }

    // In the way, and out of it: another change of the setting has it looked at at once.
    std::fs::create_dir(&at).unwrap();
    std::fs::write(at.join("mine"), "").unwrap();
    let status = turn(&core, to(&at)).await;
    assert_eq!(status.state, ReadOnlyFolderState::Failed);
    assert_eq!(status.problem, Some(ReadOnlyFolderProblem::NotEmpty));
    assert!(status.error.is_some());
    turn(&core, ReadOnlyFolder::default()).await;
    std::fs::remove_file(at.join("mine")).unwrap();

    let status = turn(&core, to(&at)).await;
    assert_eq!(status.state, ReadOnlyFolderState::On, "{status:?}");
    let top = at.clone();
    assert_eq!(like_a_program(move || names(&top)).await, [slug.as_str()]);

    // Somewhere else, which is made, while a program has a file open in the first.
    let file = at.join(&slug).join("Show/a.txt");
    let open = like_a_program(move || std::fs::File::open(file).unwrap()).await;
    let other = root.path().join("other");
    let status = turn(&core, to(&other)).await;
    assert_eq!(status.state, ReadOnlyFolderState::On, "{status:?}");
    let (first, second) = (at.clone(), other.clone());
    like_a_program(move || {
        assert_eq!(names(&first), [""; 0]);
        assert_eq!(names(&second), [slug]);
        drop(open);
    })
    .await;

    let status = turn(&core, ReadOnlyFolder::default()).await;
    assert_eq!(status.state, ReadOnlyFolderState::Off);
    assert_eq!(names(&other), [""; 0]);

    // Stopping unmounts it too.
    turn(&core, to(&other)).await;
    keeper.stop().await;
    assert_eq!(names(&other), [""; 0]);
    core.shutdown().await.unwrap();
}
