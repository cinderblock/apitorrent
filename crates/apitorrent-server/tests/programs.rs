//! The programs the daemon runs can be seen by server admins, and set by nobody.

mod common;

use axum::http::StatusCode;
use serde_json::{Value, json};

use apitorrent_auth::PasswordMode;
use apitorrent_core::programs::Programs;
use apitorrent_server::AuthMode;

use common::{AuthFixture, Req, app, core, send};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admins_see_the_programs_and_nobody_sets_them() {
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let (admin, user) = f.admin_and_user();
    let app = app(&core, AuthMode::Enabled(f.auth.clone()));
    let path = "/api/v1/programs";
    let seen = async || -> Value {
        let resp = send(&app, Req::get(path).bearer(&admin)).await;
        assert_eq!(resp.status, StatusCode::OK);
        resp.json()
    };

    let none = json!({ "onAdded": null, "onFinished": null });
    assert_eq!(seen().await, none);
    let resp = send(&app, Req::get(path).bearer(&user)).await;
    assert_eq!(resp.status, StatusCode::FORBIDDEN);

    // No way in: the route only reads, and the settings have no such field.
    let wanted = json!({ "onAdded": "/bin/sh", "onFinished": "/bin/sh" });
    for method in ["PUT", "POST", "PATCH", "DELETE"] {
        let resp = send(&app, Req::new(method, path).bearer(&admin).json(&wanted)).await;
        assert_eq!(resp.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
    let settings = Req::get("/api/v1/settings").bearer(&admin);
    let mut settings: Value = send(&app, settings).await.json();
    assert!(!settings.to_string().contains("onFinished"));
    settings["programs"] = wanted.clone();
    settings["onAdded"] = json!("/bin/sh");
    settings["onFinished"] = json!("/bin/sh");
    let put = Req::new("PUT", "/api/v1/settings").bearer(&admin);
    send(&app, put.json(&settings)).await;
    assert_eq!(seen().await, none);

    // The daemon sets them. The arguments may hold a password, so they aren't shown.
    let me = std::env::current_exe().unwrap().display().to_string();
    core.run_programs(Programs {
        on_added: None,
        on_finished: Some(json!([me, "--token=hunter2"]).to_string().parse().unwrap()),
    });
    assert_eq!(seen().await, json!({ "onAdded": null, "onFinished": me }));
    core.shutdown().await.unwrap();
}
