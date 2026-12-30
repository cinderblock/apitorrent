//! `apitorrent-dlnad`: a media server for the TVs on a network (DLNA) that shows what another
//! apitorrent server shares, and nothing else.
//!
//! It is the part of the daemon that does "Media from other servers", without the rest: no
//! torrents, API, web UI, or database. [`config`] is what it can be told, [`state`] is what it
//! keeps, [`home`] finds the home network, and [`show`] runs it.

mod address;
mod config;
mod home;
mod show;
mod size;
mod state;

use std::io::IsTerminal as _;
use std::process::ExitCode;

use clap::Parser as _;
use tracing_subscriber::EnvFilter;

use config::{Args, Config};

fn main() -> ExitCode {
    // Before the runtime starts its threads.
    apitorrent_memory::limit_pools();
    apitorrent_http::handover::take_over();
    run()
}

#[tokio::main]
async fn run() -> ExitCode {
    let args = Args::parse();
    if args.example {
        print!("{}", config::EXAMPLE);
        return ExitCode::SUCCESS;
    }
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .init();
    let started = async {
        let token = std::env::var(config::TOKEN).ok();
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let home = program.parent().ok_or("the program is in no folder")?;
        show::run(Config::read(args, token, home)?, stopped()).await
    };
    match started.await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Ctrl-C or SIGTERM. On Windows also Ctrl-Break, and when the window is closed or the user signs out:
/// Windows waits a few seconds then, in which what is kept is written down.
async fn stopped() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut s) => _ = s.recv().await,
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(windows)]
    let terminate = async {
        use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_logoff, ctrl_shutdown};
        let (Ok(mut pause), Ok(mut close), Ok(mut sign_out), Ok(mut shut_down)) =
            (ctrl_break(), ctrl_close(), ctrl_logoff(), ctrl_shutdown())
        else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = pause.recv() => {},
            _ = close.recv() => {},
            _ = sign_out.recv() => {},
            _ = shut_down.recv() => {},
        }
    };
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
