//! `POST /torrents/{id}/announce` and `POST /torrents/announce`: announcing on request,
//! within what each tracker allows.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::TorrentDetail;
use apitorrent_types::announce::{AnnounceReport, TorrentAnnounce};

use common::{AuthFixture, Req, app, core, send, torrent_json};

/// A tracker that wants ten minutes between announces, and how many it got.
async fn tracker() -> (String, Arc<AtomicU32>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(AtomicU32::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await;
            seen.fetch_add(1, Ordering::SeqCst);
            let body = "d8:intervali1800e12:min intervali600e5:peers0:e";
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    (format!("http://{addr}/announce"), count)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn announcing_now_respects_the_trackers_minimum_interval() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let (url, announces) = tracker().await;

    let r = send(
        &app,
        Req::post("/api/v1/torrents")
            .bearer(&token)
            .raw_json(torrent_json()),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json());
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let r = send(
        &app,
        Req::new("PUT", format!("/api/v1/torrents/{id}/trackers"))
            .bearer(&token)
            .json(&json!({ "tiers": [[url]] })),
    )
    .await;
    assert!(r.status.is_success(), "{}", r.json());

    // Paused: it says why, on both routes, and the tracker hears nothing.
    let one = format!("/api/v1/torrents/{id}/announce");
    let r = send(&app, Req::post(&one).bearer(&token)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &app,
        Req::post("/api/v1/torrents/announce")
            .bearer(&token)
            .json(&json!({ "ids": [id, "nope"] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let report: AnnounceReport = r.typed();
    assert!(report.torrents.is_empty());
    let codes: Vec<&str> = report.failed.iter().map(|f| f.code.as_str()).collect();
    assert_eq!(codes, ["invalid_request", "not_found"]);
    assert_eq!(announces.load(Ordering::SeqCst), 0);

    // Running: the tracker has had its first announce, and wants ten minutes.
    let r = send(
        &app,
        Req::post(format!("/api/v1/torrents/{id}/resume")).bearer(&token),
    )
    .await;
    assert!(r.status.is_success());
    let deadline = Instant::now() + Duration::from_secs(30);
    let next = loop {
        let d: TorrentDetail = send(
            &app,
            Req::get(format!("/api/v1/torrents/{id}")).bearer(&token),
        )
        .await
        .typed();
        let t = &d.tracker_status[0];
        if t.peers.is_some()
            && let Some(next) = t.next_announce_at
        {
            break next;
        }
        assert!(Instant::now() < deadline, "no announce: {t:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let heard = announces.load(Ordering::SeqCst);
    let r = send(&app, Req::post(&one).bearer(&token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let done: TorrentAnnounce = r.typed();
    assert_eq!(done.announcing, 0);
    assert_eq!(done.waiting.len(), 1);
    assert_eq!(done.waiting[0].tracker, "127.0.0.1");
    // Sooner than its usual half hour, but not before the ten minutes are up.
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let wait = done.waiting[0].at - now;
    assert!((500_000..=601_000).contains(&wait), "waits {wait} ms");
    assert!(done.waiting[0].at < next);
    // The details show the same time.
    let d: TorrentDetail = send(
        &app,
        Req::get(format!("/api/v1/torrents/{id}")).bearer(&token),
    )
    .await
    .typed();
    let shown = d.tracker_status[0].next_announce_at.unwrap();
    assert!((shown - done.waiting[0].at).abs() < 1000, "shows {shown}");
    assert_eq!(announces.load(Ordering::SeqCst), heard);
}
