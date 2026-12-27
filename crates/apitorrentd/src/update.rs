//! Self-updates: the `update` subcommand, the updater behind `/api/v1/system/update`, and
//! the restart into a newly installed binary. The checks themselves live in
//! `apitorrent-update`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use apitorrent_core::in_use::InUse;
use apitorrent_server::{UpdateFailure, UpdateFailureKind, UpdateFuture, UpdateService};
use apitorrent_types::update::{UpdateSettings, UpdateStatus};
use apitorrent_update::restart::{RESTART_EXIT_CODE, Restart};
use apitorrent_update::{UpdateError, Updater, UpdaterConfig};

/// `apitorrentd update`.
#[derive(Debug, clap::Args)]
pub(crate) struct UpdateArgs {
    /// Only say whether a newer release exists; don't install it.
    #[arg(long)]
    check: bool,
}

/// Whether a package manager put this program here, and so replaces it: `/usr/bin` belongs to apt
/// and dnf, and `Cellar` to Homebrew. (`install.sh` uses `/opt`.)
pub(crate) fn packaged() -> bool {
    std::env::current_exe().is_ok_and(|exe| packaged_at(&exe.canonicalize().unwrap_or(exe)))
}

fn packaged_at(exe: &Path) -> bool {
    cfg!(unix)
        && (exe.starts_with("/usr/bin") || exe.components().any(|c| c.as_os_str() == "Cellar"))
}

/// The updater for this binary, or `None` (logged) if it can't run here.
pub(crate) fn updater(data_dir: PathBuf) -> Option<Updater> {
    let r = UpdaterConfig::for_this_binary(data_dir).and_then(Updater::new);
    match r {
        Ok(u) => {
            if let Some(reason) = u.installs_disabled_reason() {
                tracing::info!("update installs are off: {reason}");
            }
            Some(u)
        }
        Err(e) => {
            tracing::warn!(error = %e, "self-update is unavailable");
            None
        }
    }
}

fn failure(e: &UpdateError) -> UpdateFailure {
    UpdateFailure {
        code: e.code().to_owned(),
        message: e.text(),
        kind: match e {
            UpdateError::Busy | UpdateError::NothingWaiting => UpdateFailureKind::Busy,
            UpdateError::Disabled(_) => UpdateFailureKind::Disabled,
            _ => UpdateFailureKind::Failed,
        },
    }
}

/// The updater as the API server sees it.
#[derive(Debug, Clone)]
struct Service {
    updater: Updater,
    in_use: InUse,
}

impl Service {
    /// With whether someone is what a waiting update waits for.
    fn told(&self, mut s: UpdateStatus) -> UpdateStatus {
        if let Some(w) = &mut s.waiting {
            w.in_use = self.in_use.is_open();
        }
        s
    }
}

impl UpdateService for Service {
    fn status(&self) -> UpdateStatus {
        self.told(self.updater.status())
    }

    fn check(&self) -> UpdateFuture<Result<UpdateStatus, UpdateFailure>> {
        let s = self.clone();
        Box::pin(async move {
            let status = s.updater.check().await.map_err(|e| failure(&e))?;
            Ok(s.told(status))
        })
    }

    fn install(&self) -> UpdateFuture<Result<UpdateStatus, UpdateFailure>> {
        let s = self.clone();
        Box::pin(async move {
            s.updater.install().await.map_err(|e| failure(&e))?;
            Ok(s.status())
        })
    }

    fn restart_now(&self) -> Result<UpdateStatus, UpdateFailure> {
        let status = self.updater.restart_now().map_err(|e| failure(&e))?;
        Ok(self.told(status))
    }

    fn set_settings(&self, settings: UpdateSettings) -> Result<UpdateStatus, UpdateFailure> {
        let status = self
            .updater
            .set_settings(settings)
            .map_err(|e| failure(&e))?;
        Ok(self.told(status))
    }
}

