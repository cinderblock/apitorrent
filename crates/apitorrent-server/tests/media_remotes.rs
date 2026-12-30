//! Who gets this server's shared media, and how much of it.

mod common;

use axum::http::StatusCode;
use http_body_util::BodyExt as _;
use tower::ServiceExt as _;

use apitorrent_types::media::{MediaPage, MediaRemote, MediaSettings};

use common::files::*;
use common::tv::*;
use common::{Req, send};

const FILM: usize = 20_000_000;

async fn remotes(s: &Server) -> Vec<MediaRemote> {
    let r = send(&s.app, Req::get("/api/v1/media/remotes").bearer(&s.token)).await;
    assert_eq!(r.status, StatusCode::OK);
    r.typed()
}

/// The first film among the shared media, as another server looks for it.
async fn film(s: &Server, token: &str) -> String {
    let mut at = "/api/v1/media/shared".to_owned();
    loop {
        let r = send(&s.app, Req::get(&at).bearer(token)).await;
        let page: MediaPage = r.typed();
        let video = |e: &&apitorrent_types::media::MediaEntry| e.size == Some(FILM as u64);
        if let Some(e) = page.entries.iter().find(video) {
            return format!("/api/v1/media/shared/{}/content", e.id);
        }
        at = format!("/api/v1/media/shared?in={}", page.entries[0].id);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_goes_to_a_computer_is_counted_until_its_token_is_revoked() {
    let (s, _) = Server::with(&[("film.mkv", data(FILM, 1))]).await;
    let media = MediaSettings {
        shared: everything(),
        ..MediaSettings::default()
    };
    set(&s.core, media).await;
    assert!(remotes(&s).await.is_empty());
    let token = media_token(&s);
    let [new] = &remotes(&s).await[..] else {
        panic!("one token");
    };
    assert_eq!((new.name.as_str(), new.yours), ("home", true));
    assert_eq!((new.last_used_at, new.transfers, new.total), (None, 0, 0));

    let film = film(&s, &token).await;
    let part = Req::get(&film)
        .bearer(&token)
        .header("range", "bytes=0-999");
    assert_eq!(send(&s.app, part).await.status, StatusCode::PARTIAL_CONTENT);
    let now = remotes(&s).await.remove(0);
    assert_eq!((now.transfers, now.last_day, now.total), (0, 1000, 1000));
    assert!(now.last_used_at.is_some());

    let request = Req::get(&film).bearer(&token).build();
    let mut body = s.app.clone().oneshot(request).await.unwrap().into_body();
    let mut got = body
        .frame()
        .await
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap()
        .len();
    let now = remotes(&s).await.remove(0);
    assert_eq!((now.transfers, now.total), (1, 1000 + got as u64));

    // Nobody else learns of it, and least of all another computer.
    let r = send(&s.app, Req::get("/api/v1/media/remotes").bearer(&token)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let auth = &s.auth.auth;
    auth.revoke_token(
        &s.admin(),
        &now.token,
        &apitorrent_auth::ClientMeta::default(),
    )
    .unwrap();
    assert!(remotes(&s).await.is_empty());
    let ended = loop {
        match body.frame().await {
            Some(Ok(f)) => got += f.into_data().unwrap().len(),
            other => break other,
        }
    };
    assert!(matches!(ended, Some(Err(_))), "it is cut off");
    assert!(got < FILM / 2, "{got}");
}
