//! What the server says is in the language that the request asks for.

mod common;

use axum::http::StatusCode;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;

use common::{AuthFixture, Req, app, core, send};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_error_is_in_the_readers_language() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let ask = |language: Option<&str>| {
        let req = Req::get("/api/v1/torrents");
        let req = match language {
            Some(l) => req.header("accept-language", l),
            None => req,
        };
        send(&app, req)
    };

    // A script asks for no language: plain English, and the same code as everyone.
    let plain = ask(None).await;
    assert_eq!(plain.status, StatusCode::UNAUTHORIZED);
    let (plain_code, plain_message) = (
        plain.json()["code"].clone(),
        plain.json()["message"].clone(),
    );
    assert!(plain_message.as_str().unwrap().is_ascii());

    let mut seen = vec![plain_message.clone()];
    for tag in ["de", "es", "fr", "pt-BR", "ru", "ar", "zh-Hans"] {
        let answer = ask(Some(tag)).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        let body = answer.json();
        assert_eq!(body["code"], plain_code);
        assert!(!seen.contains(&body["message"]), "{tag}: {body}");
        seen.push(body["message"].clone());
        let vary = answer.headers.get_all("vary").iter();
        assert!(vary.into_iter().any(|v| v == "accept-language"), "{tag}");
    }

    // One we don't have.
    assert_eq!(ask(Some("tlh")).await.json()["message"], plain_message);
}
