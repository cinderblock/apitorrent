//! `apitorrentd ready-to-restart`: ask the running daemon whether a restart would interrupt
//! someone who is watching or downloading a file, for a script that replaces the program. It
//! reads the same settings as the daemon, as `healthcheck` does.
//!
//! The daemon answers only those who can read its data directory, where it writes a new key at
//! each start. When there is no clear answer, that is a failure of its own, never a yes.

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use apitorrent_core::in_use::local_key_file;
use apitorrent_server::{LOCAL_KEY, Listen};
use apitorrent_types::update::MayRestart;

use crate::health;
use crate::tls::TlsArgs;

/// The exit code for "not yet".
const NOT_YET: u8 = 3;

#[derive(Debug, clap::Args)]
pub(crate) struct ReadyArgs {
    /// How long the restart has been waiting, in seconds. After 24 hours, any moment when nothing
    /// is being sent will do.
    #[arg(long, value_name = "SECONDS", default_value_t = 0)]
    waited: u64,
}

async fn ask(
    args: &ReadyArgs,
    api: &[Listen],
    tls: &TlsArgs,
    data_dir: &Path,
) -> Result<MayRestart, String> {
    let file = local_key_file(data_dir);
    let key = std::fs::read_to_string(&file).map_err(|e| {
        format!(
            "{}: {e} (the running daemon is older than this command, or has another data directory)",
            file.display()
        )
    })?;
    let trust = health::trust(tls, data_dir)?;
    let mut problems = Vec::new();
    for api in health::targets(api) {
        let (client, url) = health::client(api, trust.as_ref())?;
        let url = format!("{url}/health/restart?waitedSeconds={}", args.waited);
        let answer = client.get(&url).header(LOCAL_KEY, key.trim()).send().await;
        match answer {
            Ok(r) if r.status() == reqwest::StatusCode::OK => {
                // An older daemon answers with the web UI's page.
                let body = r.bytes().await;
                let body = body.map_err(|e| format!("{url}: {}", health::error_chain(&e)))?;
                return serde_json::from_slice(&body)
                    .map_err(|_| format!("{url}: the running daemon is older than this command"));
            }
            Ok(r) => problems.push(format!("{url}: HTTP {}", r.status())),
            Err(e) => problems.push(format!("{url}: {}", health::error_chain(&e))),
        }
    }
    Err(problems.join("; "))
}

pub(crate) async fn run(
    args: &ReadyArgs,
    api: &[Listen],
    tls: &TlsArgs,
    data_dir: &Path,
) -> ExitCode {
    match ask(args, api, tls, data_dir).await {
        Ok(MayRestart::Yes) => {
            println!("ready: nobody is watching or downloading a file");
            ExitCode::SUCCESS
        }
        Ok(MayRestart::InUse) => {
            println!("not yet: someone is watching or downloading a file");
            ExitCode::from(NOT_YET)
        }
        Ok(MayRestart::JustEnded { seconds_left }) => {
            let left = Duration::from_secs(seconds_left);
            println!("not yet: ready in {left:?}, unless someone watches or downloads a file");
            ExitCode::from(NOT_YET)
        }
        Err(e) => {
            eprintln!("can't tell whether someone is watching or downloading a file: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use apitorrent_core::{Core, CoreConfig};
    use apitorrent_engine::SessionConfig;
    use clap::Parser;

    #[derive(Parser)]
    struct Flags {
        #[command(flatten)]
        ready: ReadyArgs,
        #[command(flatten)]
        tls: TlsArgs,
    }

    async fn asked(
        api: std::net::SocketAddr,
        data_dir: &Path,
        waited: &str,
    ) -> Result<MayRestart, String> {
        let f = Flags::try_parse_from(["apitorrentd", "--waited", waited]).unwrap();
        ask(&f.ready, &[api.into()], &f.tls, data_dir).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_script_hears_whether_someone_is_watching() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let core = Core::start(CoreConfig {
            data_dir: data.clone(),
            download_dir: root.path().join("downloads"),
            session: SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..SessionConfig::default()
            },
        })
        .await
        .unwrap();
        let config = apitorrent_server::ServerConfig {
            listen: vec!["127.0.0.1:0".parse().unwrap()],
            interfaces_in_settings: false,
            public_hosts: Vec::new(),
            base_paths: apitorrent_server::BasePaths::default(),
            web_ui: apitorrent_server::WebUi::None,
            auth: apitorrent_server::AuthMode::DisabledOnLoopback,
            trusted_proxies: apitorrent_server::TrustedProxies::default(),
            allow_insecure_lan: false,
            plugins: None,
            updates: None,
            space_hosts: apitorrent_server::SpaceHosts::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = listener.local_addr().unwrap();
        let app = apitorrent_server::router(core.clone(), &config);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // Without a key, and with another one, it can't tell.
        let e = asked(api, &data, "0").await.unwrap_err();
        assert!(e.contains("older than this command"), "{e}");
        let other = root.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(local_key_file(&other), "0".repeat(64)).unwrap();
        core.make_local_key().unwrap();
        let e = asked(api, &other, "0").await.unwrap_err();
        assert!(e.contains("403"), "{e}");

        // It has only just started.
        let r = asked(api, &data, "0").await.unwrap();
        assert!(
            matches!(r, MayRestart::JustEnded { seconds_left } if (500..=600).contains(&seconds_left)),
            "{r:?}"
        );
        let day = (24 * 60 * 60).to_string();
        assert_eq!(asked(api, &data, &day).await, Ok(MayRestart::Yes));
        let film = core.sending().start();
        for waited in ["0", &day] {
            assert_eq!(asked(api, &data, waited).await, Ok(MayRestart::InUse));
        }
        drop(film);
        assert_eq!(asked(api, &data, &day).await, Ok(MayRestart::Yes));
        core.shutdown().await.unwrap();

        // An older daemon has the web UI's page there, and one that isn't there says nothing.
        let old = axum::Router::new().fallback(|| async { axum::response::Html("<html></html>") });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, old).await });
        assert!(asked(api, &data, "0").await.is_err());
        server.abort();
        let _ = server.await;
        assert!(asked(api, &data, "0").await.is_err());
    }
}