pub(crate) fn service(u: &Updater, in_use: &InUse) -> Arc<dyn UpdateService> {
    Arc::new(Service {
        updater: u.clone(),
        in_use: in_use.clone(),
    })
}

/// Restart into an installed update when nobody is watching or downloading a file.
pub(crate) fn restart_when_quiet(u: &Updater, in_use: &InUse) {
    let (u, in_use) = (u.clone(), in_use.clone());
    tokio::spawn(async move {
        let mut installed = u.installed();
        let quiet = async {
            let _ = installed.wait_for(Option::is_some).await;
            in_use.quiet(tokio::time::Instant::now()).await;
        };
        u.restart_when(quiet).await;
    });
}

/// Resolves when the daemon should end to start an installed update. Never without an updater.
pub(crate) async fn restarting(u: Option<Updater>) {
    match u {
        Some(u) => u.restarting().await,
        None => std::future::pending().await,
    }
}

/// After a clean shutdown: start the new binary, if that is what the daemon ended for.
pub(crate) fn restart_if_installed(u: Option<&Updater>) -> Option<ExitCode> {
    let u = u?;
    let done = u.to_start()?;
    let exe = u.exe().to_path_buf();
    match apitorrent_update::restart::how_now() {
        Restart::Exit => {
            tracing::info!(
                version = %done.to,
                code = RESTART_EXIT_CODE,
                "exiting so systemd starts the new version"
            );
            Some(ExitCode::from(RESTART_EXIT_CODE))
        }
        Restart::Reexec => {
            let args: Vec<OsString> = std::env::args_os().skip(1).collect();
            tracing::info!(version = %done.to, exe = %exe.display(), "starting the new version");
            match apitorrent_update::restart::reexec(&exe, &args) {
                // Windows: the new process is running; this one ends.
                Ok(()) => Some(ExitCode::SUCCESS),
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        "couldn't start the new version; start apitorrentd again by hand"
                    );
                    Some(ExitCode::from(RESTART_EXIT_CODE))
                }
            }
        }
    }
}

/// `apitorrentd update [--check]`.
/// `managed`: a package manager installs updates, not this (`--no-update-check`, or [`packaged`]).
pub(crate) async fn run_cli(args: &UpdateArgs, data_dir: PathBuf, managed: bool) -> ExitCode {
    let u = match UpdaterConfig::for_this_binary(data_dir).and_then(Updater::new) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let status = match u.check().await {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let Some(latest) = &status.latest else {
        println!(
            "apitorrentd {} (there is no published release yet)",
            status.current_version
        );
        return ExitCode::SUCCESS;
    };
    if !status.available {
        println!(
            "apitorrentd {} is up to date (the latest release is {})",
            status.current_version, latest.version
        );
        return ExitCode::SUCCESS;
    }
    println!(
        "apitorrentd {} is available (this is {}): {}",
        latest.version, status.current_version, latest.url
    );
    if args.check {
        return ExitCode::SUCCESS;
    }
    if managed {
        eprintln!(
            "Can't install it here: update apitorrent the way it was installed, such as with apt, dnf, or \
             Homebrew."
        );
        return ExitCode::FAILURE;
    }
    if let Some(reason) = &status.installs_disabled_reason {
        eprintln!("Can't install it: {reason}.");
        return ExitCode::FAILURE;
    }
    match u.install().await {
        Ok(done) => {
            println!(
                "Installed apitorrentd {}. Restart the daemon to run it (under systemd: \
                 `systemctl restart apitorrentd`).",
                done.to
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("The update failed: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_package_managers_program_is_its_to_update() {
        for (exe, packaged) in [
            ("/usr/bin/apitorrentd", true),
            (
                "/opt/homebrew/Cellar/apitorrentd/0.4.0/bin/apitorrentd",
                true,
            ),
            ("/opt/apitorrent/apitorrentd", false),
            ("/usr/local/bin/apitorrentd", false),
            ("/home/me/bin/apitorrentd", false),
        ] {
            assert_eq!(packaged_at(Path::new(exe)), packaged, "{exe}");
        }
    }
}
