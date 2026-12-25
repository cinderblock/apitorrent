//! `/api/v1/backups`: who may make, take, and restore backups, and files of any size.

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::json;
use tower::ServiceExt as _;

use apitorrent_auth::backup::{SavedPasskey, SavedUser};
use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, TokenScope};
use apitorrent_server::AuthMode;
use apitorrent_types::backup::{
    Backups, MakeBackupRequest, OpenedBackup, RestoreKind, RestorePreview, RestoreStatus,
};

use common::{AuthFixture, PASSWORD, Req, app, core, send, torrent_json};

async fn status(app: &axum::Router, token: &str) -> Backups {
    let resp = send(app, Req::get("/api/v1/backups").bearer(token)).await;
    assert_eq!(resp.status, StatusCode::OK);
    resp.typed()
}

/// Send a file as it is, and return the answer's status and body.
async fn upload(app: &axum::Router, token: &str, file: Vec<u8>) -> (StatusCode, Vec<u8>) {
    let mut req = Req::post("/api/v1/backups/upload")
        .bearer(token)
        .header("content-type", "application/zip")
        .build();
    *req.body_mut() = Body::from(file);
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await;
    (status, body.unwrap().to_vec())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_over_the_api() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, una) = f.admin_and_user();
    let info = send(&app, Req::get("/api/v1/info").bearer(&una)).await;
    let capabilities = info.json()["capabilities"].clone();
    assert!(capabilities.as_array().unwrap().contains(&json!("backup")));
    let add = Req::post("/api/v1/torrents").bearer(&admin);
    let add = send(&app, add.raw_json(torrent_json())).await;
    assert!(add.status.is_success());

    let resp = send(&app, Req::post("/api/v1/backups").bearer(&admin)).await;
    assert_eq!(resp.status, StatusCode::ACCEPTED);
    let mut now = status(&app, &admin).await;
    while now.making || now.files.is_empty() {
        assert_eq!(now.error, None);
        tokio::time::sleep(Duration::from_millis(20)).await;
        now = status(&app, &admin).await;
    }
    let name = now.files[0].name.clone();
    let at = format!("/api/v1/backups/{name}");
    let there = send(&app, Req::get(&at).bearer(&admin)).await;
    assert_eq!(there.status, StatusCode::OK);
    assert_eq!(there.body.len() as u64, now.files[0].bytes);
    let how = there.headers["content-disposition"].to_str().unwrap();
    assert!(how.contains(&name), "{how}");
    assert_eq!(there.headers["cache-control"], "no-store");

    // Others see and do nothing here.
    let token = "x".repeat(32);
    let restore = json!({ "token": token, "torrents": true });
    for req in [
        Req::get("/api/v1/backups"),
        Req::post("/api/v1/backups"),
        Req::get(&at),
        Req::new("DELETE", &at),
        Req::post(format!("{at}/open")),
        Req::post("/api/v1/backups/upload"),
        Req::post("/api/v1/backups/preview").json(&json!({ "token": token })),
        Req::post("/api/v1/backups/restore").json(&restore),
    ] {
        let resp = send(&app, req.bearer(&una)).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN);
        assert_eq!(resp.code(), "admin_only");
    }

    // Only a backup's own name leads anywhere.
    for other in [
        "..%2Fdata%2Fapitorrent.db",
        "apitorrent.db",
        "%2Fetc%2Fpasswd",
    ] {
        for method in ["GET", "DELETE"] {
            let req = Req::new(method, format!("/api/v1/backups/{other}"));
            let resp = send(&app, req.bearer(&admin)).await;
            assert_eq!(resp.status, StatusCode::NOT_FOUND, "{method} {other}");
        }
    }
    assert!(root.path().join("data/apitorrent.db").exists());

    // Restored on a server that lost its torrent: read there, or sent from here.
    let id = core.list(None)[0].id.clone();
    let gone = Req::new("DELETE", format!("/api/v1/torrents/{id}")).bearer(&admin);
    assert_eq!(send(&app, gone).await.status, StatusCode::NO_CONTENT);
    let open = send(&app, Req::post(format!("{at}/open")).bearer(&admin)).await;
    assert_eq!(open.typed::<OpenedBackup>().preview.unwrap().to_add, 1);
    let (code, body) = upload(&app, &admin, there.body).await;
    assert_eq!(code, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    let opened: OpenedBackup = serde_json::from_slice(&body).unwrap();
    let preview = opened.preview.unwrap();
    assert_eq!((preview.to_add, preview.torrents), (1, 1));
    let look = json!({ "token": preview.token, "folders": [], "settings": true });
    let look = Req::post("/api/v1/backups/preview").json(&look);
    let look = send(&app, look.bearer(&admin)).await;
    assert_eq!(look.typed::<RestorePreview>().to_add, 1);
    let go = json!({ "token": preview.token, "torrents": true });
    let go = Req::post("/api/v1/backups/restore").json(&go);
    let go = send(&app, go.bearer(&admin)).await;
    assert_eq!(go.status, StatusCode::ACCEPTED);
    let mut st = status(&app, &admin).await.restore.unwrap();
    while st.running {
        tokio::time::sleep(Duration::from_millis(20)).await;
        st = status(&app, &admin).await.restore.unwrap();
    }
    assert_eq!((st.added, st.error), (1, None));
    assert_eq!(core.list(None)[0].id, id);

    let delete = send(&app, Req::new("DELETE", &at).bearer(&admin)).await;
    assert_eq!(delete.status, StatusCode::NO_CONTENT);
    assert!(status(&app, &admin).await.files.is_empty());
    core.shutdown().await.unwrap();
}

