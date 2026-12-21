//! The log has no link to a file in it that works. A process of its own: what a log takes in is
//! decided once for all threads, so other tests would get in the way.

mod common;

use std::sync::{Arc, Mutex};

use apitorrent_auth::PasswordMode;
use apitorrent_server::AuthMode;

use common::{AuthFixture, Req, app, core, send};

#[tokio::test]
async fn links_stay_out_of_the_log() {
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Lines {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let root = tempfile::tempdir().unwrap();
    let core = core(root.path()).await;
    let auth = AuthFixture::new(root.path(), PasswordMode::Fallback, &[]);
    let app = app(&core, AuthMode::Enabled(auth.auth.clone()));
    let lines = Lines::default();
    let to = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_writer(move || to.clone())
        .finish();
    let _on = tracing::subscriber::set_default(subscriber);
    let secret = "Abcdefghijklmnopqrstuvwxyz0123456789-_ABCDE";
    send(
        &app,
        Req::get(format!("/api/v1/links/{secret}/film.mkv?a=b")),
    )
    .await;
    let log = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("/api/v1/links/<hidden>?a=b"), "{log}");
    assert!(!log.contains(secret), "{log}");
}
