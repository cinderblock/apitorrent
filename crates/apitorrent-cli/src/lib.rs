//! The `apitorrent` command: control an apitorrent server, on this computer or another.
//!
//! It is a client of the API like any other (see `docs/openapi.json`), and signs in as a
//! paired device or with an API token. `apitorrentd` is this command too when it is started
//! under the name `apitorrent`, so a server's own copy is always the version it runs.
//!
//! Text is for people and may change. `--json` is the API's own types, and the exit codes are
//! those of [`problem::Problem`].

mod api;
mod args;
mod item;
mod links;
mod mcp;
mod output;
mod private_file;
mod problem;
mod servers;
mod show;
mod sign_in;
mod torrents;

use std::process::ExitCode;

use clap::{CommandFactory as _, Parser as _};

pub use args::Cli;
use args::Command;
use output::Output;
use problem::Result;

/// Run the command this process was started with.
pub async fn main() -> ExitCode {
    run(Cli::parse()).await
}

/// Run a command, and say on standard error what went wrong.
pub async fn run(cli: Cli) -> ExitCode {
    match act(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            e.exit_code()
        }
    }
}

async fn act(Cli { global, command }: Cli) -> Result<()> {
    let out = Output { json: global.json };
    let api = || servers::connect(&global);
    match &command {
        Command::List(a) => show::list(&api()?, a, out).await,
        Command::Show(a) => show::one(&api()?, a, out).await,
        Command::Stats => show::stats(&api()?, out).await,
        Command::Limits(a) => show::limits(&api()?, a, out).await,
        Command::Add(a) => torrents::add(&api()?, a, out).await,
        Command::Start(a) => torrents::start(&api()?, a, out).await,
        Command::Stop(a) => torrents::stop(&api()?, a, out).await,
        Command::Recheck(a) => torrents::recheck(&api()?, a, out).await,
        Command::Announce(a) => torrents::announce(&api()?, a, out).await,
        Command::Remove(a) => torrents::remove(&api()?, a, out).await,
        Command::Move(a) => torrents::relocate(&api()?, a, out).await,
        Command::Label(a) => torrents::label(&api()?, a, out).await,
        Command::Tag(a) => torrents::tag(&api()?, a, out).await,
        Command::Link(a) => links::link(&api()?, a, out).await,
        Command::Mcp => mcp::serve(api()?).await,
        Command::Login(a) => sign_in::login(a, &global, out).await,
        Command::Logout(a) => sign_in::logout(a, &global, out).await,
        Command::Servers(a) => sign_in::servers(a, &global, out),
        Command::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(*shell, &mut Cli::command(), "apitorrent", &mut script);
            output::print(&String::from_utf8_lossy(&script))
        }
    }
}
