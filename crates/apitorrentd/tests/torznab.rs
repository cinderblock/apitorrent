//! End to end: the first-party `torznab` plugin, built with Bun, in the real plugin host,
//! searching Torznab endpoints this test makes, over the real core.
//!
//! Needs `bun` on the PATH. Everything listens on 127.0.0.1.

mod common;

use apitorrent_text::Text;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;

use apitorrent_core::plugin_api::CorePluginApi;
use apitorrent_core::{Core, CoreConfig, CoreError};
use apitorrent_engine::SessionConfig;
use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};
use apitorrent_plugin_api::{PluginService, PluginStatus};
use apitorrent_plugins::search::PluginSearch;
use apitorrent_plugins::{HostConfig, PluginHost};
use apitorrent_types::downloads::{InspectLinkRequest, LinkPreview};
use apitorrent_types::search::{SearchKind, SearchPick, SearchState, SearchStatus};
use apitorrent_types::spaces::DEFAULT_SPACE;
use apitorrent_types::{AddSource, AddTorrentRequest};
use apitorrent_usenet::fake;
use common::build_plugin;

const KEY: &str = "k3y/with+odd chars";
const MAGNET_HASH: &str = "0123456789abcdef0123456789abcdef01234567";
/// How long the slow endpoint takes.
const SLOW: Duration = Duration::from_secs(3);

#[derive(Clone)]
struct Endpoints {
    torrent: Vec<u8>,
    hash: String,
    /// A server nobody entered.
    other: SocketAddr,
    asked: Arc<Mutex<Vec<String>>>,
}

fn item(title: &str, size: u32, seeders: u32, link: &str, attrs: &str) -> String {
    format!(
        r#"<item><title>{title}</title><size>{size}</size><link>{link}</link>
        <torznab:attr name="seeders" value="{seeders}"/>{attrs}</item>"#
    )
}

fn post(title: &str, link: &str) -> String {
    format!(
        r#"<item><title>{title}</title><size>40000</size>
        <enclosure url="{link}" length="40000" type="application/x-nzb"/>
        <newznab:attr name="usenetdate" value="Sun, 06 Dec 2026 08:00:00 GMT"/></item>"#
    )
}

