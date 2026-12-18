//! qBittorrent: asking it, through its Web API, to stop what apitorrent takes over (see
//! [`super`]).
//!
//! Whether it runs is told by its process and by the lock file it holds in its config
//! directory. Where its Web UI listens, its certificate (pinned) and its API key come from
//! its settings, read each time and never stored. A login the user gives is used for that
//! one request.
//!
//! "Stopped" is qBittorrent's own answer, polled after it was asked. When it can't be asked
//! (its Web UI is off, or wants a login nobody gave), its files answer: it saves a torrent
//! as stopped as soon as it is, so one saved as stopped isn't running. That is how a start
//! here after the take-over needs no login, and how torrents the user stopped there by hand
//! can be taken over without one. Anything else is an error, never a take-over.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use super::{ANNOUNCE_WAIT, STOP_TIMEOUT, TakeOver};
use apitorrent_import::qbittorrent::discover;
use apitorrent_import::qbittorrent::web::{Listed, Web, WebError};
use apitorrent_import::qbittorrent::{Install, saved_states};
use apitorrent_import::system::{Places, Running};
use apitorrent_types::{ClientLogin, ClientReach};

/// How long the announces of torrents just stopped get to start.
const ANNOUNCE_SETTLE: Duration = Duration::from_secs(2);

/// Stop `ids` in the qBittorrent that owns `dir`, and wait until they have stopped.
///
/// # Errors
///
/// A message for the user: qBittorrent runs, and neither its Web API nor its files say that
/// they have stopped. The caller must then leave its copies stopped.
pub async fn pause(
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<TakeOver, String> {
    pause_on(&discover::places(), dir, ids, login).await
}

async fn pause_on(
    places: &Places,
    dir: &Path,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<TakeOver, String> {
    if ids.is_empty() {
        return Ok(TakeOver::Paused);
    }
    match reach(places, dir, login).await {
        Reached::NotRunning => {
            tracing::info!(
                dir = %dir.display(),
                "no qBittorrent runs with this folder; taking over"
            );
            Ok(TakeOver::NotRunning)
        }
        Reached::Shut(install, why) => {
            stopped_by_its_files(install, dir, ids, &why).await?;
            Ok(TakeOver::Paused)
        }
        Reached::Web(install, web) => {
            let done = async {
                let listed = listed(&web, install, ids).await?;
                stop_and_wait(&web, dir, &listed).await
            }
            .await;
            web.close().await;
            done.map(|()| TakeOver::Paused)
        }
    }
}

/// Whether the qBittorrent that owns `dir` can be asked to stop torrents, without a login.
pub async fn probe(dir: &Path) -> ClientReach {
    probe_on(&discover::places(), dir).await
}

async fn probe_on(places: &Places, dir: &Path) -> ClientReach {
    match reach(places, dir, None).await {
        Reached::NotRunning => ClientReach::NotRunning,
        Reached::Web(_, web) => {
            web.close().await;
            ClientReach::Ready
        }
        Reached::Shut(_, WebError::NeedsLogin) => ClientReach::NeedsLogin,
        Reached::Shut(_, why) => ClientReach::Unreachable {
            message: cannot_ask(dir, &why),
        },
    }
}

/// Before torrents taken over earlier start here again: make sure the qBittorrent that owns
/// `dir` isn't running any of `ids`, stopping those it is where it can be asked to.
///
/// Returns the ids it has let go of for good: those it no longer has, or all of them when
/// its folder is gone. One that isn't running releases nothing: it may start again.
///
/// # Errors
///
/// As [`pause`]: the caller must then leave its copies stopped.
pub async fn recheck(dir: &Path, ids: &[String]) -> Result<Vec<String>, String> {
    recheck_on(&discover::places(), dir, ids).await
}

async fn recheck_on(places: &Places, dir: &Path, ids: &[String]) -> Result<Vec<String>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let without = |have: &dyn Fn(&String) -> bool| -> Vec<String> {
        ids.iter().filter(|id| !have(id)).cloned().collect()
    };
    match reach(places, dir, None).await {
        Reached::NotRunning => {
            let gone = matches!(
                std::fs::metadata(dir),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            );
            Ok(if gone { ids.to_vec() } else { Vec::new() })
        }
        Reached::Shut(install, why) => {
            let saved = stopped_by_its_files(install, dir, ids, &why).await?;
            Ok(without(&|id| saved.contains_key(id)))
        }
        Reached::Web(install, web) => {
            let done = async {
                let listed = listed(&web, install, ids).await?;
                let running: Vec<Listed> =
                    listed.iter().filter(|t| !t.is_stopped()).cloned().collect();
                if !running.is_empty() {
                    tracing::info!(
                        dir = %dir.display(),
                        running = running.len(),
                        "qBittorrent runs torrents taken over from it; stopping them there again"
                    );
                    stop_and_wait(&web, dir, &running).await?;
                }
                Ok(without(&|id| listed.iter().any(|t| &t.id == id)))
            }
            .await;
            web.close().await;
            done
        }
    }
}

enum Reached {
    NotRunning,
    Web(Option<Install>, Web),
    /// It runs, or may, and its Web API can't be used.
    Shut(Option<Install>, WebError),
}

async fn reach(places: &Places, dir: &Path, login: Option<&ClientLogin>) -> Reached {
    let install = Install::locate(dir);
    let running = match &install {
        Some(i) => i.running(places),
        None => discover::running(places, dir),
    };
    // At an address the user gave there is one, whatever this machine's processes say.
    let given = login
        .and_then(|l| l.url.as_deref())
        .is_some_and(|u| !u.trim().is_empty());
    let run = match running {
        Running::No if !given => return Reached::NotRunning,
        Running::Yes(p) => Some(p.run),
        Running::No | Running::Maybe => None,
    };
    match Web::connect(install.as_ref(), run.as_ref(), login).await {
        Ok(web) => Reached::Web(install, web),
        Err(e) => Reached::Shut(install, e),
    }
}

/// `ids` as qBittorrent lists them, without those it doesn't have.
///
/// # Errors
///
/// It doesn't list one that this installation's files do have: it is another qBittorrent.
async fn listed(
    web: &Web,
    install: Option<Install>,
    ids: &[String],
) -> Result<Vec<Listed>, String> {
    let listed = web
        .torrents(ids)
        .await
        .map_err(|e| format!("couldn't ask qBittorrent about them: {e}"))?;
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
                "the qBittorrent at {} doesn't have {} of these torrents, and this one's files \
                 do: it is another qBittorrent",
                web.address(),
                saved.len()
            ));
        }
    }
    Ok(listed)
}

