//! `DELETE /torrents/{id}` with its files, and `/api/v1/trash`.

mod common;

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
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
