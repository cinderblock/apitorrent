//! The alternative speed limits: the switch, the schedule, and who may change them.

mod common;

use axum::http::StatusCode;
use serde_json::json;

use apitorrent_auth::PasswordMode;
use apitorrent_core::Core;
use apitorrent_server::AuthMode;
use apitorrent_types::SessionStats;
use apitorrent_types::speeds::{AltSpeeds, AltSpeedsStatus, SpeedPeriod, SpeedSchedule, Weekday};

use common::{AuthFixture, Req, app, core, send};

async fn set(core: &Core, schedule: SpeedSchedule) {
    let mut s = core.settings();
    s.download_rate = 5000;
    s.alt_speeds = AltSpeeds {
        download_rate: 1000,
        upload_rate: 0,
        schedule,
    };
    core.set_settings(s).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_switch_and_the_schedule() {
    let root = tempfile::tempdir().unwrap();
    let running = core(root.path()).await;
    let f = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let token = f.admin_token();
    let app = app(&running, AuthMode::Enabled(f.auth.clone()));
    let stats = || async {
        send(&app, Req::get("/api/v1/stats").bearer(&token))
            .await
            .typed::<SessionStats>()
            .alt_speeds
    };
    let put = |on: bool| {
        let req = Req::new("PUT", "/api/v1/alt-speeds")
            .bearer(&token)
            .json(&json!({ "on": on }));
        let app = &app;
        async move { send(app, req).await }
    };

    assert!(!stats().await.differs);
    set(&running, SpeedSchedule::default()).await;
    let s = stats().await;
    assert!(s.differs && !s.on && !s.scheduled);
    assert_eq!(s.download_rate, 1000);
    assert!(!s.time_zone.is_empty());

    // On by hand, without a schedule: it stays on, also over a restart.
    let r = put(true).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json());
    let s: AltSpeedsStatus = r.typed();
    assert!(s.on && !s.held);
    assert_eq!(s.next_change_at, None);
    let r = send(
        &app,
        Req::new("PUT", "/api/v1/alt-speeds").json(&json!({ "on": false })),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    running.shutdown().await.unwrap();
    drop(running);
    let again = core(root.path()).await;
    assert!(again.alt_speeds_status().on);

    // A schedule takes over from the switch. This one has them on all week.
    let every_day = vec![
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ];
    again.set_alt_speeds(false).await.unwrap();
    let always = SpeedSchedule {
        enabled: true,
        periods: vec![SpeedPeriod {
            days: every_day,
            start: 0,
            end: 0,
        }],
    };
    set(&again, always.clone()).await;
    let s = again.alt_speeds_status();
    assert!(s.on && s.scheduled && !s.held);
    assert_eq!(s.next_change_at, None);

    // Off by hand holds against it, until the schedule itself changes.
    let s = again.set_alt_speeds(false).await.unwrap();
    assert!(!s.on && s.held);
    set(&again, always.clone()).await;
    assert!(!again.alt_speeds_status().on);
    let mut changed = always;
    changed.periods[0].start = 60;
    changed.periods[0].end = 60;
    set(&again, changed).await;
    assert!(again.alt_speeds_status().on);

    // A time that isn't one is refused.
    let mut bad = again.settings();
    bad.alt_speeds.schedule.periods[0].end = 1440;
    assert!(again.set_settings(bad).await.is_err());
    again.shutdown().await.unwrap();
}
