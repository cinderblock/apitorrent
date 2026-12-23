//! Saved filters over HTTP: each person's own, in each space, whatever their role there.

mod common;

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, Role, TokenScope};
use apitorrent_server::AuthMode;
use apitorrent_types::filters::SavedFilter;
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceRole};

use common::{AuthFixture, PASSWORD, Req, app, core, send};

const FILTERS: &str = "/api/v1/filters";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_person_keeps_their_own() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let meta = ClientMeta::default();
    let s = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let admin = f.auth.authenticate_session(&s.secret).unwrap().unwrap();
    let token = |who: &apitorrent_auth::Principal, space, scope| {
        let req = CreateTokenRequest {
            name: "t".into(),
            scope,
            purpose: apitorrent_auth::TokenPurpose::Api,
            expires_in_days: None,
        };
        f.auth
            .create_token_in(who, space, &req, &meta)
            .unwrap()
            .token
    };
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let admin_default = token(&admin, DEFAULT_SPACE, TokenScope::Full);
    let r = send(
        &app,
        Req::post("/api/v1/spaces")
            .bearer(&admin_default)
            .json(&json!({ "slug": "tv", "name": "TV" })),
    )
    .await;
    let tv = r.json()["id"].as_i64().unwrap();
    let admin_tv = token(&admin, tv, TokenScope::Full);

    // Vic may only look at the space, and still keeps their own filters.
    let link = f
        .auth
        .create_invitation(
            &admin,
            Role::User,
            &[(tv, SpaceRole::Viewer)],
            None,
            None,
            &meta,
        )
        .unwrap();
    let s = f
        .auth
        .enroll_with_password(&link.secret, "vic", None, PASSWORD, &meta, None)
        .unwrap();
    let vic = f.auth.authenticate_session(&s.secret).unwrap().unwrap();
    let vic_tv = token(&vic, tv, TokenScope::Full);
    let vic_read = token(&vic, tv, TokenScope::Read);

    let save = |t: &str, name: &str, filters: serde_json::Value| {
        let req = Req::post(FILTERS)
            .bearer(t)
            .json(&json!({ "name": name, "filters": filters }));
        let app = app.clone();
        async move { send(&app, req).await }
    };
    let list = |t: &str| {
        let req = Req::get(FILTERS).bearer(t);
        let app = app.clone();
        async move { send(&app, req).await.typed::<Vec<SavedFilter>>() }
    };

    let r = save(
        &vic_tv,
        "  Idle seeds ",
        json!({ "status": "seeding", "excludeStatuses": ["active"], "tags": ["hd"] }),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let mine: SavedFilter = r.typed();
    assert_eq!(mine.name, "Idle seeds");
    assert_eq!(mine.filters.tags, ["hd"]);
    assert_eq!(list(&vic_tv).await, std::slice::from_ref(&mine));
    assert_eq!(list(&vic_read).await, std::slice::from_ref(&mine));

    // Not in another space, nor for anyone else in this one.
    assert!(list(&admin_tv).await.is_empty());
    assert!(list(&admin_default).await.is_empty());

    // Looking is all the space lets them do otherwise.
    let r = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&vic_tv)
            .raw_json(common::torrent_json()),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // Refused: a `read` token, no sign-in, a name that is taken, no name, nothing to save.
    let tv_only = json!({ "label": "tv" });
    let r = save(&vic_read, "a", tv_only.clone()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(&app, Req::get(FILTERS)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    for (name, filters) in [
        ("Idle seeds", tv_only.clone()),
        (" ", tv_only.clone()),
        ("Nothing", json!({})),
    ] {
        let r = save(&vic_tv, name, filters).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{name:?}");
    }

    // The same name is free for someone else, and their id is no use to Vic.
    let r = save(&admin_tv, "Idle seeds", tv_only.clone()).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let theirs: SavedFilter = r.typed();
    let one = |id: i64| format!("{FILTERS}/{id}");
    let change = json!({ "name": "Mine now", "filters": tv_only });
    let r = send(
        &app,
        Req::new("PUT", one(theirs.id))
            .bearer(&vic_tv)
            .json(&change),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(&app, Req::new("DELETE", one(theirs.id)).bearer(&vic_tv)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(list(&admin_tv).await, std::slice::from_ref(&theirs));

    // Another name and other filters, keeping its id; then it goes.
    let r = send(
        &app,
        Req::new("PUT", one(mine.id)).bearer(&vic_tv).json(&change),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let now = list(&vic_tv).await;
    assert_eq!((now[0].id, now[0].name.as_str()), (mine.id, "Mine now"));
    assert_eq!(now[0].filters.label.as_deref(), Some("tv"));
    let r = send(&app, Req::new("DELETE", one(mine.id)).bearer(&vic_tv)).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(list(&vic_tv).await.is_empty());

    // Deleting the person deletes theirs, and nobody else's.
    save(&vic_tv, "Last", tv_only.clone()).await;
    let r = send(
        &app,
        Req::new("DELETE", format!("/api/v1/users/{}", vic.user.id))
            .cookie(&format!("apitorrent-session={}", admin_session(&f))),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.json());
    assert!(
        core.saved_filters(tv, &vic.user.id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(list(&admin_tv).await, [theirs]);

    // An empty space can go with filters saved in it.
    core.delete_space(tv).await.unwrap();
    assert!(
        core.saved_filters(tv, &admin.user.id)
            .await
            .unwrap()
            .is_empty()
    );
}

/// A fresh sign-in: removing a user asks for one.
fn admin_session(f: &AuthFixture) -> String {
    f.auth
        .password_login("admin", PASSWORD, &ClientMeta::default(), None)
        .unwrap()
        .secret
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_sign_in_they_are_still_kept() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let app = app(&core, AuthMode::DisabledOnLoopback);
    let r = send(
        &app,
        Req::post(FILTERS).json(&json!({ "name": "TV", "filters": { "label": "tv" } })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let r = send(&app, Req::get(FILTERS)).await;
    assert_eq!(r.json()[0]["filters"]["label"], "tv");
}
