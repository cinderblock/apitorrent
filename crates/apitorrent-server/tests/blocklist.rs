//! The blocklist setting: loading, refreshing, keeping the last good list, and who sees what.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use apitorrent_auth::{ClientMeta, PasswordMode, Principal};
use apitorrent_core::Core;
use apitorrent_server::AuthMode;
use apitorrent_types::auth::{CreateTokenRequest, Role, TokenScope};
use apitorrent_types::blocklist::{BlocklistSettings, BlocklistStatus};
use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceRole};

use common::{AuthFixture, PASSWORD, Req, app, core, send};

/// A web server answering every request with what `answer` holds: a status line and a body.
async fn web(answer: Arc<Mutex<(&'static str, &'static str)>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (status, body) = *answer.lock().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await;
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://{addr}/list.p2p?pin=1234")
}

async fn set(core: &Core, source: &str, enabled: bool) {
    let mut s = core.settings();
    s.blocklist = BlocklistSettings {
        enabled,
        source: source.into(),
        refresh_hours: 24,
    };
    core.set_settings(s).await.unwrap();
}

/// The status once no refresh is under way and `ok` accepts it.
async fn status_when(core: &Core, ok: impl Fn(&BlocklistStatus) -> bool) -> BlocklistStatus {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let s = core.blocklist_status();
        if !s.refreshing && ok(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "still {s:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_refresh_keeps_the_last_good_list() {
    let root = tempfile::tempdir().unwrap();
    let running = core(root.path()).await;
    let answer = Arc::new(Mutex::new((
        "200 OK",
        "a:1.2.3.0-1.2.3.255\nb:5.6.7.8-5.6.7.8\n?\n",
    )));
    let url = web(answer.clone()).await;

    set(&running, &url, true).await;
    let good = status_when(&running, |s| s.ranges > 0).await;
    assert_eq!((good.ranges, good.skipped, good.error), (2, 1, None));
    assert!(good.next_refresh_at > good.updated_at);
    let mut updated_at = good.updated_at;

    // An error, and a page that isn't a list.
    for bad in [
        ("503 Service Unavailable", ""),
        ("200 OK", "<html>sign in</html>"),
    ] {
        *answer.lock().unwrap() = bad;
        running.refresh_blocklist().unwrap();
        let s = status_when(&running, |s| s.error.is_some()).await;
        assert_eq!((s.ranges, s.updated_at), (2, updated_at));
        let error = s.error.unwrap();
        assert!(!error.contains("1234"), "{error}");
        // A good answer clears the error, for the next round.
        *answer.lock().unwrap() = ("200 OK", "1.2.3.0/24\n5.6.7.8\n");
        running.refresh_blocklist().unwrap();
        updated_at = status_when(&running, |s| s.error.is_none())
            .await
            .updated_at;
    }

    // A new source that doesn't load: the old list stays, and the status says so.
    set(&running, &format!("{}/none", missing(root.path())), true).await;
    let s = status_when(&running, |s| s.error.is_some()).await;
    assert_eq!(s.ranges, 2);
    assert!(s.from_earlier_source);

    // Still there after a restart, though the source still fails.
    running.shutdown().await.unwrap();
    drop(running);
    let again = core(root.path()).await;
    assert_eq!(again.blocklist_status().ranges, 2);

    // Off: nothing is blocked, and nothing can be refreshed. On: back from the cache.
    set(&again, "", false).await;
    status_when(&again, |s| s.ranges == 0).await;
    assert!(again.refresh_blocklist().is_err());
    set(&again, &missing(root.path()), true).await;
    status_when(&again, |s| s.ranges == 2).await;
    again.shutdown().await.unwrap();
}

/// A full path with nothing at it.
fn missing(root: &Path) -> String {
    root.join("no-such-list").display().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fixed_list_stays_beside_the_settings_list() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let fixed = root.path().join("fixed.dat");
    std::fs::write(&fixed, "001.001.001.000 - 001.001.001.255 , 000 , x\n").unwrap();
    core.load_fixed_blocklist(&fixed).await.unwrap();
    let file = root.path().join("list.txt");
    std::fs::write(&file, "2.2.2.2\n3.3.3.3\n").unwrap();
    set(&core, &file.display().to_string(), true).await;
    let s = status_when(&core, |s| s.ranges == 2).await;
    assert_eq!(s.fixed_ranges, 1);
    set(&core, "", false).await;
    let s = status_when(&core, |s| s.ranges == 0).await;
    assert_eq!(s.fixed_ranges, 1);
    assert!(
        core.load_fixed_blocklist(Path::new(&missing(root.path())))
            .await
            .is_err()
    );
    core.shutdown().await.unwrap();
}

/// Full API tokens of a server admin and of a user who isn't one.
fn tokens(f: &AuthFixture) -> (String, String) {
    let meta = ClientMeta::default();
    let signed_in = |secret: &str| f.auth.authenticate_session(secret).unwrap().unwrap();
    let token = |p: &Principal| {
        let req = CreateTokenRequest {
            name: "t".into(),
            scope: TokenScope::Full,
            expires_in_days: None,
        };
        f.auth.create_token(p, &req, &meta).unwrap().token
    };
    let s = f
        .auth
        .setup_with_password(&f.setup_token(), "admin", None, PASSWORD, &meta)
        .unwrap();
    let admin = signed_in(&s.secret);
    let spaces = [(DEFAULT_SPACE, SpaceRole::User)];
    let link = f
        .auth
        .create_invitation(&admin, Role::User, &spaces, None, None, &meta)
        .unwrap();
    let s = f
        .auth
        .enroll_with_password(&link.secret, "una", None, PASSWORD, &meta, None)
        .unwrap();
    (token(&admin), token(&signed_in(&s.secret)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_admins_refresh_and_see_the_whole_url() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, user) = tokens(&f);
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));

    let get = async |token: &str, path: &str| -> Value {
        let resp = send(&app, Req::get(path).bearer(token)).await;
        assert_eq!(resp.status, StatusCode::OK, "{path}");
        resp.json()
    };
    let mut settings = get(&admin, "/api/v1/settings").await;
    settings["blocklist"] = json!({
        // Nothing listens there: the refresh fails at once.
        "enabled": true, "source": "http://127.0.0.1:1/list?pin=1234", "refreshHours": 0,
    });
    let put = Req::new("PUT", "/api/v1/settings");
    let resp = send(&app, put.bearer(&admin).json(&settings)).await;
    assert_eq!(resp.status, StatusCode::NO_CONTENT);

    let source = |v: &Value| v["blocklist"]["source"].as_str().unwrap().to_owned();
    assert_eq!(
        source(&get(&admin, "/api/v1/settings").await),
        "http://127.0.0.1:1/list?pin=1234"
    );
    assert_eq!(
        source(&get(&user, "/api/v1/settings").await),
        "http://127.0.0.1:1/list"
    );

    let refresh = || Req::post("/api/v1/blocklist/refresh");
    assert_eq!(
        send(&app, refresh().bearer(&user)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, refresh().bearer(&admin)).await.status,
        StatusCode::ACCEPTED
    );
    status_when(&core, |s| s.error.is_some()).await;
    let status = get(&user, "/api/v1/blocklist").await;
    assert!(!status["error"].as_str().unwrap().contains("1234"));

    settings["blocklist"]["source"] = json!("relative/list");
    let put = Req::new("PUT", "/api/v1/settings");
    let resp = send(&app, put.bearer(&admin).json(&settings)).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    core.shutdown().await.unwrap();
}
