//! `/cross-seed`: who may search for a torrent elsewhere, and what they are told.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine as _;
use serde_json::{Value, json};

use apitorrent_auth::{ClientMeta, PasswordMode, Role};
use apitorrent_core::cross_seed::Pace;
use apitorrent_plugin_api::{AppError, BoxFuture, SearchFetch, SearchHit, TorrentSearch};
use apitorrent_server::AuthMode;
use apitorrent_types::cross_seed::{
    CrossSeedAdded, CrossSeedObstacle, CrossSeedOverview, CrossSeedPhase, CrossSeedState,
};
use apitorrent_types::search::{SearchSource, SearchSources};
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceId, SpaceRole};

use common::{AuthFixture, PASSWORD, Req, app, core, send};

const NAME: &str = "Show.Name.S01E05.1080p.WEB-GRP";

/// One indexer with one torrent.
struct Fake {
    torrent: Vec<u8>,
}

impl TorrentSearch for Fake {
    fn sources(&self, _: SpaceId) -> BoxFuture<SearchSources> {
        Box::pin(async {
            SearchSources {
                sources: vec![SearchSource {
                    plugin: "fake".into(),
                    id: "0".into(),
                    name: "Other".into(),
                }],
                problems: Vec::new(),
            }
        })
    }

    fn search(
        &self,
        _: SpaceId,
        _: SearchSource,
        _: String,
    ) -> BoxFuture<Result<Vec<SearchHit>, AppError>> {
        Box::pin(async {
            Ok(vec![SearchHit {
                title: NAME.into(),
                torrent: Some("https://site.example/dl?key=secret".into()),
                size: Some(40_100.0),
                ..SearchHit::default()
            }])
        })
    }

    fn fetch(
        &self,
        _: SpaceId,
        _: String,
        _: String,
        _: usize,
    ) -> BoxFuture<Result<SearchFetch, AppError>> {
        let bytes = self.torrent.clone();
        Box::pin(async move { Ok(SearchFetch::Body(bytes)) })
    }
}

fn torrent(source: &str, nfo: &[u8]) -> Vec<u8> {
    use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
    TorrentBuilder::new(NAME, Version::V1)
        .piece_length(16 * 1024)
        .source(source)
        .private(true)
        .tracker_tier(vec!["http://127.0.0.1:9/passkey".into()])
        .file(FileSource::from_bytes(&["a.mkv"], vec![7; 40_000]))
        .file(FileSource::from_bytes(&["a.nfo"], nfo.to_vec()))
        .build()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn searching_for_a_torrent_elsewhere_is_for_those_who_can_add() {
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
    let member = |name: &str, role| {
        let link = f
            .auth
            .create_invitation(
                &admin,
                Role::User,
                &[(DEFAULT_SPACE, role)],
                None,
                None,
                &meta,
            )
            .unwrap();
        let s = f
            .auth
            .enroll_with_password(&link.secret, name, None, PASSWORD, &meta, None)
            .unwrap();
        format!("apitorrent-session={}", s.secret)
    };
    let una = member("una", SpaceRole::User);
    let vic = member("vic", SpaceRole::Viewer);
    let ask = async |who: &str, method: &'static str, path: &str, body: Option<Value>| {
        let req = Req::new(method, format!("/api/v1{path}"))
            .browser()
            .cookie(who);
        send(&app, body.iter().fold(req, common::Req::json)).await
    };

    let folder = root.path().join("downloads").join(NAME);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.mkv"), vec![7; 40_000]).unwrap();
    std::fs::write(folder.join("a.nfo"), vec![1; 100]).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(torrent("one", &[1; 100]));
    let body = json!({ "source": { "kind": "torrentFile", "data": data } });
    let r = ask(&una, "POST", "/torrents", Some(body)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let here = format!("/torrents/{id}/cross-seed");

    // Not before there is something to search.
    let mut told = String::new();
    for _ in 0..500 {
        let r = ask(&una, "POST", &here, None).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
        told = r.json().to_string();
        if told.contains("search plugin") {
            break;
        }
        // It is still being checked.
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(told.contains("search plugin"), "{told}");

    core.set_cross_seed_pace(Pace {
        pause: Some(Duration::from_millis(10)),
        fetches: Duration::from_millis(1),
        idle: Duration::from_secs(60),
    });
    core.set_torrent_search(Arc::new(Fake {
        torrent: torrent("two", &[2; 100]),
    }));
    for (method, path) in [
        ("GET", "/cross-seed".to_owned()),
        ("GET", here.clone()),
        ("POST", here.clone()),
        ("POST", format!("{here}/abc")),
        ("DELETE", format!("{here}/abc")),
    ] {
        let r = ask(&vic, method, &path, None).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{method} {path}");
    }
    let nowhere = format!("/torrents/{}/cross-seed", "0".repeat(40));
    for method in ["GET", "POST"] {
        let r = ask(&una, method, &nowhere, None).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND);
    }

    let r = ask(&una, "POST", &here, None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.json());
    let mut state = r.typed::<CrossSeedState>();
    for _ in 0..500 {
        if state.phase == CrossSeedPhase::Idle && state.searched_at.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        let r = ask(&una, "GET", &here, None).await;
        assert!(!r.json().to_string().contains("secret"));
        state = r.typed();
    }
    // Its a.nfo is another one.
    assert_eq!(state.matches.len(), 1, "{state:?}");
    let found = &state.matches[0];
    assert_eq!(found.obstacle, Some(CrossSeedObstacle::Incomplete));
    assert_eq!((found.here, found.size), (40_000, 40_100));
    assert_eq!(found.missing_count, 1);
    let r = ask(&una, "GET", "/cross-seed", None).await;
    let all = r.typed::<CrossSeedOverview>();
    assert_eq!((all.indexers, all.left, all.offers.len()), (1, 0, 1));
    assert_eq!(all.offers[0].torrent, id);

    let one = format!("{here}/{}", found.id);
    let r = ask(&una, "POST", &one, None).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    assert_eq!(r.typed::<CrossSeedAdded>().id, found.id);
    let r = ask(&una, "GET", &here, None).await;
    assert!(r.typed::<CrossSeedState>().matches[0].added);
    let r = ask(&una, "DELETE", &one, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = ask(&una, "DELETE", &one, None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        std::fs::read(folder.join("a.nfo")).unwrap(),
        vec![1; 100],
        "the original is as it was"
    );
    core.shutdown().await.unwrap();
}
