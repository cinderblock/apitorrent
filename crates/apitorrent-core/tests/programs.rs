//! Running a program when a torrent is added or finishes. The program is this test binary
//! itself, so it works the same everywhere: it runs [`the_program`], which writes down what
//! it was told.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use apitorrent_core::programs::{Program, Programs};
use apitorrent_core::{Core, CoreConfig};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest};
use base64::Engine as _;

/// A name that would do something in a shell, or as an option.
const NAME: &str = "--help; $(echo hi) `id` & %PATH% 'x'";

#[test]
#[ignore = "not a test: the program that `it_runs_for_new_and_finished_torrents` runs"]
fn the_program() {
    let Ok(event) = std::env::var("APITORRENT_EVENT") else {
        return;
    };
    let told: BTreeMap<String, String> = std::env::vars()
        .filter(|(k, _)| k.starts_with("APITORRENT_"))
        .collect();
    let dir = Path::new(&told["APITORRENT_TORRENT_SAVE_PATH"]).with_file_name("ran");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{event}-{}", std::process::id()));
    let whole = file.with_extension("json");
    std::fs::write(&file, serde_json::to_vec(&told).unwrap()).unwrap();
    std::fs::rename(&file, whole).unwrap();
}

async fn start(root: &Path) -> Core {
    let core = Core::start(CoreConfig {
        data_dir: root.join("data"),
        download_dir: root.join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    })
    .await
    .unwrap();
    let me = std::env::current_exe().unwrap();
    let program: Program = serde_json::json!([me, "--ignored", "--exact", "the_program"])
        .to_string()
        .parse()
        .unwrap();
    core.run_programs(Programs {
        on_added: Some(program.clone()),
        on_finished: Some(program),
    });
    core
}

/// Add a torrent whose data is already in place, so that its check finishes it.
async fn add(core: &Core, root: &Path, name: &str) -> String {
    let data = name.repeat(5000).into_bytes();
    std::fs::write(root.join("downloads").join(name), &data).unwrap();
    let torrent = TorrentBuilder::new(name, Version::Hybrid)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], data))
        .build()
        .unwrap();
    let req = AddTorrentRequest {
        label: Some("tv".into()),
        tags: vec!["new".into(), "hd".into()],
        ..AddTorrentRequest::new(AddSource::TorrentFile {
            data: base64::engine::general_purpose::STANDARD.encode(torrent),
        })
    };
    core.add(DEFAULT_SPACE, req).await.unwrap()
}

/// What the program was told each time, once it ran `times` times: by event and id.
async fn runs(root: &Path, times: usize) -> Vec<BTreeMap<String, String>> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let mut out: Vec<BTreeMap<String, String>> = std::fs::read_dir(root.join("ran"))
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .map(|p| serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap())
            .collect();
        if out.len() >= times {
            out.sort_by_key(|r| {
                (
                    r["APITORRENT_TORRENT_NAME"].clone(),
                    r["APITORRENT_EVENT"].clone(),
                )
            });
            return out;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "ran {} of {times} times",
            out.len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_runs_for_new_and_finished_torrents() {
    let root = tempfile::tempdir().unwrap();
    let core = start(root.path()).await;
    let shown = core.programs();
    let me = std::env::current_exe().unwrap().display().to_string();
    assert_eq!(shown.on_finished, Some(me), "the path, without arguments");

    let id = add(&core, root.path(), NAME).await;
    let ran = runs(root.path(), 2).await;
    for (told, event) in ran.iter().zip(["added", "finished"]) {
        assert_eq!(told["APITORRENT_EVENT"], event);
        assert_eq!(told["APITORRENT_KIND"], "torrent");
        assert_eq!(told["APITORRENT_TORRENT_NAME"], NAME);
        assert_eq!(told["APITORRENT_TORRENT_ID"], id);
        assert_eq!(told["APITORRENT_TORRENT_LABEL"], "tv");
        assert_eq!(told["APITORRENT_TORRENT_TAGS"], "hd,new");
        assert_eq!(told["APITORRENT_SPACE"], "default");
        assert_eq!(
            told["APITORRENT_TORRENT_SIZE"],
            (NAME.len() * 5000).to_string()
        );
    }

    // After a restart it neither arrives nor finishes again. A torrent added then does, and
    // by the time that one has, the first would have too.
    core.shutdown().await.unwrap();
    drop(core);
    let core = start(root.path()).await;
    add(&core, root.path(), "second").await;
    let names: Vec<String> = runs(root.path(), 4)
        .await
        .into_iter()
        .map(|r| r["APITORRENT_TORRENT_NAME"].clone())
        .collect();
    assert_eq!(names, [NAME, NAME, "second", "second"]);
    core.shutdown().await.unwrap();
}