/// An admin's token that may only read sees the backups, and can't take the secrets in them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reading_is_not_enough() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let meta = ClientMeta::default();
    let s = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let admin = f.auth.authenticate_session(&s.secret).unwrap().unwrap();
    let read = CreateTokenRequest {
        name: "monitor".into(),
        scope: TokenScope::Read,
        purpose: apitorrent_auth::TokenPurpose::Api,
        expires_in_days: None,
    };
    let read = f.auth.create_token(&admin, &read, &meta).unwrap().token;
    let made = core
        .make_backup(false, MakeBackupRequest::default())
        .await
        .unwrap();
    assert_eq!(status(&app, &read).await.files, std::slice::from_ref(&made));
    let at = format!("/api/v1/backups/{}", made.name);
    for req in [
        Req::get(&at),
        Req::new("DELETE", &at),
        Req::post(format!("{at}/open")),
        Req::post("/api/v1/backups"),
    ] {
        let resp = send(&app, req.bearer(&read)).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN);
        assert_eq!(resp.code(), "read_only");
    }
    assert_eq!(status(&app, &read).await.files.len(), 1);
    core.shutdown().await.unwrap();
}

/// The limit for other requests' bodies, 64 MiB, doesn't hold for a backup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn large_and_broken_files() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, _) = f.admin_and_user();
    for size in [0, 5, 65 * 1024 * 1024] {
        let (code, body) = upload(&app, &admin, vec![7; size]).await;
        let said = String::from_utf8_lossy(&body);
        assert_eq!(code, StatusCode::BAD_REQUEST, "{size}: {said}");
        assert!(said.contains("isn't an apitorrent backup"), "{said}");
    }
    // Nothing of them stays.
    let left = std::fs::read_dir(root.path().join("data/backup-work"));
    assert_eq!(left.unwrap().count(), 0);
    core.shutdown().await.unwrap();
}

/// Another server, whose admin just signed in: their session's cookie.
fn another_admin(f: &AuthFixture) -> String {
    let meta = ClientMeta::default();
    let s = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    format!("apitorrent-session={}", s.secret)
}

