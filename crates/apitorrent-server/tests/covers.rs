//! Covers of films and shows: looked up at a TMDB of this test's own, shown to a TV, and passed on
//! by a server that shows another's media.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;

use apitorrent_core::Core;
use apitorrent_types::media::{MediaCoverStatus, MediaPage, MediaSettings};

use common::files::*;
use common::tv::*;
use common::{Req, send};

const TOKEN: &str = "eyJ.good.token";

/// A picture that is only its first bytes, and what tells it from the others.
fn picture(name: &str) -> Vec<u8> {
    [&[0xFF, 0xD8, 0xFF, 0xE0], name.as_bytes()].concat()
}

/// What was asked of the fake TMDB.
type Asked = Arc<Mutex<Vec<String>>>;

fn allowed(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .is_some_and(|v| v == &format!("Bearer {TOKEN}"))
}

async fn api(
    State(asked): State<Asked>,
    Path(path): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if !allowed(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let first = {
        let mut asked = asked.lock().unwrap();
        let query = q.get("query").map_or("", String::as_str);
        let year = q.get("year").map_or("", String::as_str);
        asked.push(format!("{path} {query} {year}"));
        asked.len() == 1
    };
    if first {
        // Too much at once: it is asked again.
        return (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "1")]).into_response();
    }
    let found = match &*path {
        "search/movie" => json!({ "results": [
            { "id": 1, "title": "Sea One", "release_date": "1950-01-01", "popularity": 9.0,
              "poster_path": "/wrong.jpg" },
            { "id": 2, "title": "Sea One", "release_date": "2001-05-01", "popularity": 1.0,
              "poster_path": "/sea.jpg" },
        ] }),
        "search/tv" => json!({ "results": [
            { "id": 7, "name": "The Alps", "first_air_date": "2019-01-01", "popularity": 1.0,
              "poster_path": "/alps.jpg", "origin_country": ["CH"] },
        ] }),
        "tv/7" => json!({ "seasons": [
            { "season_number": 0, "poster_path": null },
            { "season_number": 1, "poster_path": "/season1.jpg" },
        ] }),
        "tv/7/season/1" => json!({ "episodes": [
            { "episode_number": 2, "still_path": "/up.jpg" },
            { "episode_number": 3, "still_path": null },
        ] }),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(found).into_response()
}

