//! Taking torrents over from a client that can be asked to stop them while it runs (see
//! [`super`]), whichever client it is: [`Installation`] is what differs.
//!
//! Whether it runs is told by its process, and by the lock it holds on its folder where it
//! has one. How to reach it comes from its settings, read each time and never stored. A
//! login the user gives is used for that one request.
//!
//! "Stopped" is the client's own answer, polled after it was asked. When it can't be asked
//! (its remote control is off, or wants a login nobody gave), its files answer: these
//! clients save a torrent as stopped as soon as it is, so one saved as stopped isn't
//! running. That is how a start here after the take-over needs no login, and how torrents
//! the user stopped there by hand can be taken over without one. Anything else is an error,
//! never a take-over.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use apitorrent_import::remote::{AskError, Installation, Listed, Remote};
use apitorrent_import::system::Running;
use apitorrent_types::{ClientLogin, ClientReach};
use tokio::time::Instant;

use super::{ANNOUNCE_WAIT, Host, Rechecked, STOP_TIMEOUT, TakeOver};

/// How long the announces of torrents just stopped get to start.
const ANNOUNCE_SETTLE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(500);

/// Which of `ids` the client that owns `dir` runs, and which it has stopped. None when it
/// isn't running.
///
/// # Errors
///
/// As [`pause`], which can't stop them then either.
pub async fn look<I: Installation>(
    host: &Host,
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<HashMap<String, bool>, Text> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    match reach::<I>(host, dir, login).await? {
        Reached::NotRunning => Ok(HashMap::new()),
        Reached::Shut(why) => {
            let saved = stopped_by_its_files::<I>(host, dir, ids, &why).await?;
            Ok(saved.into_keys().map(|id| (id, false)).collect())
        }
        Reached::In(remote) => {
            let seen = listed::<I>(host, &remote, dir, ids).await;
            remote.close().await;
            Ok(seen?.into_iter().map(|t| (t.id, !t.stopped)).collect())
        }
    }
}

