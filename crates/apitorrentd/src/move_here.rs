//! `apitorrentd import <client> --from USER@HOST`: move torrents here from a client on another
//! machine, over SSH.

use std::path::{Path, PathBuf};
use std::time::Duration;

use apitorrent_core::Core;
use apitorrent_types::moves::{
    ConnectMachineAnswer, ConnectMachineRequest, Move, MoveRequest, MoveState, RemoteMachine,
    ResumeMoveRequest,
};
use apitorrent_types::spaces::{CreateSpaceRequest, SpaceId, SpaceSettings};
use apitorrent_types::{ClientKind, ClientLogin, ImportFilter, ImportOptions, JobOutcome};
use clap::Args;

/// The other machine, for a client that isn't on this one.
#[derive(Debug, Args)]
pub struct FromArgs {
    /// Move the torrents here from this machine, over SSH: `me@old-box`, or
    /// `me@old-box:2222`. `--config` is a folder there. One at a time, each is copied and
    /// checked while it keeps running there, then stops there and moves here (those that were
    /// running start once apitorrentd does). Run the same command again to continue a move
    /// that was stopped.
    #[arg(
        long,
        value_name = "USER@HOST[:PORT]",
        value_parser = machine,
        conflicts_with_all = ["map", "paused", "dry_run"]
    )]
    from: Option<RemoteMachine>,
    /// The folder here for the files (default: the space's download folder). The
    /// subfolders they have on the other machine are kept.
    #[arg(long, value_name = "DIR", requires = "from")]
    to: Option<PathBuf>,
    /// The other machine's SSH key, as `ssh-keygen -lf` shows it. Without it, the key is
    /// printed for you to check, and nothing else is done.
    #[arg(long, value_name = "SHA256:...", requires = "from")]
    fingerprint: Option<String>,
    /// A file with the SSH password on its first line. apitorrent doesn't store the
    /// password. Without it, apitorrent makes a login key for that machine and prints the
    /// line to add there.
    #[arg(long, value_name = "FILE", requires = "from")]
    ssh_password_file: Option<PathBuf>,
}

/// `user@host[:port]`, with an IPv6 address in brackets.
fn machine(s: &str) -> Result<RemoteMachine, String> {
    let wrong = || "it looks like USER@HOST or USER@HOST:PORT".to_owned();
    let (username, at) = s.rsplit_once('@').ok_or_else(wrong)?;
    let (host, port) = if let Some(rest) = at.strip_prefix('[') {
        let (host, rest) = rest.split_once(']').ok_or_else(wrong)?;
        (host, rest.strip_prefix(':').filter(|p| !p.is_empty()))
    } else {
        match at.split_once(':') {
            Some((_, port)) if port.contains(':') => (at, None),
            Some((host, port)) => (host, Some(port)),
            None => (at, None),
        }
    };
    if username.is_empty() || host.is_empty() {
        return Err(wrong());
    }
    Ok(RemoteMachine {
        host: host.to_owned(),
        port: port.map_or(Ok(22), |p| p.parse().map_err(|_| wrong()))?,
        username: username.to_owned(),
    })
}

/// What to move.
pub struct What {
    pub client: ClientKind,
    /// The client's config directory, there.
    pub config_dir: String,
    pub space: String,
    pub filter: ImportFilter,
    pub options: ImportOptions,
    pub login: Option<ClientLogin>,
}

impl FromArgs {
    pub fn is_set(&self) -> bool {
        self.from.is_some()
    }

    /// Move them; returns what to print at the end.
    ///
    /// # Errors
    ///
    /// Why it couldn't, or what is left to do first.
    pub async fn run(&self, core: &Core, what: What) -> Result<String, String> {
        let target = self.from.clone().expect("only called with --from");
        let connection = self.connect(core, &target, &what.space).await?;
        let space = space(core, &what.space).await?;

        let unfinished = core.moves(space).await.map_err(|e| e.to_string())?;
        let unfinished = unfinished.into_iter().find(|m| {
            m.machine == target
                && m.client == what.client
                && m.config_dir == what.config_dir
                && m.torrents.iter().any(|t| t.state != MoveState::Here)
        });
        let started = if let Some(m) = unfinished {
            println!("Continuing the move to {}.", m.destination);
            let req = ResumeMoveRequest {
                connection,
                login: what.login,
                retry: true,
            };
            core.resume_move(space, m.id, req).await
        } else {
            let to = self.to.clone().unwrap_or_else(|| core.download_dir(space));
            let to = std::path::absolute(&to).map_err(|e| format!("{}: {e}", to.display()))?;
            let req = MoveRequest {
                connection,
                config_dir: what.config_dir,
                destination: to.to_string_lossy().into_owned(),
                filter: what.filter,
                options: what.options,
                login: what.login,
            };
            core.start_move(space, what.client, req).await
        };
        let m = started.map_err(|e| e.to_string())?;
        println!(
            "{} torrents move here one at a time. Each keeps running on {} until its files are \
             copied and checked here.",
            m.torrents.len(),
            m.machine.host
        );
        follow(core, space, &m).await
    }