/// Users come back with their passwords, and only when a server admin who just signed in asks.
/// So do their tokens, if that is asked for too, and who is here stays as they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn users_come_back() {
    let (root, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let old = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let _app = app(&old, AuthMode::Enabled(f.auth.clone()));
    let (admin_token, una_token) = f.admin_and_user();
    let before = f.auth.users_to_save().unwrap();
    let made = old.make_backup(false, MakeBackupRequest::default());
    let made = made.await.unwrap();
    let without = MakeBackupRequest {
        without_secrets: true,
        ..MakeBackupRequest::default()
    };
    let without = old.make_backup(false, without).await.unwrap();
    let read = |name: &str| {
        let at = root.path().join("data/backups").join(name);
        std::fs::read(at).unwrap()
    };
    let (backup, without) = (read(&made.name), read(&without.name));

    let new = core(other.path()).await;
    let g = AuthFixture::new(other.path(), PasswordMode::Fallback, &[]);
    let app = app(&new, AuthMode::Enabled(g.auth.clone()));
    let cookie = another_admin(&g);
    let here = g.auth.users_to_save().unwrap();
    let open = async |file: &[u8], cookie: &str| {
        let mut req = Req::post("/api/v1/backups/upload")
            .browser()
            .cookie(cookie)
            .header("content-type", "application/zip")
            .build();
        *req.body_mut() = Body::from(file.to_vec());
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await;
        let opened: OpenedBackup = serde_json::from_slice(&body.unwrap()).unwrap();
        opened.preview.unwrap()
    };
    assert!(open(&without, &cookie).await.users.is_empty());
    let preview = open(&backup, &cookie).await;
    let shown: Vec<_> = preview
        .users
        .iter()
        .map(|u| (u.name.as_str(), u.server_admin, u.here, u.problem.clone()))
        .collect();
    assert_eq!(
        shown,
        [("admin", true, true, None), ("una", false, false, None)]
    );
    let tokens = |p: &RestorePreview| {
        let of = p.more.iter().find(|m| m.kind == RestoreKind::ApiTokens);
        of.map(|m| (m.total, m.to_add))
    };
    assert_eq!(tokens(&preview), Some((2, 2)));
    let go = |token: &str, what: &str| {
        let go = json!({ "token": token, "torrents": true, what: true });
        Req::post("/api/v1/backups/restore").json(&go)
    };
    // A token can't let anyone in, and nor can an old sign-in.
    let p = cookie.split_once('=').unwrap().1;
    let p = g.auth.authenticate_session(p).unwrap().unwrap();
    let req = CreateTokenRequest {
        name: "script".into(),
        scope: TokenScope::Full,
        purpose: apitorrent_auth::TokenPurpose::Api,
        expires_in_days: None,
    };
    let meta = ClientMeta::default();
    let token = g.auth.create_token(&p, &req, &meta).unwrap().token;
    for what in ["users", "access", "signInLog"] {
        let resp = send(&app, go(&preview.token, what).bearer(&token)).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN, "{what}");
    }
    g.advance(Duration::from_hours(1));
    for what in ["users", "access", "signInLog"] {
        let req = go(&preview.token, what).browser().cookie(&cookie);
        let resp = send(&app, req).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN, "{what}");
        assert_eq!(resp.code(), "reauth_required");
    }
    assert_eq!(new.backups().await.restore, None);
    assert_eq!(g.auth.users_to_save().unwrap().len(), 1);

    let again = Req::post("/api/v1/auth/reauth/password").json(&json!({ "password": PASSWORD }));
    let again = send(&app, again.browser().cookie(&cookie)).await;
    assert!(again.status.is_success(), "{:?}", again.json());
    let cookie = again
        .set_cookie()
        .map_or(cookie.clone(), |_| again.cookie());
    let restore = async |token: &str, what: &str| {
        let resp = send(&app, go(token, what).browser().cookie(&cookie)).await;
        assert_eq!(resp.status, StatusCode::ACCEPTED);
        loop {
            let st = new.backups().await.restore.unwrap();
            if !st.running {
                break st;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let st = restore(&preview.token, "users").await;
    assert_eq!((st.users_added, st.problems, st.error), (1, vec![], None));
    let now = g.auth.users_to_save().unwrap();
    let json = |u: &SavedUser| serde_json::to_value(u).unwrap();
    assert_eq!(now.len(), 2);
    let of = |list: &[SavedUser], name: &str| json(list.iter().find(|u| u.name == name).unwrap());
    assert_eq!(of(&now, "admin"), of(&here, "admin"));
    assert_eq!(of(&now, "una"), of(&before, "una"));
    g.auth.password_login("una", PASSWORD, &meta, None).unwrap();
    let come_in = async |token: &str| {
        let resp = send(&app, Req::get("/api/v1/torrents").bearer(token)).await;
        resp.status
    };
    for token in [&admin_token, &una_token] {
        assert_eq!(come_in(token).await, StatusCode::UNAUTHORIZED);
    }
    // The tokens are the ones people have.
    let preview = open(&backup, &cookie).await;
    assert_eq!(tokens(&preview), Some((2, 2)));
    let st = restore(&preview.token, "access").await;
    let of = |st: &RestoreStatus| {
        let of = st.more.iter().find(|m| m.kind == RestoreKind::ApiTokens);
        of.map(|m| m.added)
    };
    assert_eq!((of(&st), st.error), (Some(2), None));
    for token in [&admin_token, &una_token] {
        assert_eq!(come_in(token).await, StatusCode::OK);
    }
    assert_eq!(tokens(&open(&backup, &cookie).await), Some((2, 0)));
    assert_eq!(tokens(&open(&without, &cookie).await), None);
    old.shutdown().await.unwrap();
    new.shutdown().await.unwrap();
}

/// What a backup from elsewhere says about a user is checked.
#[test]
fn odd_users_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    f.admin_and_user();
    let saved = f.auth.users_to_save().unwrap();
    let una = saved.iter().find(|u| u.name == "una").unwrap();
    let g = tempfile::tempdir().unwrap();
    let g = AuthFixture::new(g.path(), PasswordMode::Fallback, &[]);
    let spaces = std::collections::HashMap::from([(1, 1)]);
    let huge = "$argon2id$v=19$m=4194304,t=3,p=1$c2FsdHNhbHQ$c2FsdHNhbHRzYWx0c2FsdA";
    let odd: [fn(&mut SavedUser); 5] = [
        |u| u.id = "../x".into(),
        |u| u.name = "una <b>".into(),
        |u| u.display_name = "a\nb".into(),
        |u| u.password_hash = Some("plain".into()),
        |u| {
            u.passkeys = vec![SavedPasskey {
                rp_id: "x.example".into(),
                name: "key".into(),
                passkey: json!({}),
                created_at: 0,
            }];
        },
    ];
    for change in odd {
        let mut u = una.clone();
        change(&mut u);
        assert!(g.auth.preview_saved_user(&u).unwrap().problem.is_some());
        g.auth.add_saved_user(&u, &spaces).unwrap_err();
    }
    let mut u = una.clone();
    u.password_hash = Some(huge.into());
    g.auth.add_saved_user(&u, &spaces).unwrap_err();
    assert!(g.auth.users_to_save().unwrap().is_empty());
    // Someone who couldn't sign in still can't.
    let mut u = una.clone();
    u.disabled = true;
    assert!(g.auth.add_saved_user(&u, &spaces).unwrap());
    let meta = ClientMeta::default();
    g.auth
        .password_login("una", PASSWORD, &meta, None)
        .unwrap_err();
    // Only once.
    assert!(!g.auth.add_saved_user(&u, &spaces).unwrap());
}

/// Encrypted over the API: the answer says that it needs a passphrase, and which one is wrong.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_backup_over_the_api() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (admin, una) = f.admin_and_user();
    let make = |body| Req::post("/api/v1/backups").json(&body).bearer(&admin);
    let resp = send(&app, make(json!({ "encrypt": true }))).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    let good = json!({ "encrypt": true, "passphrase": "correct horse battery" });
    let resp = send(&app, make(good)).await;
    assert_eq!(resp.status, StatusCode::ACCEPTED);
    let mut now = status(&app, &admin).await;
    while now.making || now.files.is_empty() {
        assert_eq!(now.error, None);
        tokio::time::sleep(Duration::from_millis(20)).await;
        now = status(&app, &admin).await;
    }
    assert!(now.files[0].encrypted);
    let at = format!("/api/v1/backups/{}", now.files[0].name);
    let file = send(&app, Req::get(&at).bearer(&admin)).await;
    assert_eq!(file.headers["content-type"], "application/octet-stream");
    let (code, body) = upload(&app, &admin, file.body).await;
    assert_eq!(code, StatusCode::OK);
    let opened: OpenedBackup = serde_json::from_slice(&body).unwrap();
    assert_eq!(opened.preview, None);
    let unlock = |passphrase: &str| {
        let req = json!({ "token": opened.token, "passphrase": passphrase });
        Req::post("/api/v1/backups/unlock").json(&req)
    };
    let resp = send(&app, unlock("correct horse battery").bearer(&una)).await;
    assert_eq!(resp.code(), "admin_only");
    let resp = send(&app, unlock("something else").bearer(&admin)).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    let resp = send(&app, unlock("correct horse battery").bearer(&admin)).await;
    let opened = resp.typed::<OpenedBackup>();
    assert_eq!(opened.preview.unwrap().token, opened.token);
    core.shutdown().await.unwrap();
}
