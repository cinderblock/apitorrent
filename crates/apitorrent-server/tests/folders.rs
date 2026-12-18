//! `GET /api/v1/folders`: the folder browser behind a space's folder fields.

mod common;

use axum::http::StatusCode;

use apitorrent_auth::{ClientMeta, PasswordMode, Role};
use apitorrent_server::AuthMode;
use apitorrent_types::folders::FolderListing;
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceRole};

use common::{AuthFixture, Req, app, core, send};

fn query(path: &std::path::Path) -> String {
    let encoded: String =
        url::form_urlencoded::byte_serialize(path.to_str().unwrap().as_bytes()).collect();
    format!("/api/v1/folders?path={encoded}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_admins_browse_folders() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let admin = f.admin_token();

    // Without a path: where to start, the download folder among them.
    let resp = send(&app, Req::get("/api/v1/folders").bearer(&admin)).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.json());
    let start: FolderListing = resp.typed();
    assert_eq!(start.path, None);
    let downloads = std::path::absolute(root.path().join("downloads")).unwrap();
    assert!(
        start
            .places
            .iter()
            .any(|p| p.path == downloads.display().to_string()),
        "{:?}",
        start.places
    );

    // A folder: its folders, not its files.
    std::fs::create_dir(downloads.join("tv")).unwrap();
    std::fs::write(downloads.join("notes.txt"), b"x").unwrap();
    let resp = send(&app, Req::get(query(&downloads)).bearer(&admin)).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.json());
    let l: FolderListing = resp.typed();
    let names: Vec<_> = l.folders.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["tv"]);
    assert_eq!(
        l.parent,
        downloads.parent().map(|p| p.display().to_string())
    );

    let resp = send(
        &app,
        Req::get(query(&downloads.join("nope"))).bearer(&admin),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);

    // A space's own admin isn't a server admin.
    let meta = ClientMeta::default();
    let s = f
        .auth
        .password_login("admin", common::PASSWORD, &meta, None)
        .unwrap();
    let boss = f.auth.authenticate_session(&s.secret).unwrap().unwrap();
    let link = f
        .auth
        .create_invitation(
            &boss,
            Role::User,
            &[(DEFAULT_SPACE, SpaceRole::Admin)],
            None,
            None,
            &meta,
        )
        .unwrap();
    let sam = f
        .auth
        .enroll_with_password(&link.secret, "sam", None, common::PASSWORD, &meta, None)
        .unwrap();
    let resp = send(
        &app,
        Req::get("/api/v1/folders")
            .browser()
            .cookie(&format!("apitorrent-session={}", sam.secret)),
    )
    .await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);

    core.shutdown().await.unwrap();
}