/// Ask it to stop these, wait until they have, then (briefly) until their trackers have
/// heard.
async fn stop_and_wait(web: &Web, dir: &Path, torrents: &[Listed]) -> Result<(), String> {
    let ids: Vec<String> = torrents.iter().map(|t| t.id.clone()).collect();
    if ids.is_empty() {
        return Ok(());
    }
    web.stop(&ids)
        .await
        .map_err(|e| format!("qBittorrent didn't take the request to stop them: {e}"))?;
    let running = web
        .wait_until_stopped(&ids, STOP_TIMEOUT)
        .await
        .map_err(|e| format!("couldn't check that qBittorrent stopped them: {e}"))?;
    if let Some(t) = running.first() {
        return Err(format!(
            "qBittorrent still runs {} ({}) {}s after being asked to stop it",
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
        .filter(|t| !t.is_stopped())
        .map(|t| t.id.clone())
        .collect();
    if !told.is_empty() {
        match web
            .wait_until_announced(&told, ANNOUNCE_SETTLE, ANNOUNCE_WAIT)
            .await
        {
            Ok(0) => {}
            Ok(waiting) => tracing::warn!(
                dir = %dir.display(),
                waiting,
                "qBittorrent's trackers didn't answer its stop in {}s; taking over anyway",
                ANNOUNCE_WAIT.as_secs()
            ),
            Err(e) => tracing::warn!(
                dir = %dir.display(),
                "couldn't check that qBittorrent told its trackers it stopped ({e}); taking \
                 over anyway"
            ),
        }
    }
    tracing::info!(
        dir = %dir.display(),
        stopped = ids.len(),
        "stopped in qBittorrent to take over"
    );
    Ok(())
}

/// Without its Web API: whether all of `ids` are stopped by what it saved. Returns what it
/// saved; one it doesn't have isn't in there.
async fn stopped_by_its_files(
    install: Option<Install>,
    dir: &Path,
    ids: &[String],
    why: &WebError,
) -> Result<HashMap<String, bool>, String> {
    // Without its torrents' folder, not finding one says nothing.
    if let Some(install) = install.filter(|i| i.data.is_some()) {
        let saved = states(install, ids.to_vec()).await?;
        if saved.values().all(|&stopped| stopped) {
            tracing::info!(
                dir = %dir.display(),
                "qBittorrent's Web API can't be used ({why}); its files have them stopped"
            );
            return Ok(saved);
        }
    }
    Err(cannot_ask(dir, why))
}

/// Why its torrents can't be stopped, and what would help.
fn cannot_ask(dir: &Path, why: &WebError) -> String {
    let runs = format!("qBittorrent runs with {}", dir.display());
    let otherwise = "stop them in qBittorrent yourself, or close it";
    match why {
        WebError::Off => format!(
            "{runs}, and its Web UI, which apitorrent stops them through, is off. Turn it on in \
             qBittorrent's options, {otherwise}"
        ),
        WebError::NeedsLogin => {
            format!("{runs}, and its Web UI asks for a login. Give it, {otherwise}")
        }
        WebError::Refused => format!(
            "{runs}, and its Web UI refused that username and password. Check them, {otherwise}"
        ),
        e => format!("{runs}, and couldn't be reached to stop them there: {e}"),
    }
}

/// [`saved_states`], off the async runtime: the database store is copied to be read.
async fn states(install: Install, ids: Vec<String>) -> Result<HashMap<String, bool>, String> {
    tokio::task::spawn_blocking(move || saved_states(&install, &ids))
        .await
        .expect("reading qBittorrent's files panicked")
        .map_err(|e| format!("couldn't read what qBittorrent saved about them: {e}"))
}

#[cfg(test)]
mod tests;
