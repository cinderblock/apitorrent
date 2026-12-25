//! Shows the folder while the setting says so, and says how that goes.

use apitorrent_text::Text;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use apitorrent_core::Core;
use apitorrent_types::read_only_folder::{
    ReadOnlyFolder, ReadOnlyFolderProblem as Problem, ReadOnlyFolderState as State,
    ReadOnlyFolderStatus as Status,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::fuse::{MountError, Mounted, mount};

/// How often a folder that couldn't be shown is tried again, and one that is shown is looked
/// after: someone may have unmounted it.
const AGAIN: Duration = Duration::from_secs(30);

/// Follows the setting for as long as it runs.
#[derive(Debug)]
pub struct Keeper {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Keeper {
    /// Must be called on the runtime that `core` lives on.
    #[must_use]
    pub fn start(core: Core) -> Self {
        // At once, so that nobody is told that it can't be done here.
        say(&core, State::Changing, None);
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(keep(core, stopped));
        Self { stop, task }
    }

    /// Unmount the folder, if it is shown. To be called before the core stops, which answers
    /// whoever still reads in it.
    pub async fn stop(self) {
        let _ = self.stop.send(());
        if let Err(e) = self.task.await {
            tracing::error!(error = %e, "the read-only folder's task failed");
        }
    }
}

fn say(core: &Core, state: State, failed: Option<(Problem, Text)>) {
    let (problem, error) = failed.unzip();
    core.set_read_only_folder_status(Status {
        supported: true,
        state,
        problem,
        error,
    });
}

async fn keep(core: Core, mut stopped: oneshot::Receiver<()>) {
    let mut shown: Option<(ReadOnlyFolder, Mounted)> = None;
    // What was in the log already.
    let mut logged: Option<Text> = None;
    loop {
        let wanted = Some(core.settings().read_only_folder).filter(|f| f.enabled);
        let over = shown.take_if(|(f, m)| Some(&*f) != wanted.as_ref() || m.ended());
        if let Some((_, mounted)) = over {
            unmount(mounted).await;
        }
        match wanted {
            None => {
                logged = None;
                say(&core, State::Off, None);
            }
            Some(_) if shown.is_some() => say(&core, State::On, None),
            Some(f) => match show(&core, &f).await {
                Ok(mounted) => {
                    tracing::info!(folder = %f.path, "finished files are in the read-only folder");
                    logged = None;
                    shown = Some((f, mounted));
                    say(&core, State::On, None);
                }
                Err(e) => {
                    let why = e.text();
                    if logged.as_ref() != Some(&why) {
                        tracing::warn!(folder = %f.path, error = %why, "could not show the read-only folder");
                        logged = Some(why.clone());
                    }
                    say(&core, State::Failed, Some((problem(&e, f.everyone), why)));
                }
            },
        }
        tokio::select! {
            () = core.read_only_folder_setting_changed() => {}
            () = tokio::time::sleep(AGAIN) => {}
            _ = &mut stopped => break,
        }
    }
    if let Some((_, mounted)) = shown {
        unmount(mounted).await;
    }
}

/// It blocks, and what is asked in the meantime is answered on this runtime.
async fn show(core: &Core, f: &ReadOnlyFolder) -> Result<Mounted, MountError> {
    let (core, f) = (core.clone(), f.clone());
    let shown = move || mount(core, Path::new(&f.path), f.everyone);
    let done = tokio::task::spawn_blocking(shown).await;
    done.expect("mounting panicked")
}

async fn unmount(mounted: Mounted) {
    let _ = tokio::task::spawn_blocking(move || drop(mounted)).await;
}

/// What stands in the way, as far as it can be told.
fn problem(e: &MountError, everyone: bool) -> Problem {
    let e = match e {
        MountError::Folder(_) => return Problem::Folder,
        MountError::NotEmpty => return Problem::NotEmpty,
        MountError::Leftover(_) => return Problem::Other,
        MountError::Mount(e) => e,
    };
    let root = rustix::process::geteuid().is_root();
    if !Path::new("/dev/fuse").exists() || (!root && e.kind() == ErrorKind::NotFound) {
        return Problem::NoFuse;
    }
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    if (root && e.kind() == ErrorKind::PermissionDenied) || (!root && no_new_privileges(&status)) {
        return Problem::NotAllowed;
    }
    let conf = std::fs::read_to_string("/etc/fuse.conf").unwrap_or_default();
    if !root && everyone && !allows_other(&conf) {
        return Problem::EveryoneNotAllowed;
    }
    Problem::Other
}

/// `/proc/self/status` says that helpers such as `fusermount3` gain no rights.
fn no_new_privileges(status: &str) -> bool {
    let line = status.lines().find_map(|l| l.strip_prefix("NoNewPrivs:"));
    line.is_some_and(|v| v.trim() == "1")
}

/// `/etc/fuse.conf` lets users show a folder to others.
fn allows_other(conf: &str) -> bool {
    conf.lines().any(|l| l.trim() == "user_allow_other")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_system_allows() {
        assert!(no_new_privileges("Name:\tx\nNoNewPrivs:\t1\nSeccomp:\t0\n"));
        assert!(!no_new_privileges("Name:\tx\nNoNewPrivs:\t0\n"));
        assert!(!no_new_privileges(""));
        assert!(allows_other("# a comment\nuser_allow_other\n"));
        assert!(!allows_other("#user_allow_other\nmount_max = 1000\n"));
    }

    #[test]
    fn a_problem_with_the_folder_is_told_apart() {
        let missing = MountError::Folder(ErrorKind::NotFound.into());
        assert_eq!(problem(&missing, true), Problem::Folder);
        assert_eq!(problem(&MountError::NotEmpty, false), Problem::NotEmpty);
    }
}
