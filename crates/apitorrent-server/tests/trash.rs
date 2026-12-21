//! `DELETE /torrents/{id}` with its files, `/api/v1/trash`, and `/api/v1/leftovers`.

mod common;

use std::time::{Duration, SystemTime};

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::leftovers::{Leftovers, LeftoversState};
use apitorrent_types::trash::{TrashReport, TrashStatus};

use common::{AuthFixture, Req, app, core, send, torrent_json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_says_where_the_files_go() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, una) = f.admin_and_user();
    let file = root.path().join("downloads/hello.txt");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();

    let info = send(&app, Req::get("/api/v1/info").bearer(&una))
        .await
        .json();
    let capabilities = info["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("trash")));
    assert!(!capabilities.contains(&json!("system-trash")));

    // The query, whether the file stays where it was, and how many items are in the trash.
    for (query, stays, items) in [
        ("", true, 0),
        ("?trash=false", true, 0),
        ("?deleteFiles=true", false, 0),
        ("?deleteFiles=true&trash=false", false, 0),
        ("?trash=true", false, 1),
        ("?deleteFiles=true&trash=true", false, 2),
    ] {
        std::fs::write(&file, b"hello world").unwrap();
        let resp = send(
            &app,
            Req::post("/api/v1/torrents")
                .bearer(&una)
                .raw_json(torrent_json()),
        )
        .await;
        assert!(resp.status.is_success(), "{}", resp.json());
        let id = resp.json()["id"].as_str().unwrap().to_owned();
        let resp = send(
            &app,
            Req::new("DELETE", format!("/api/v1/torrents/{id}{query}")).bearer(&una),
        )
        .await;
        assert_eq!(resp.status, StatusCode::NO_CONTENT, "{query}");
        assert_eq!(file.exists(), stays, "{query}");
        let st: TrashStatus = send(&app, Req::get("/api/v1/trash").bearer(&admin))
            .await
            .typed();
        assert_eq!((st.items.len(), st.system), (items, false), "{query}");
    }

    // The trash holds every space's files: only server admins see and touch it.
    let st: TrashStatus = send(&app, Req::get("/api/v1/trash").bearer(&admin))
        .await
        .typed();
    let (one, two) = (st.items[0].id, st.items[1].id);
    let requests = |token: &str| {
        [
            Req::get("/api/v1/trash").bearer(token),
            Req::post(format!("/api/v1/trash/{one}/put-back")).bearer(token),
            Req::post("/api/v1/trash/empty")
                .bearer(token)
                .json(&json!({ "ids": [two] })),
        ]
    };
    for req in requests(&una) {
        assert_eq!(send(&app, req).await.status, StatusCode::FORBIDDEN);
    }
    let [_, put_back, empty] = requests(&admin);
    let r: TrashReport = send(&app, put_back).await.typed();
    assert_eq!((r.files, r.bytes, r.problems.len()), (1, 11, 0));
    assert!(file.exists());
    let r: TrashReport = send(&app, empty).await.typed();
    assert_eq!((r.files, r.bytes), (1, 11));
    let again = Req::post(format!("/api/v1/trash/{one}/put-back")).bearer(&admin);
    assert_eq!(send(&app, again).await.status, StatusCode::NOT_FOUND);
    assert_eq!(std::fs::read(&file).unwrap(), b"hello world");
    core.shutdown().await.unwrap();
}

/// Looking lists files, and only what a server admin picks from the list goes to the trash.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_without_a_torrent() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, una) = f.admin_and_user();
    let dir = root.path().join("downloads");
    std::fs::create_dir_all(dir.join("Old")).unwrap();
    let old = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
    let outside = root.path().join("outside.txt");
    for (path, bytes) in [
        (dir.join("Old/a"), 30),
        (dir.join("b"), 20),
        (outside.clone(), 5),
    ] {
        std::fs::write(&path, vec![1; bytes]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    let pick = |token: &str, paths: &[&std::path::Path]| {
        Req::post("/api/v1/leftovers/trash")
            .bearer(token)
            .json(&json!({ "paths": paths }))
    };
    for req in [
        Req::get("/api/v1/leftovers").bearer(&una),
        Req::post("/api/v1/leftovers").bearer(&una),
        pick(&una, &[&dir.join("b")]),
    ] {
        assert_eq!(send(&app, req).await.status, StatusCode::FORBIDDEN);
    }

    let resp = send(&app, Req::post("/api/v1/leftovers").bearer(&admin)).await;
    assert_eq!(resp.status, StatusCode::ACCEPTED);
    let mut last: Leftovers = resp.typed();
    while last.state == LeftoversState::Looking {
        tokio::time::sleep(Duration::from_millis(20)).await;
        last = send(&app, Req::get("/api/v1/leftovers").bearer(&admin))
            .await
            .typed();
    }
    assert_eq!(last.state, LeftoversState::Done, "{:?}", last.error);
    let sizes: Vec<u64> = last.files.iter().map(|f| f.bytes).collect();
    assert_eq!((sizes, last.found, last.found_bytes), (vec![30, 20], 2, 50));

    // One it listed goes; one it didn't list stays, whoever asks.
    let resp = send(&app, pick(&admin, &[&dir.join("b"), &outside])).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.json());
    let r: TrashReport = resp.typed();
    assert_eq!((r.files, r.bytes, r.problems.len()), (1, 20, 1));
    assert!(outside.exists() && dir.join("Old/a").exists() && !dir.join("b").exists());
    let st: TrashStatus = send(&app, Req::get("/api/v1/trash").bearer(&admin))
        .await
        .typed();
    assert_eq!(st.items.len(), 1);
    core.shutdown().await.unwrap();
}