    /// Sign in; returns the connection's id.
    async fn connect(
        &self,
        core: &Core,
        target: &RemoteMachine,
        slug: &str,
    ) -> Result<String, String> {
        let space = space(core, slug).await?;
        let password = self.ssh_password_file.as_deref().map(first_line);
        let password = password.transpose()?;
        let no_password = password.is_none();
        if no_password && self.fingerprint.is_some() {
            // Made now, so there is one to be refused.
            core.machine_key(space, target)
                .await
                .map_err(|e| e.to_string())?;
        }
        let req = ConnectMachineRequest {
            machine: target.clone(),
            // Nothing is sent before the machine's key was confirmed.
            password: password.or_else(|| self.fingerprint.is_none().then(String::new)),
            fingerprint: self.fingerprint.clone(),
        };
        let answer = core
            .connect_machine(space, req)
            .await
            .map_err(|e| e.to_string())?;
        match answer {
            ConnectMachineAnswer::Connected { connection } => Ok(connection.id),
            ConnectMachineAnswer::NewHost { fingerprint } => Err(format!(
                "{}'s SSH key is {fingerprint}.\nCheck that it is the right machine, then run \
                 this again with --fingerprint {fingerprint}",
                target.host
            )),
            ConnectMachineAnswer::Refused { message } if no_password => {
                let key = core.machine_key(space, target).await;
                let key = key.map_err(|e| e.to_string())?;
                Err(format!(
                    "{target}: {message}\nTo let apitorrent in, add this line to \
                     ~/.ssh/authorized_keys there, then run this again. It allows reading files \
                     and reaching the client there, and no commands:\n\n{}\n\nOr give a \
                     password with --ssh-password-file.",
                    key.authorized_line
                ))
            }
            ConnectMachineAnswer::ChangedHost { message, .. }
            | ConnectMachineAnswer::Refused { message }
            | ConnectMachineAnswer::Unreachable { message } => Err(format!("{target}: {message}")),
        }
    }
}

fn first_line(file: &Path) -> Result<String, String> {
    let text =
        std::fs::read_to_string(file).map_err(|e| format!("reading {}: {e}", file.display()))?;
    Ok(text.lines().next().unwrap_or_default().to_owned())
}

/// The space with that slug, made if there is none.
async fn space(core: &Core, slug: &str) -> Result<SpaceId, String> {
    if let Some(s) = core.spaces().into_iter().find(|s| s.slug == slug) {
        return Ok(s.id);
    }
    let made = core.create_space(CreateSpaceRequest {
        slug: slug.to_owned(),
        name: slug.to_owned(),
        description: String::new(),
        settings: SpaceSettings::default(),
    });
    made.await.map(|s| s.id).map_err(|e| e.to_string())
}

/// Print what happens until it ends, or Ctrl+C.
async fn follow(core: &Core, space: SpaceId, m: &Move) -> Result<String, String> {
    let get = || async {
        let m = core.get_move(space, m.id).await;
        m.map_err(|e| e.to_string())
    };
    let job = m.job;
    let mut told = vec![false; m.torrents.len()];
    let mut asked_to_stop = false;
    loop {
        // Read before the torrents, so nothing is missed.
        let outcome = job
            .and_then(|id| core.job(space, id).ok())
            .map(|j| j.outcome);
        let now = get().await?;
        for (t, told) in now.torrents.iter().zip(&mut told) {
            let line = match (t.state, &t.reason) {
                (MoveState::Here, _) if t.ran == Some(true) => {
                    "here, and runs once apitorrentd does".to_owned()
                }
                (MoveState::Here, _) => "here, stopped as it was there".to_owned(),
                (MoveState::Failed, Some(why)) if t.stopped_there => {
                    format!(
                        "NOT MOVED, and stopped there: {why}. Run this again to retry, or start \
                         it there"
                    )
                }
                (MoveState::Failed, Some(why)) => format!("not moved: {why}"),
                _ => continue,
            };
            if !std::mem::replace(told, true) {
                println!("{}: {line}", t.name);
            }
        }
        match outcome {
            Some(None) => {}
            Some(Some(JobOutcome::Failed { message })) => return Err(message.to_string()),
            _ => return Ok(summary(&now)),
        }
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(500)) => {}
            _ = tokio::signal::ctrl_c(), if !asked_to_stop => {
                asked_to_stop = true;
                eprintln!("Stopping. Run the same command again to continue.");
                if let Some(id) = job {
                    core.cancel_job(space, id).map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

fn summary(m: &Move) -> String {
    let count = |state| m.torrents.iter().filter(|t| t.state == state).count();
    let here = count(MoveState::Here);
    let left = m.torrents.len() - here;
    let still = if left > 0 {
        let are = if left == 1 { "is" } else { "are" };
        format!(" {left} {are} still on {}.", m.machine.host)
    } else {
        String::new()
    };
    let runs = if here > 0 {
        " Those that were running start once apitorrentd does."
    } else {
        ""
    };
    let all = m.torrents.len();
    format!("{here} of {all} are here.{still}{runs}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machines_are_read_as_ssh_writes_them() {
        let is = |s: &str, username: &str, host: &str, port| {
            let m = machine(s).unwrap();
            assert_eq!(
                (m.username.as_str(), m.host.as_str(), m.port),
                (username, host, port)
            );
        };
        is("me@old-box", "me", "old-box", 22);
        is("me@old-box:2222", "me", "old-box", 2222);
        is("me@x@old-box", "me@x", "old-box", 22);
        is("me@[2001:db8::1]:23", "me", "2001:db8::1", 23);
        is("me@2001:db8::1", "me", "2001:db8::1", 22);
        for wrong in ["old-box", "@old-box", "me@", "me@old-box:x", "me@[::1"] {
            assert!(machine(wrong).is_err(), "{wrong}");
        }
    }
}
