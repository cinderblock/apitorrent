//! `apitorrent`: control an apitorrent server from the command line.

use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    apitorrent_cli::main().await
}