/// Stop `ids` in the client that owns `dir`, and wait until they have stopped.
///
/// # Errors
///
/// A message for the user: the client runs, and neither it nor its files say that they
/// have stopped. The caller must then leave its copies stopped.
pub async fn pause<I: Installation>(
    host: &Host,
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<TakeOver, Text> {
    if ids.is_empty() {
        return Ok(TakeOver::Paused);
    }
    match reach::<I>(host, dir, login).await? {
        Reached::NotRunning => {
            tracing::info!(
                client = %I::KIND,
                dir = %dir.display(),
                "it isn't running with this folder; taking over"
            );
            Ok(TakeOver::NotRunning)
        }
        Reached::Shut(why) => {
            stopped_by_its_files::<I>(host, dir, ids, &why).await?;
            Ok(TakeOver::Paused)
        }
        Reached::In(remote) => {
            let done = async {
                let listed = listed::<I>(host, &remote, dir, ids).await?;
                stop_and_wait::<I>(&remote, dir, &listed).await
            }
            .await;
            remote.close().await;
            done.map(|()| TakeOver::Paused)
        }
    }
}

/// Whether the client that owns `dir` can be asked to stop torrents, without a login.
pub async fn probe<I: Installation>(host: &Host, dir: &Path) -> ClientReach {
    match reach::<I>(host, dir, None).await {
        Err(message) => ClientReach::Unreachable { message },
        Ok(Reached::NotRunning) => ClientReach::NotRunning,
        Ok(Reached::In(remote)) => {
            remote.close().await;
            ClientReach::Ready
        }
        Ok(Reached::Shut(AskError::NeedsLogin)) => ClientReach::NeedsLogin,
        Ok(Reached::Shut(why)) => ClientReach::Unreachable {
            message: cannot_ask::<I>(dir, &why),
        },
    }
}

/// Before torrents taken over earlier start here again: make sure the client that owns
/// `dir` isn't running any of `ids`, stopping those it is where it can be asked to.
///
/// # Errors
///
/// As [`pause`]: the caller must then leave its copies stopped.
pub async fn recheck<I: Installation>(
    host: &Host,
    dir: &Path,
    ids: &[String],
) -> Result<Rechecked, Text> {
    if ids.is_empty() {
        return Ok(Rechecked::default());
    }
    let without = |have: &dyn Fn(&String) -> bool| -> Vec<String> {
        ids.iter().filter(|id| !have(id)).cloned().collect()
    };
    match reach::<I>(host, dir, None).await? {
        Reached::NotRunning => {
            let gone = host.is_here()
                && matches!(
                    std::fs::metadata(dir),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound
                );
            Ok(Rechecked::released(if gone {
                ids.to_vec()
            } else {
                Vec::new()
            }))
        }
        Reached::Shut(why) => {
            let saved = stopped_by_its_files::<I>(host, dir, ids, &why).await?;
            Ok(Rechecked::released(without(&|id| saved.contains_key(id))))
        }
        Reached::In(remote) => {
            let done = async {
                let listed = listed::<I>(host, &remote, dir, ids).await?;
                let running: Vec<Listed> = listed.iter().filter(|t| !t.stopped).cloned().collect();
                if !running.is_empty() {
                    tracing::info!(
                        client = %I::KIND,
                        dir = %dir.display(),
                        running = running.len(),
                        "it runs torrents taken over from it; stopping them there again"
                    );
                    stop_and_wait::<I>(&remote, dir, &running).await?;
                }
                Ok(Rechecked {
                    released: without(&|id| listed.iter().any(|t| &t.id == id)),
                    stopped: running.into_iter().map(|t| t.id).collect(),
                })
            }
            .await;
            remote.close().await;
            done
        }
    }
}

enum Reached<I: Installation> {
    NotRunning,
    In(I::Remote),
    /// It runs, or may, and can't be asked.
    Shut(AskError),
}

/// Get in to the client that owns `dir`, if it runs.
///
/// # Errors
///
/// Its files can't be reached.
async fn reach<I: Installation>(
    host: &Host,
    dir: &Path,
    login: Option<&ClientLogin>,
) -> Result<Reached<I>, Text> {
    // At an address the user gave there is one, whatever that machine's processes say.
    let given = login
        .and_then(|l| l.url.as_deref())
        .is_some_and(|u| !u.trim().is_empty());
    let (at, login) = (dir.to_path_buf(), login.cloned());
    let way = host
        .read(move |places| {
            let places = places(I::KIND);
            let install = I::locate(&places, &at);
            let run = match I::running(&places, install.as_ref(), &at) {
                Running::No if !given => return None,
                Running::Yes(p) => Some(p.run),
                Running::No | Running::Maybe => None,
            };
            Some(I::way(install.as_ref(), run.as_ref(), login.as_ref()))
        })
        .await?;
    let way = match way {
        None => return Ok(Reached::NotRunning),
        Some(Err(e)) => return Ok(Reached::Shut(e)),
        Some(Ok(way)) => way,
    };
    Ok(match I::connect(&host.line(), way).await {
        Ok(remote) => Reached::In(remote),
        Err(e) => Reached::Shut(e),
    })
}

/// `ids` as the client lists them, without those it doesn't have.
///
/// # Errors
///
/// It doesn't list one that this installation's files do have: it is another client.
async fn listed<I: Installation>(
    host: &Host,
    remote: &I::Remote,
    dir: &Path,
    ids: &[String],
) -> Result<Vec<Listed>, Text> {
    let client = I::KIND;
    let listed = remote
        .torrents(ids)
        .await
        .map_err(|e| text!("couldn't ask {client} about them", client; e))?;
    let missing: Vec<String> = ids
        .iter()
        .filter(|id| !listed.iter().any(|t| &t.id == *id))
        .cloned()
        .collect();
    if !missing.is_empty()
        && let Some(saved) = states::<I>(host, dir, missing).await?
        && !saved.is_empty()
    {
        return Err(text!(
            "the {client} at {address} doesn't have {saved} of these torrents, but the files they were imported from do: it is another {client}",
            client,
            address = remote.address(),
            saved = saved.len()
        ));
    }
    Ok(listed)
}

/// Ask it to stop these, wait until they have, then (briefly) until their trackers have
/// heard.
async fn stop_and_wait<I: Installation>(
    remote: &I::Remote,
    dir: &Path,
    torrents: &[Listed],
) -> Result<(), Text> {
    let client = I::KIND;
    let ids: Vec<String> = torrents.iter().map(|t| t.id.clone()).collect();
    if ids.is_empty() {
        return Ok(());
    }
    remote
        .stop(&ids)
        .await
        .map_err(|e| text!("{client} didn't take the request to stop them", client; e))?;
    let running = wait_until_stopped(remote, &ids, STOP_TIMEOUT)
        .await
        .map_err(|e| text!("couldn't check that {client} stopped them", client; e))?;
    if let Some(t) = running.first() {
        return Err(text!(
            "{client} still runs {name} ({state}) {seconds}s after being asked to stop it",
            client,
            name = t.name,
            state = t.state,
            seconds = STOP_TIMEOUT.as_secs()
        ));
    }
    // Its `stopped` goes before apitorrent's `started`: one client quits, then another
    // starts. A tracker that never answers only delays the take-over. Torrents that were
    // stopped already have nothing to tell.
    let told: Vec<String> = torrents
        .iter()
        .filter(|t| !t.stopped)
        .map(|t| t.id.clone())
        .collect();
    if !told.is_empty() {
        match wait_until_announced(remote, told, ANNOUNCE_SETTLE, ANNOUNCE_WAIT).await {
            Ok(0) => {}
            Ok(waiting) => tracing::warn!(
                %client,
                dir = %dir.display(),
                waiting,
                "its trackers didn't answer its stop in {}s; taking over anyway",
                ANNOUNCE_WAIT.as_secs()
            ),
            Err(e) => tracing::warn!(
                %client,
                dir = %dir.display(),
                "couldn't check that it told its trackers it stopped ({e}); taking over anyway"
            ),
        }
    }
    tracing::info!(
        %client,
        dir = %dir.display(),
        stopped = ids.len(),
        "stopped there to take over"
    );
    Ok(())
}

/// Wait until these have stopped, by the client's own account. Returns those that haven't
/// in time.
async fn wait_until_stopped<R: Remote>(
    remote: &R,
    ids: &[String],
    limit: Duration,
) -> Result<Vec<Listed>, AskError> {
    let until = Instant::now() + limit;
    loop {
        let mut running = remote.torrents(ids).await?;
        running.retain(|t| !t.stopped);
        if running.is_empty() || Instant::now() >= until {
            return Ok(running);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Wait until no tracker of these is being told anything: first `settle`, for the announces
/// to start, then up to `limit` in all. Returns how many still are.
async fn wait_until_announced<R: Remote>(
    remote: &R,
    mut ids: Vec<String>,
    settle: Duration,
    limit: Duration,
) -> Result<usize, AskError> {
    let until = Instant::now() + limit;
    tokio::time::sleep(settle).await;
    loop {
        ids = remote.announcing(&ids, until).await?;
        if ids.is_empty() || Instant::now() >= until {
            return Ok(ids.len());
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Without asking it: whether all of `ids` are stopped by what it saved. Returns what it
/// saved; one it doesn't have isn't in there.
async fn stopped_by_its_files<I: Installation>(
    host: &Host,
    dir: &Path,
    ids: &[String],
    why: &AskError,
) -> Result<HashMap<String, bool>, Text> {
    if let Some(saved) = states::<I>(host, dir, ids.to_vec()).await?
        && saved.values().all(|&stopped| stopped)
    {
        tracing::info!(
            client = %I::KIND,
            dir = %dir.display(),
            "it can't be asked ({why}); its files have them stopped"
        );
        return Ok(saved);
    }
    Err(cannot_ask::<I>(dir, why))
}

/// Why its torrents can't be stopped, and what would help.
fn cannot_ask<I: Installation>(dir: &Path, why: &AskError) -> Text {
    let (client, remote) = (I::KIND, I::remote());
    let problem = match why {
        AskError::Off => text!(
            "To stop its torrents, apitorrent needs its {remote}, and that is off. Turn it on in \
             {client}'s settings.",
            remote,
            client
        ),
        AskError::NotInstalled => text!(
            "To stop its torrents, apitorrent needs its {remote}, and that isn't installed. \
             Install it in {client}.",
            remote,
            client
        ),
        AskError::NeedsLogin => text!("Its {remote} asks for a login. Enter it.", remote),
        AskError::Refused => text!(
            "Its {remote} refused that username and password. Check them.",
            remote
        ),
        e => text!(
            "It couldn't be reached to stop them there: {why}.",
            why = e.text()
        ),
    };
    let dir = dir.display();
    if I::SAVES_STOPS {
        text!(
            "{client} runs with {dir}. {problem} Or stop them in {client} yourself, or close it.",
            client,
            dir,
            problem
        )
    } else {
        text!(
            "{client} runs with {dir}. {problem} Or close {client}.",
            client,
            dir,
            problem
        )
    }
}

/// What the installation at `dir` saved about these now ([`Installation::saved_states`]).
/// `None` without one, or without its torrents' folder: then not finding one says nothing.
async fn states<I: Installation>(
    host: &Host,
    dir: &Path,
    ids: Vec<String>,
) -> Result<Option<HashMap<String, bool>>, Text> {
    let dir = dir.to_path_buf();
    host.read(move |places| {
        I::locate(&places(I::KIND), &dir)
            .filter(Installation::has_torrents)
            .map(|install| install.saved_states(&ids))
            .transpose()
    })
    .await?
    .map_err(|e| text!("couldn't read what {kind} saved about them", kind = I::KIND; e))
}

#[cfg(test)]
mod tests;