async fn image(
    State(asked): State<Asked>,
    Path((size, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> Vec<u8> {
    assert!(!headers.contains_key(header::AUTHORIZATION));
    asked.lock().unwrap().push(format!("{size}/{name}"));
    picture(&format!("{size} {name}"))
}

/// Have `core` look at a TMDB on this machine. What it is asked.
async fn tmdb(core: &Core) -> Asked {
    let asked = Asked::default();
    let router = Router::new()
        .route("/3/{*path}", get(api))
        .route("/img/{size}/{name}", get(image))
        .with_state(asked.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    core.look_for_covers_at(&format!("http://{at}/3"), &format!("http://{at}/img"));
    asked
}

async fn with_token(core: &Core, token: &str) {
    let mut media = core.settings().media;
    media.covers.enabled = true;
    media.covers.token = Some(token.into());
    set(core, media).await;
}

async fn status(core: &Core, is: impl Fn(&MediaCoverStatus) -> bool) -> MediaCoverStatus {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let now = core.media_status().await.unwrap().covers;
        if is(&now) {
            return now;
        }
        assert!(Instant::now() < until, "{now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The path of an entry's cover in a list, in this size.
fn cover(list: &str, title: &str, profile: &str) -> String {
    let (_, rest) = list
        .split_once(&format!("<dc:title>{title}</dc:title>"))
        .unwrap_or_else(|| panic!("{title}: {list}"));
    let own = rest.split("<dc:title>").next().unwrap();
    let url = between(
        own,
        &format!("<upnp:albumArtURI{profile}>http://"),
        "</upnp:albumArtURI>",
    );
    url[url.find('/').unwrap()..].to_owned()
}

const LARGE: &str = r#" dlna:profileID="JPEG_MED""#;
const SMALL: &str = r#" dlna:profileID="JPEG_TN""#;

fn library() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("Sea.One.2001.1080p.WEB-DL.mkv", data(9000, 1)),
        ("A/The.Alps.S01E02.Up.1080p.WEB-DL.mkv", data(9000, 2)),
        ("A/The.Alps.S01E03.Down.1080p.WEB-DL.mkv", data(9000, 3)),
        ("B/The.Alps.S02E01.1080p.WEB-DL.mkv", data(9000, 6)),
        ("Holiday.mkv", data(9000, 4)),
        ("Home/Clip.mkv", data(9000, 5)),
        ("Home/cover.jpg", picture("home")),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn films_and_shows_have_covers() {
    let (s, _) = Server::with(&library()).await;
    let asked = tmdb(&s.core).await;
    let tv = Tv::start(&s.core, everything()).await;

    // Until it is turned on, only what is next to the files.
    let top = tv.browse("0").await;
    let films = tv.browse(folder(&top, "Movies")).await;
    let inside = tv.browse(folder(&films, "pack (extras)")).await;
    let home = tv.get(&cover(&inside, "Clip", "")).await;
    assert_eq!(
        (home.status, home.header("content-type")),
        (200, "image/jpeg")
    );
    assert!(home.body == picture("home"));
    assert_eq!(films.matches("albumArtURI").count(), 0, "{films}");

    with_token(&s.core, "eyJ.bad.token").await;
    let refused = status(&s.core, |s| s.problem.is_some()).await;
    assert_eq!((refused.titles, refused.found), (2, 0));
    assert!(asked.lock().unwrap().is_empty());

    with_token(&s.core, TOKEN).await;
    let done = status(&s.core, |s| s.found == 2 && !s.looking).await;
    assert_eq!((done.titles, done.problem), (2, None));
    let r = send(&s.app, Req::get("/api/v1/settings").bearer(&s.token)).await;
    assert!(!String::from_utf8_lossy(&r.body).contains(TOKEN));
    assert_eq!(r.json()["media"]["covers"]["tokenSet"], true);

    let films = tv.browse(folder(&top, "Movies")).await;
    for (profile, size) in [(LARGE, "w500"), (SMALL, "w92")] {
        let path = cover(&films, "Sea One (2001)", profile);
        // The second time it is here.
        for _ in 0..2 {
            let r = tv.get(&path).await;
            assert_eq!((r.status, r.header("content-type")), (200, "image/jpeg"));
            assert!(r.body == picture(&format!("{size} sea.jpg")), "{path}");
        }
        let asked = asked.lock().unwrap();
        let image = format!("{size}/sea.jpg");
        assert_eq!(asked.iter().filter(|a| **a == image).count(), 1);
    }

    let shows = tv.browse(folder(&top, "Shows")).await;
    let seasons = tv.browse(folder(&shows, "The Alps")).await;
    let episodes = tv.browse(folder(&seasons, "Season 1")).await;
    for (list, title, is) in [
        (&shows, "The Alps", "w500 alps.jpg"),
        (&seasons, "Season 1", "w500 season1.jpg"),
        (&episodes, "S01E02 Up", "w300 up.jpg"),
        // It has no picture of its own.
        (&episodes, "S01E03 Down", "w500 season1.jpg"),
    ] {
        let r = tv.get(&cover(list, title, LARGE)).await;
        assert!(r.body == picture(is), "{title}: {}", r.text());
    }
    // In the torrent's own folders too.
    let torrents = tv.browse(folder(&top, "Default")).await;
    let pack = tv.browse(folder(&torrents, "pack")).await;
    let r = tv.get(&cover(&pack, "A", LARGE)).await;
    assert!(r.body == picture("w500 season1.jpg"));

    // Nobody was told of what may be anything.
    let all = asked.lock().unwrap().join("\n");
    assert!(all.contains("search/movie Sea One 2001"), "{all}");
    for private in ["Holiday", "Clip", "pack"] {
        assert!(!all.contains(private), "{all}");
    }
    let path = cover(&films, "Sea One (2001)", LARGE);
    for wrong in [
        "/cover/huge/0/x.jpg",
        "/cover/large/0/x.jpg",
        "/cover/large/nope/x.jpg",
    ] {
        assert_eq!(tv.get(wrong).await.status, 404, "{wrong}");
    }

    // Off again.
    let mut media = s.core.settings().media;
    media.covers.enabled = false;
    set(&s.core, media).await;
    let films = tv.browse(folder(&top, "Movies")).await;
    assert!(!films.contains("albumArtURI"), "{films}");
    assert_eq!(tv.get(&path).await.status, 404);
    tv.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn covers_of_another_servers_media() {
    let (seedbox, _) = Server::with(&library()).await;
    let asked = tmdb(&seedbox.core).await;
    let shared = MediaSettings {
        shared: everything(),
        ..MediaSettings::default()
    };
    set(&seedbox.core, shared).await;
    with_token(&seedbox.core, TOKEN).await;
    status(&seedbox.core, |s| s.found == 2 && !s.looking).await;

    // What a token for playing media gets.
    let token = media_token(&seedbox);
    let get = |path: String| {
        let path = format!("/api/v1/media/shared{path}");
        send(&seedbox.app, Req::get(path).bearer(&token))
    };
    let found: MediaPage = get("?search=dc%3Atitle%20contains%20%22sea%22".into())
        .await
        .typed();
    let film = &found.entries[0];
    let named = film.cover.as_ref().unwrap();
    assert_eq!((&*named.name, named.small), ("sea.jpg", true));
    let r = get(format!("/{}/cover?size=small", film.id)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(header(&r, "etag"), "\"sea.jpg\"");
    assert!(r.body == picture("w92 sea.jpg"));
    assert_eq!(get("/nope/cover".into()).await.status, 404);
    let r = format!("/api/v1/media/shared/{}/cover", film.id);
    let r = send(&seedbox.app, Req::get(r).bearer(&seedbox.token)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // The server at home has no token for TMDB, and needs none.
    let (url, stop) = listening(&seedbox).await;
    let home = Server::new().await;
    let server = other("Seedbox", &url, &token);
    home.core.add_media_server(server).await.unwrap();
    let tv = Tv::start(&home.core, Vec::new()).await;
    let top = tv.browse("0").await;
    let films = tv.browse(folder(&top, "Movies")).await;
    let path = cover(&films, "Sea One (2001)", LARGE);
    assert!(tv.get(&path).await.body == picture("w500 sea.jpg"));
    let inside = tv.browse(folder(&films, "pack (extras)")).await;
    assert!(tv.get(&cover(&inside, "Clip", "")).await.body == picture("home"));
    let small = cover(&films, "Sea One (2001)", SMALL);

    // One that was shown stays while the seedbox is away.
    stop.send(()).unwrap();
    drop(seedbox);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(tv.get(&path).await.body == picture("w500 sea.jpg"));
    assert_eq!(tv.get(&small).await.status, 503);
    let images = asked.lock().unwrap().join("\n");
    assert_eq!(images.matches("w500/sea.jpg").count(), 1, "{images}");
    tv.stop().await;
}
