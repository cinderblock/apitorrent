//! `GET /transfer`: a space's totals and history for its members, the whole server's for
//! server admins.

mod common;

use axum::http::StatusCode;

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;
use apitorrent_types::transfer::TransferHistory;

use common::{AuthFixture, Req, app, core, send};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_sees_what_was_transferred() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, member) = f.admin_and_user();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let get = |query: &str, token: &str| {
        let uri = format!("/api/v1/transfer?{query}");
        send(&app, Req::get(uri).bearer(token))
    };

    for range in ["day", "week", "month", "year", "all"] {
        for query in [
            format!("range={range}&zone=America/Los_Angeles"),
            format!("range={range}&server=true&zone=Asia/Calcutta"),
            format!("range={range}"),
        ] {
            let r = get(&query, &admin).await;
            assert_eq!(r.status, StatusCode::OK, "{query}: {}", r.json());
            let h: TransferHistory = r.typed();
            assert_eq!((h.totals.downloaded, h.totals.uploaded), (0, 0));
            assert!(h.totals.since > 0 && h.totals.since <= h.until);
            assert!(h.from <= h.until, "{query}");
            // Counting only just began, so there is one stretch, or two across a border.
            assert!((1..=2).contains(&h.starts.len()), "{query}: {h:?}");
            assert_eq!(h.starts.len(), h.downloaded.len());
            assert_eq!(h.starts.len(), h.uploaded.len());
        }
    }

    // A member sees their space, not the server.
    assert_eq!(get("range=day", &member).await.status, StatusCode::OK);
    let r = get("range=day&server=true", &member).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = send(&app, Req::get("/api/v1/transfer?range=day")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    for wrong in ["range=decade", "", "range=year&zone=Mars/Olympus"] {
        let r = get(wrong, &admin).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{wrong}");
    }
    core.shutdown().await.unwrap();
}
