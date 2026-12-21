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

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use apitorrent_import::remote::{AskError, Installation, Listed, Remote};
use apitorrent_import::system::{Places, Running};
use apitorrent_types::{ClientLogin, ClientReach};
use tokio::time::Instant;

use super::{ANNOUNCE_WAIT, Rechecked, STOP_TIMEOUT, TakeOver};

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
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<HashMap<String, bool>, String> {
    look_on::<I>(&I::places(), dir, ids, login).await
}

async fn look_on<I: Installation>(
    places: &Places,
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<HashMap<String, bool>, String> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    match reach::<I>(places, dir, login).await {
        Reached::NotRunning => Ok(HashMap::new()),
        Reached::Shut(install, why) => {
            let saved = stopped_by_its_files(install, dir, ids, &why).await?;
            Ok(saved.into_keys().map(|id| (id, false)).collect())
        }
        Reached::In(install, remote) => {
            let seen = listed(&remote, install, ids).await;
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
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<TakeOver, String> {
    pause_on::<I>(&I::places(), dir, ids, login).await
}

async fn pause_on<I: Installation>(
    places: &Places,
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<TakeOver, String> {
    if ids.is_empty() {
        return Ok(TakeOver::Paused);
    }
    match reach::<I>(places, dir, login).await {
        Reached::NotRunning => {
            tracing::info!(
                client = %I::KIND,
                dir = %dir.display(),
                "it isn't running with this folder; taking over"
            );
            Ok(TakeOver::NotRunning)
        }
        Reached::Shut(install, why) => {
            stopped_by_its_files(install, dir, ids, &why).await?;
            Ok(TakeOver::Paused)
        }
        Reached::In(install, remote) => {
            let done = async {
                let listed = listed(&remote, install, ids).await?;
                stop_and_wait::<I>(&remote, dir, &listed).await
            }
            .await;
            remote.close().await;
            done.map(|()| TakeOver::Paused)
        }
    }
}

/// Whether the client that owns `dir` can be asked to stop torrents, without a login.
pub async fn probe<I: Installation>(dir: &Path) -> ClientReach {
    probe_on::<I>(&I::places(), dir).await
}

async fn probe_on<I: Installation>(places: &Places, dir: &Path) -> ClientReach {
    match reach::<I>(places, dir, None).await {
        Reached::NotRunning => ClientReach::NotRunning,
        Reached::In(_, remote) => {
            remote.close().await;
            ClientReach::Ready
        }
        Reached::Shut(_, AskError::NeedsLogin) => ClientReach::NeedsLogin,
        Reached::Shut(_, why) => ClientReach::Unreachable {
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
pub async fn recheck<I: Installation>(dir: &Path, ids: &[String]) -> Result<Rechecked, String> {
    recheck_on::<I>(&I::places(), dir, ids).await
}

async fn recheck_on<I: Installation>(
    places: &Places,
    dir: &Path,
    ids: &[String],
) -> Result<Rechecked, String> {
    if ids.is_empty() {
        return Ok(Rechecked::default());
    }
    let without = |have: &dyn Fn(&String) -> bool| -> Vec<String> {
        ids.iter().filter(|id| !have(id)).cloned().collect()
    };
    match reach::<I>(places, dir, None).await {
        Reached::NotRunning => {
            let gone = matches!(
                std::fs::metadata(dir),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            );
            Ok(Rechecked::released(if gone {
                ids.to_vec()
            } else {
                Vec::new()
            }))
        }
        Reached::Shut(install, why) => {
            let saved = stopped_by_its_files(install, dir, ids, &why).await?;
            Ok(Rechecked::released(without(&|id| saved.contains_key(id))))
        }
        Reached::In(install, remote) => {
            let done = async {
                let listed = listed(&remote, install, ids).await?;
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
    In(Option<I>, I::Remote),
    /// It runs, or may, and can't be asked.
    Shut(Option<I>, AskError),
}

async fn reach<I: Installation>(
    places: &Places,
    dir: &Path,
    login: Option<&ClientLogin>,
) -> Reached<I> {
    let install = I::locate(places, dir);
    let running = I::running(places, install.as_ref(), dir);
    // At an address the user gave there is one, whatever this machine's processes say.
    let given = login
        .and_then(|l| l.url.as_deref())
        .is_some_and(|u| !u.trim().is_empty());
    let run = match running {
        Running::No if !given => return Reached::NotRunning,
        Running::Yes(p) => Some(p.run),
        Running::No | Running::Maybe => None,
    };
    match I::connect(install.as_ref(), run.as_ref(), login).await {
        Ok(remote) => Reached::In(install, remote),
        Err(e) => Reached::Shut(install, e),
    }
}

/// `ids` as the client lists them, without those it doesn't have.
///
/// # Errors
///
/// It doesn't list one that this installation's files do have: it is another client.
async fn listed<I: Installation>(
    remote: &I::Remote,
    install: Option<I>,
    ids: &[String],
) -> Result<Vec<Listed>, String> {
    let client = I::KIND;
    let listed = remote
        .torrents(ids)
        .await
        .map_err(|e| format!("couldn't ask {client} about them: {e}"))?;
    let missing: Vec<String> = ids
        .iter()
        .filter(|id| !listed.iter().any(|t| &t.id == *id))
        .cloned()
        .collect();
    if !missing.is_empty()
        && let Some(install) = install
    {
        let saved = states(install, missing).await?;
        if !saved.is_empty() {
            return Err(format!(
                "the {client} at {} doesn't have {} of these torrents, and this one's files \
                 do: it is another {client}",
                remote.address(),
                saved.len()
            ));
        }
    }
    Ok(listed)
}

/// Ask it to stop these, wait until they have, then (briefly) until their trackers have
/// heard.
async fn stop_and_wait<I: Installation>(
    remote: &I::Remote,
    dir: &Path,
    torrents: &[Listed],
) -> Result<(), String> {
    let client = I::KIND;
    let ids: Vec<String> = torrents.iter().map(|t| t.id.clone()).collect();
    if ids.is_empty() {
        return Ok(());
    }
    remote
        .stop(&ids)
        .await
        .map_err(|e| format!("{client} didn't take the request to stop them: {e}"))?;
    let running = wait_until_stopped(remote, &ids, STOP_TIMEOUT)
        .await
        .map_err(|e| format!("couldn't check that {client} stopped them: {e}"))?;
    if let Some(t) = running.first() {
        return Err(format!(
            "{client} still runs {} ({}) {}s after being asked to stop it",
            t.name,
            t.state,
            STOP_TIMEOUT.as_secs()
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
    install: Option<I>,
    dir: &Path,
    ids: &[String],
    why: &AskError,
) -> Result<HashMap<String, bool>, String> {
    // Without its torrents' folder, not finding one says nothing.
    if let Some(install) = install.filter(Installation::has_torrents) {
        let saved = states(install, ids.to_vec()).await?;
        if saved.values().all(|&stopped| stopped) {
            tracing::info!(
                client = %I::KIND,
                dir = %dir.display(),
                "it can't be asked ({why}); its files have them stopped"
            );
            return Ok(saved);
        }
    }
    Err(cannot_ask::<I>(dir, why))
}

/// Why its torrents can't be stopped, and what would help.
fn cannot_ask<I: Installation>(dir: &Path, why: &AskError) -> String {
    let (client, remote) = (I::KIND, I::REMOTE);
    let runs = format!("{client} runs with {}", dir.display());
    let otherwise = if I::SAVES_STOPS {
        format!("stop them in {client} yourself, or close it")
    } else {
        format!("or close {client}")
    };
    match why {
        AskError::Off => format!(
            "{runs}, and its {remote}, which apitorrent uses to stop torrents, is off. Turn it \
             on in {client}'s settings, {otherwise}"
        ),
        AskError::NotInstalled => format!(
            "{runs}, and its {remote}, which apitorrent uses to stop torrents, isn't \
             installed. Install it in {client}, {otherwise}"
        ),
        AskError::NeedsLogin => {
            format!("{runs}, and its {remote} asks for a login. Give it, {otherwise}")
        }
        AskError::Refused => format!(
            "{runs}, and its {remote} refused that username and password. Check them, {otherwise}"
        ),
        e => format!("{runs}, and couldn't be reached to stop them there: {e}"),
    }
}

/// [`Installation::saved_states`], off the async runtime.
async fn states<I: Installation>(
    install: I,
    ids: Vec<String>,
) -> Result<HashMap<String, bool>, String> {
    tokio::task::spawn_blocking(move || install.saved_states(&ids))
        .await
        .expect("reading a client's files panicked")
        .map_err(|e| format!("couldn't read what {} saved about them: {e}", I::KIND))
}

#[cfg(test)]
mod tests;
