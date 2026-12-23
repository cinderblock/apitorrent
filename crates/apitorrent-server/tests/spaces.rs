//! Spaces over HTTP: which space a request lands in (token, `/s/<slug>/` prefix, last
//! space), what stays inside one, and the admin endpoints.

mod common;

use axum::http::StatusCode;

use apitorrent_auth::{ClientMeta, CreateTokenRequest, PasswordMode, Role, TokenScope};
use apitorrent_server::AuthMode;
use apitorrent_types::TorrentSummary;
use apitorrent_types::memory::{MemoryKind, MemoryUsage};
use apitorrent_types::spaces::{
    CreateSpaceRequest, DEFAULT_SPACE, SpaceContext, SpaceRole, SpaceSettings, SpaceView,
};

use common::{AuthFixture, PASSWORD, Req, app, core, send, torrent_json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_land_in_their_space() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let meta = ClientMeta::default();
    let session = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let cookie = format!("apitorrent-session={}", session.secret);
    let admin = f
        .auth
        .authenticate_session(&session.secret)
        .unwrap()
        .unwrap();
    let token_in = |space| {
        f.auth
            .create_token_in(
                &admin,
                space,
                &CreateTokenRequest {
                    name: format!("space {space}"),
                    scope: TokenScope::Full,
                    purpose: apitorrent_auth::TokenPurpose::Api,
                    expires_in_days: None,
                },
                &meta,
            )
            .unwrap()
            .token
    };
    let default_token = token_in(DEFAULT_SPACE);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    // One space: everything as before, and the context says so.
    let r = send(&app, Req::get("/api/v1/space").bearer(&default_token)).await;
    assert_eq!(r.status, StatusCode::OK);
    let ctx: SpaceContext = r.typed();
    assert_eq!(ctx.current.slug, "default");
    assert_eq!(ctx.spaces.len(), 1);

    // A server admin makes a second space.
    let r = send(
        &app,
        Req::post("/api/v1/spaces")
            .bearer(&default_token)
            .json(&serde_json::json!({ "slug": "tv", "name": "TV" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.json());
    let tv = r.json()["id"].as_i64().unwrap();
    let tv_token = token_in(tv);

    // A token lands in its own space; its torrents stay there.
    let r = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&tv_token)
            .raw_json(torrent_json()),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let list = |r: common::Resp| r.typed::<Vec<TorrentSummary>>();
    let mine = list(send(&app, Req::get("/api/v1/torrents").bearer(&tv_token)).await);
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].space, tv);
    let theirs = list(send(&app, Req::get("/api/v1/torrents").bearer(&default_token)).await);
    assert!(
        theirs.is_empty(),
        "the default space doesn't see tv's torrents"
    );
    // The prefix agrees with the token, or the request is refused.
    let r = send(&app, Req::get("/s/tv/api/v1/torrents").bearer(&tv_token)).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = send(
        &app,
        Req::get("/s/default/api/v1/torrents").bearer(&tv_token),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.code(), "wrong_space");
    // A torrent of another space is not found here.
    let r = send(
        &app,
        Req::get(format!("/api/v1/torrents/{id}")).bearer(&default_token),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // The same torrent in the default space: not a duplicate, one swarm.
    let r = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&default_token)
            .raw_json(torrent_json()),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(core.swarm_spaces(&id), [tv, DEFAULT_SPACE]);
    let all = list(
        send(
            &app,
            Req::get("/api/v1/torrents?space=all").bearer(&default_token),
        )
        .await,
    );
    assert_eq!(all.len(), 2);

    // Memory: the admin's session sees each space, the request's first; a token its own.
    let r = send(&app, Req::get("/s/tv/api/v1/memory").cookie(&cookie)).await;
    assert_eq!(r.status, StatusCode::OK);
    let m: MemoryUsage = r.typed();
    let ids: Vec<i64> = m.spaces.iter().map(|s| s.id).collect();
    assert_eq!(ids, [tv, DEFAULT_SPACE]);
    assert!(
        m.spaces.iter().all(|s| s.metadata > 0 && s.torrents > 0),
        "{m:?}"
    );
    // One swarm in both spaces.
    assert!(m.shared, "{m:?}");
    // This test binary doesn't count Rust's allocations, so the rest isn't split.
    let kinds: Vec<MemoryKind> = m.server.iter().map(|p| p.kind).collect();
    assert_eq!(kinds.last(), Some(&MemoryKind::Unmeasured), "{m:?}");
    let other = |m: &MemoryUsage| {
        m.server
            .iter()
            .find(|p| p.kind == MemoryKind::OtherSpaces)
            .unwrap()
            .bytes
    };
    assert_eq!(other(&m), 0, "{m:?}");
    let r = send(&app, Req::get("/api/v1/memory").bearer(&tv_token)).await;
    let m: MemoryUsage = r.typed();
    let ids: Vec<i64> = m.spaces.iter().map(|s| s.id).collect();
    assert_eq!(ids, [tv]);
    assert!(!m.shared);
    // The default space's own record and metadata, not named to a token of `tv`.
    assert!(other(&m) > 0, "{m:?}");
    let r = send(&app, Req::get("/api/v1/memory")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // A browser session moves between spaces by prefix; an unknown one is a 404.
    let r = send(&app, Req::get("/s/tv/api/v1/space").cookie(&cookie)).await;
    let ctx: SpaceContext = r.typed();
    assert_eq!(ctx.current.slug, "tv");
    assert_eq!(ctx.current.stats.torrents, 1);
    assert!(ctx.server_admin);
    assert_eq!(ctx.spaces.len(), 2);
    assert_eq!(
        ctx.spaces
            .iter()
            .find(|s| s.slug == "default")
            .unwrap()
            .stats
            .torrents,
        1
    );
    assert_eq!(
        ctx.spaces
            .iter()
            .find(|s| s.slug == "tv")
            .unwrap()
            .stats
            .torrents,
        1
    );
    let r = send(&app, Req::get("/s/nope/api/v1/torrents").cookie(&cookie)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.code(), "no_such_space");
    // Without a prefix it lands in the space it used last.
    let r = send(&app, Req::get("/api/v1/space").cookie(&cookie)).await;
    assert_eq!(r.typed::<SpaceContext>().current.slug, "tv");

    // A space with torrents can't be deleted; nor can `default`.
    let r = send(
        &app,
        Req::new("DELETE", "/api/v1/spaces/tv").bearer(&default_token),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &app,
        Req::new("DELETE", "/api/v1/spaces/default").bearer(&default_token),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // Members: the admin can list users and give one a role.
    let r = send(&app, Req::get("/api/v1/users").bearer(&default_token)).await;
    assert_eq!(r.status, StatusCode::OK);
    let user = r.json()[0]["id"].as_str().unwrap().to_owned();
    let r = send(
        &app,
        Req::new("PUT", format!("/api/v1/spaces/tv/members/{user}"))
            .bearer(&default_token)
            .json(&serde_json::json!({ "role": "viewer" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = send(
        &app,
        Req::get("/api/v1/spaces/tv/members").bearer(&default_token),
    )
    .await;
    assert_eq!(r.json()[0]["role"], "viewer");
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patch_space_updates_display_fields_and_preserves_settings() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let meta = ClientMeta::default();
    let session = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let cookie = format!("apitorrent-session={}", session.secret);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    let storage_root = root.path().join("movies").to_string_lossy().into_owned();
    let r = send(
        &app,
        Req::post("/api/v1/spaces")
            .cookie(&cookie)
            .json(&serde_json::json!({
                "slug": "movies",
                "name": "Movies",
                "description": "Films",
                "settings": { "storageRoots": [storage_root] }
            })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.json());

    // Patch name, icon and color without touching storage roots.
    let r = send(
        &app,
        Req::new("PATCH", "/api/v1/spaces/movies")
            .cookie(&cookie)
            .json(&serde_json::json!({
                "name": "Cinema",
                "icon": "4K",
                "color": "rose"
            })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    let patched: SpaceView = r.typed();
    assert_eq!(patched.name, "Cinema");
    assert_eq!(patched.description, "Films");
    assert_eq!(patched.icon.as_deref(), Some("4K"));
    assert_eq!(patched.color.as_deref(), Some("rose"));
    assert_eq!(patched.storage_roots, vec![storage_root.clone()]);

    // Empty icon/color resets them back to automatic while leaving name intact.
    let r = send(
        &app,
        Req::new("PATCH", "/api/v1/spaces/movies")
            .cookie(&cookie)
            .json(&serde_json::json!({
                "icon": "",
                "color": "",
                "description": "4K library"
            })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.json());
    let cleared: SpaceView = r.typed();
    assert_eq!(cleared.name, "Cinema");
    assert_eq!(cleared.description, "4K library");
    assert_eq!(cleared.icon, None);
    assert_eq!(cleared.color, None);
    assert_eq!(cleared.storage_roots, vec![storage_root]);

    // Reject blank name, overlong icon, and unknown color.
    for bad in [
        serde_json::json!({ "name": "   " }),
        serde_json::json!({ "icon": "ABC" }),
        serde_json::json!({ "color": "neon" }),
    ] {
        let r = send(
            &app,
            Req::new("PATCH", "/api/v1/spaces/movies")
                .cookie(&cookie)
                .json(&bad),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }

    // Space context reflects the patched fields.
    let r = send(&app, Req::get("/s/movies/api/v1/space").cookie(&cookie)).await;
    let ctx: SpaceContext = r.typed();
    assert_eq!(ctx.current.name, "Cinema");
    assert_eq!(ctx.current.description, "4K library");

    core.shutdown().await.unwrap();
}

/// Its admins and server admins may; a member who isn't one, someone who isn't a member, a
/// read-only token, and a token of another space may not, and then nothing changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_admins_of_a_space_can_patch_it() {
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
    let mut spaces = Vec::new();
    for slug in ["tv", "music"] {
        let req = CreateSpaceRequest {
            slug: slug.into(),
            name: slug.into(),
            description: String::new(),
            settings: SpaceSettings::default(),
        };
        spaces.push(core.create_space(req).await.unwrap().id);
    }
    let (tv, music) = (spaces[0], spaces[1]);
    let member = |name: &str, space, role| {
        let link = f
            .auth
            .create_invitation(&admin, Role::User, &[(space, role)], None, None, &meta)
            .unwrap();
        f.auth
            .enroll_with_password(&link.secret, name, None, PASSWORD, &meta, None)
            .unwrap()
            .secret
    };
    let ada = member("ada", tv, SpaceRole::Admin);
    let una = member("una", tv, SpaceRole::User);
    let vic = member("vic", tv, SpaceRole::Viewer);
    let mel = member("mel", music, SpaceRole::Admin);
    let token = |space, scope| {
        let ada = f.auth.authenticate_session(&ada).unwrap().unwrap();
        let req = CreateTokenRequest {
            name: "t".into(),
            scope,
            purpose: apitorrent_auth::TokenPurpose::Api,
            expires_in_days: None,
        };
        f.auth
            .create_token_in(&ada, space, &req, &meta)
            .unwrap()
            .token
    };
    let patch = |slug: &str, name: &str| {
        Req::new("PATCH", format!("/api/v1/spaces/{slug}"))
            .json(&serde_json::json!({ "name": name }))
    };
    let cookie = |secret: &str| format!("apitorrent-session={secret}");

    let r = send(&app, patch("tv", "Nobody")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    for who in [&una, &vic] {
        let r = send(&app, patch("tv", "Member").cookie(&cookie(who))).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.json());
    }
    // Someone who can't use it can't tell that it exists.
    let theirs = send(&app, patch("tv", "Outsider").cookie(&cookie(&mel))).await;
    let missing = send(&app, patch("nope", "Outsider").cookie(&cookie(&mel))).await;
    assert_eq!(theirs.status, StatusCode::NOT_FOUND);
    assert_eq!(
        (theirs.status, theirs.json()),
        (missing.status, missing.json())
    );
    let read = token(tv, TokenScope::Read);
    let r = send(&app, patch("tv", "Reader").bearer(&read)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(core.space(tv).unwrap().name, "tv");

    let r = send(&app, patch("tv", "Ada's").cookie(&cookie(&ada))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    assert_eq!(r.typed::<SpaceView>().role, SpaceRole::Admin);
    let full = token(tv, TokenScope::Full);
    let r = send(&app, patch("tv", "Token's").bearer(&full)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    assert_eq!(core.space(tv).unwrap().name, "Token's");
    // Ada administers `music` too now, but the token is still only for `tv`.
    let ada_id = f.auth.authenticate_session(&ada).unwrap().unwrap().user.id;
    f.auth
        .set_member(&admin, music, &ada_id, SpaceRole::Admin, &meta)
        .unwrap();
    let r = send(&app, patch("music", "Token's").bearer(&full)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(core.space(music).unwrap().name, "music");
    core.shutdown().await.unwrap();
}