async fn torznab(
    State(e): State<Endpoints>,
    Path(which): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    headers: axum::http::HeaderMap,
) -> Response {
    e.asked.lock().unwrap().push(format!("{which} {}", q["q"]));
    if q.get("apikey").map(String::as_str) != Some(KEY) {
        return (StatusCode::UNAUTHORIZED, "").into_response();
    }
    let me = format!("http://{}", headers["host"].to_str().unwrap());
    let dl = |what: &str| format!("{me}/dl/{what}?apikey=k3y%2Fwith%2Bodd+chars");
    let items = match which.as_str() {
        "fast" => [
            item(
                "Some.Release",
                40_000,
                3,
                &dl("file"),
                &format!(r#"<torznab:attr name="infohash" value="{}"/>"#, e.hash),
            ),
            item("By magnet", 5, 1, &dl("magnet"), ""),
            item("Sign in", 6, 1, &dl("page"), ""),
            item("Gone", 7, 1, &dl("gone"), ""),
            item("Elsewhere", 8, 1, &dl("elsewhere"), ""),
            item("Not here", 9, 1, &format!("http://{}/x", e.other), ""),
            post("Some.Release", &dl("nzb")),
            post("No post", &dl("page")),
        ]
        .concat(),
        "slow" => {
            tokio::time::sleep(SLOW).await;
            item(
                "Some Release (other name)",
                40_000,
                30,
                &dl("file"),
                &format!(
                    r#"<torznab:attr name="infohash" value="{}"/><jackettindexer id="x">Slow site</jackettindexer>"#,
                    e.hash.to_uppercase()
                ),
            )
        }
        // One that tells everyone what it was asked.
        "rude" => {
            return format!(r#"<error code="900" description="bad request {uri}"/>"#)
                .into_response();
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    format!(r#"<rss xmlns:torznab="x"><channel>{items}</channel></rss>"#).into_response()
}

async fn download(State(e): State<Endpoints>, Path(what): Path<String>) -> Response {
    match what.as_str() {
        "file" => e.torrent.clone().into_response(),
        "magnet" => {
            let to = format!("magnet:?xt=urn:btih:{MAGNET_HASH}");
            (StatusCode::FOUND, [("location", to)]).into_response()
        }
        "page" => "<html>Sign in</html>".into_response(),
        "nzb" => fake::post(&[("film.bin", &[7; 5000])], 1000)
            .xml
            .into_response(),
        "elsewhere" => Redirect::temporary(&format!("http://{}/secret", e.other)).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve(app: axum::Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    addr
}

struct Setup {
    root: tempfile::TempDir,
    core: Core,
    host: PluginHost,
}

async fn setup() -> Setup {
    let root = tempfile::tempdir().unwrap();
    let bundle = build_plugin("torznab", &root.path().join("dist"));
    let core = Core::start(CoreConfig {
        data_dir: root.path().join("data"),
        download_dir: root.path().join("downloads"),
        session: SessionConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            ..SessionConfig::default()
        },
    })
    .await
    .unwrap();
    let config = HostConfig::new(root.path().join("data").join("plugins"));
    let host = PluginHost::start(config, CorePluginApi::new(core.clone())).unwrap();
    core.set_torrent_search(Arc::new(PluginSearch::new(host.clone())));
    let version = bundle.manifest.version.clone();
    host.install(bundle).await.unwrap();
    host.approve("torznab".into(), version).await.unwrap();
    host.set_enabled("torznab".into(), true).await.unwrap();
    for _ in 0..200 {
        if host.get("torznab").unwrap().status == PluginStatus::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Setup { root, core, host }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn searches_endpoints_at_once_and_adds_what_is_picked() {
    let Setup { root, core, host } = setup().await;
    let torrent = TorrentBuilder::new("Some.Release.mkv", Version::V1)
        .piece_length(16 * 1024)
        .file(FileSource::from_bytes(&[], vec![7u8; 40_000]))
        .build()
        .unwrap();
    let hash = apitorrent_metainfo::Torrent::from_bytes(&torrent)
        .unwrap()
        .info
        .info_hashes()
        .id_string();
    let hits = Arc::<Mutex<u32>>::default();
    let seen = hits.clone();
    let other = serve(axum::Router::new().fallback(move || {
        *seen.lock().unwrap() += 1;
        async { "d4:infodee" }
    }))
    .await;
    let state = Endpoints {
        torrent,
        hash: hash.clone(),
        other,
        asked: Arc::default(),
    };
    let asked = state.asked.clone();
    let app = axum::Router::new()
        .route("/{which}/api", get(torznab))
        .route("/dl/{what}", get(download))
        .with_state(state);
    let base = serve(app).await;

    // Nothing is set up yet.
    assert!(core.search_sources(DEFAULT_SPACE).await.sources.is_empty());
    let e = core.start_search(DEFAULT_SPACE, "x").await.unwrap_err();
    assert!(
        matches!(&e, CoreError::InvalidRequest(m) if m.to_string().contains("nothing to search")),
        "{e}"
    );

    let endpoint = |name: &str, path: &str, key: &str| serde_json::json!({ "name": name, "url": format!("http://{base}/{path}"), "apiKey": key });
    let saved = host
        .set_settings(
            "torznab".into(),
            DEFAULT_SPACE,
            serde_json::json!({ "endpoints": [
                endpoint("Slow", "slow", KEY),
                endpoint("Fast", "fast/", KEY),
                endpoint("Wrong key", "fast", "nope-nope"),
                endpoint("Rude", "rude", KEY),
                endpoint("Lost", "lost", KEY),
            ] }),
        )
        .await
        .unwrap();
    assert!(!saved.values.to_string().contains(KEY));
    // Saving what was shown keeps the keys.
    host.set_settings("torznab".into(), DEFAULT_SPACE, saved.values)
        .await
        .unwrap();
    // The plugin hears of its settings a moment later.
    let names: Vec<String> = loop {
        let found = core.search_sources(DEFAULT_SPACE).await;
        assert!(found.problems.is_empty(), "{found:?}");
        if !found.sources.is_empty() {
            break found.sources.into_iter().map(|s| s.name).collect();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(names, ["Slow", "Fast", "Wrong key", "Rude", "Lost"]);

    // All are asked at once: the slow one holds up nothing.
    let started = Instant::now();
    let mut s = core
        .start_search(DEFAULT_SPACE, "  some \t release ")
        .await
        .unwrap();
    assert_eq!(s.query, "some release");
    let wait = async |s: &SearchState| {
        core.search_state(DEFAULT_SPACE, &s.id, Some(s.version))
            .await
            .unwrap()
    };
    while s
        .sources
        .iter()
        .filter(|p| p.status != SearchStatus::Searching)
        .count()
        < 4
    {
        s = wait(&s).await;
    }
    assert!(started.elapsed() < SLOW, "{:?}", started.elapsed());
    assert!(!s.done);
    let status = |s: &SearchState, name: &str| {
        let p = s.sources.iter().find(|p| p.source.name == name).unwrap();
        (p.status, p.error.clone().unwrap_or_default(), p.found)
    };
    assert_eq!(status(&s, "Slow").0, SearchStatus::Searching);
    assert_eq!(status(&s, "Fast"), (SearchStatus::Done, Text::default(), 8));
    for (name, why) in [
        ("Wrong key", "didn't accept the API key"),
        ("Rude", "it says: bad request"),
        ("Lost", "nothing at this URL"),
    ] {
        let (status, error, _) = status(&s, name);
        assert_eq!(status, SearchStatus::Failed);
        assert!(error.to_string().contains(why), "{name}: {error}");
    }
    assert_eq!(s.results.len(), 8);
    let id = |s: &SearchState, title: &str| {
        s.results
            .iter()
            .find(|r| r.title == title)
            .unwrap()
            .id
            .clone()
    };
    let first = id(&s, "Some.Release");
    assert_eq!(s.results[0].torrent, None);

    // The slow one found the same torrent: one result, with the busier place's numbers.
    while !s.done {
        s = wait(&s).await;
    }
    assert!(started.elapsed() >= SLOW);
    assert_eq!(s.results.len(), 8);
    let r = &s.results[0];
    assert_eq!((r.id.as_str(), r.seeders), (first.as_str(), Some(30)));
    assert_eq!(r.indexers, ["Fast", "Slow site"]);
    let mut asked = asked.lock().unwrap().clone();
    asked.sort();
    assert_eq!(asked.len(), 5);
    assert!(
        asked.iter().all(|a| a.ends_with(" some release")),
        "{asked:?}"
    );

    // Neither what people see nor the log has the key, in any form.
    let log = serde_json::to_string(&host.logs("torznab", DEFAULT_SPACE, None).unwrap()).unwrap();
    for text in [serde_json::to_string(&s).unwrap(), log.clone()] {
        for secret in ["k3y", "nope-nope", "with+odd", "dl/file"] {
            assert!(!text.contains(secret), "{secret}: {text}");
        }
    }

    // Looking into a result fetches it from the endpoint, with its key.
    let source = |result: &str| AddSource::Search {
        search: s.id.clone(),
        result: result.to_owned(),
    };
    let spaces = [DEFAULT_SPACE];
    let preview = core
        .inspect(&source(&first), &spaces, &spaces)
        .await
        .unwrap();
    assert_eq!(preview.name, "Some.Release.mkv");
    assert!(matches!(
        preview.source,
        Some(AddSource::TorrentFile { .. })
    ));
    // A redirect to a magnet link works too.
    let preview = core
        .inspect(&source(&id(&s, "By magnet")), &spaces, &spaces)
        .await
        .unwrap();
    assert_eq!(preview.id, MAGNET_HASH);
    // What can't be had says why. Another server on the network is out of reach, whether the
    // result names it or a redirect leads there.
    for (title, why) in [
        ("Sign in", "a web page"),
        ("Gone", "404"),
        ("Elsewhere", "only public addresses"),
        ("Not here", "only public addresses"),
    ] {
        let e = core
            .inspect(&source(&id(&s, title)), &spaces, &spaces)
            .await
            .unwrap_err();
        assert!(matches!(e, CoreError::Fetch(_)), "{title}: {e}");
        assert!(e.to_string().contains(why), "{title}: {e}");
        assert!(!e.to_string().contains("k3y"), "{title}: {e}");
    }
    assert_eq!(*hits.lock().unwrap(), 0);
    // Someone who can't add to the search's space gets nothing from it.
    let e = core
        .inspect(&source(&first), &spaces, &[2])
        .await
        .unwrap_err();
    assert!(e.to_string().contains("search again"), "{e}");

    // The post of the same name is a result of its own, and what it lists is fetched.
    let posts: Vec<_> = s
        .results
        .iter()
        .filter(|r| r.kind == SearchKind::Usenet)
        .collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0].title, "Some.Release");
    let look = |result: &str| InspectLinkRequest {
        result: Some(SearchPick {
            search: s.id.clone(),
            result: result.to_owned(),
        }),
        ..InspectLinkRequest::default()
    };
    let led = core.inspect_link(DEFAULT_SPACE, look(&posts[0].id)).await;
    let LinkPreview::Usenet {
        name, files, nzb, ..
    } = led.unwrap()
    else {
        panic!("it is a post");
    };
    assert_eq!((name.as_str(), files), ("Some.Release", 1));
    assert!(nzb.is_some());
    let e = core
        .inspect_link(DEFAULT_SPACE, look(&posts[1].id))
        .await
        .unwrap_err();
    assert!(matches!(e, CoreError::InvalidRequest(_)), "{e}");
    let e = core
        .inspect(&source(&posts[0].id), &spaces, &spaces)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("Usenet post"), "{e}");
    // A torrent can be asked for the same way, and another space's search can't.
    let led = core.inspect_link(DEFAULT_SPACE, look(&first)).await;
    assert!(matches!(led.unwrap(), LinkPreview::Torrent { .. }));
    assert!(core.inspect_link(2, look(&first)).await.is_err());

    // Added, and then the search knows the space has it.
    let request = AddTorrentRequest {
        paused: true,
        ..AddTorrentRequest::new(source(&first))
    };
    assert_eq!(core.add(DEFAULT_SPACE, request).await.unwrap(), hash);
    let s = core.search_state(DEFAULT_SPACE, &s.id, None).await.unwrap();
    assert_eq!(s.results[0].torrent.as_deref(), Some(hash.as_str()));
    core.end_search(DEFAULT_SPACE, &s.id).unwrap();
    let gone = core.search_state(DEFAULT_SPACE, &s.id, None).await;
    assert!(matches!(gone, Err(CoreError::NotFound)));

    host.shutdown().await;
    core.shutdown().await.unwrap();
    drop(root);
}
