//! `/search`: who may search, waiting for what is found, and adding it.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::PasswordMode;
use apitorrent_plugin_api::{AppError, BoxFuture, SearchFetch, SearchHit, TorrentSearch};
use apitorrent_server::AuthMode;
use apitorrent_types::search::{SearchSource, SearchSources, SearchState};
use apitorrent_types::spaces::SpaceId;

use common::{AuthFixture, Req, app, core, send, torrent_json_named};

/// Two sources, one of which takes a moment. Links lead to one torrent.
struct Fake {
    torrent: Vec<u8>,
}

impl TorrentSearch for Fake {
    fn sources(&self, _: SpaceId) -> BoxFuture<SearchSources> {
        let source = |id: &str| SearchSource {
            plugin: "fake".into(),
            id: id.into(),
            name: id.to_uppercase(),
        };
        let sources = vec![source("a"), source("b")];
        Box::pin(async {
            SearchSources {
                sources,
                problems: Vec::new(),
            }
        })
    }

    fn search(
        &self,
        _: SpaceId,
        source: SearchSource,
        query: String,
    ) -> BoxFuture<Result<Vec<SearchHit>, AppError>> {
        Box::pin(async move {
            if source.id == "b" {
                tokio::time::sleep(Duration::from_millis(300)).await;
                return Err(AppError::raw("search_failed", "it is broken"));
            }
            Ok(vec![SearchHit {
                title: query,
                torrent: Some("https://site.example/dl?key=secret".into()),
                size: Some(5.0),
                published: Some(1_700_000_000_000.0),
                details: Some("https://site.example/1".into()),
                ..SearchHit::default()
            }])
        })
    }

    fn fetch(
        &self,
        _: SpaceId,
        _: String,
        url: String,
        _: usize,
    ) -> BoxFuture<Result<SearchFetch, AppError>> {
        assert_eq!(url, "https://site.example/dl?key=secret");
        let bytes = self.torrent.clone();
        Box::pin(async move { Ok(SearchFetch::Body(bytes)) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn searching_and_adding_what_was_found() {
    use base64::Engine as _;
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let ask = async |method: &'static str, path: &str, body: Option<Value>| {
        let req = Req::new(method, format!("/api/v1{path}")).bearer(&token);
        send(&app, body.iter().fold(req, common::Req::json)).await
    };

    // Without plugins there is nothing to search.
    let r = ask("GET", "/search/sources", None).await;
    assert_eq!(r.typed::<SearchSources>(), SearchSources::default());
    let r = ask("POST", "/search", Some(json!({ "query": "x" }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let file: Value = serde_json::from_str(&torrent_json_named("a.txt")).unwrap();
    let torrent = base64::engine::general_purpose::STANDARD
        .decode(file["source"]["data"].as_str().unwrap())
        .unwrap();
    core.set_torrent_search(Arc::new(Fake { torrent }));
    let r = ask("GET", "/search/sources", None).await;
    assert_eq!(r.typed::<SearchSources>().sources.len(), 2);

    for bad in ["", " \n ", &"x".repeat(301)] {
        let r = ask("POST", "/search", Some(json!({ "query": bad }))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad:?}");
    }
    let r = ask("POST", "/search", Some(json!({ "query": "a film" }))).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let mut s: SearchState = r.typed();
    while !s.done {
        let path = format!("/search/{}?since={}", s.id, s.version);
        let r = ask("GET", &path, None).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(!r.json().to_string().contains("secret"));
        s = r.typed();
    }
    assert_eq!(s.results.len(), 1);
    assert_eq!(s.results[0].title, "a film");
    assert_eq!(
        s.sources[1]
            .error
            .as_ref()
            .map(ToString::to_string)
            .as_deref(),
        Some("it is broken")
    );
    // One that is done answers at once, whatever is waited for.
    let asked = Instant::now();
    ask("GET", &format!("/search/{}?since=99", s.id), None).await;
    assert!(asked.elapsed() < Duration::from_secs(5));

    let source =
        json!({ "source": { "kind": "search", "search": s.id, "result": s.results[0].id } });
    let r = ask("POST", "/torrents/inspect", Some(source.clone())).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["name"], "a.txt");
    let r = ask("POST", "/torrents", Some(source.clone())).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let r = ask("GET", &format!("/search/{}", s.id), None).await;
    assert_eq!(
        r.typed::<SearchState>().results[0].torrent,
        None,
        "the source gave no hash"
    );

    let r = ask("DELETE", &format!("/search/{}", s.id), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    for (method, path) in [
        ("GET", format!("/search/{}", s.id)),
        ("DELETE", format!("/search/{}", s.id)),
    ] {
        assert_eq!(ask(method, &path, None).await.status, StatusCode::NOT_FOUND);
    }
    let r = ask("POST", "/torrents", Some(source)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    core.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_is_its_spaces_and_not_for_viewers() {
    use apitorrent_auth::{ClientMeta, Role};
    use apitorrent_types::spaces::{CreateSpaceRequest, SpaceRole, SpaceSettings};
    const PASSWORD: &str = "correct horse battery staple";

    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    core.set_torrent_search(Arc::new(Fake {
        torrent: Vec::new(),
    }));
    let meta = ClientMeta::default();
    let s = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let admin = f.auth.authenticate_session(&s.secret).unwrap().unwrap();
    let tv = core
        .create_space(CreateSpaceRequest {
            slug: "tv".into(),
            name: "TV".into(),
            description: String::new(),
            settings: SpaceSettings::default(),
        })
        .await
        .unwrap()
        .id;
    let member = |name: &str, role| {
        let link = f
            .auth
            .create_invitation(&admin, Role::User, &[(tv, role)], None, None, &meta)
            .unwrap();
        let s = f
            .auth
            .enroll_with_password(&link.secret, name, None, PASSWORD, &meta, None)
            .unwrap();
        format!("apitorrent-session={}", s.secret)
    };
    let una = member("una", SpaceRole::User);
    let vic = member("vic", SpaceRole::Viewer);
    let admin = format!("apitorrent-session={}", s.secret);
    let ask = async |who: &str, method: &'static str, path: &str| {
        let req = Req::new(method, path).browser().cookie(who);
        let req = match method {
            "POST" => req.json(&json!({ "query": "x" })),
            _ => req,
        };
        send(&app, req).await
    };

    let r = ask(&una, "POST", "/s/tv/api/v1/search").await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let here = format!("/s/tv/api/v1/search/{}", r.typed::<SearchState>().id);
    for path in [here.as_str(), "/s/tv/api/v1/search/sources"] {
        assert_eq!(ask(&una, "GET", path).await.status, StatusCode::OK);
        assert_eq!(ask(&vic, "GET", path).await.status, StatusCode::FORBIDDEN);
    }
    let r = ask(&vic, "POST", "/s/tv/api/v1/search").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // It isn't there in another space, whoever asks.
    let r = ask(&admin, "GET", &here.replace("/s/tv/", "/s/default/")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    core.shutdown().await.unwrap();
}
