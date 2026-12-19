//! The clients torrents can be imported from, behind one interface: read what a client has
//! ([`load`]), find its installations ([`discover`]), and take its torrents over
//! ([`pause`], [`recheck`]). Everything else in the core works on an [`ImportOrigin`] and
//! the neutral types of `apitorrent-import`, whichever client they came from.
//!
//! # One owner at a time
//!
//! An imported torrent's files are the other client's files. While that client is running
//! and has the torrent active, apitorrent leaves its copy stopped; it runs it only after
//! [`pause`] has paused the other copy and seen it stop, or found that the client isn't
//! running. The rule is kept in three places: the import (a torrent it would start is taken
//! over first, or imported paused), resuming an imported torrent here, and the bulk "take
//! over" action.
//!
//! After the take-over, every start here asks again ([`recheck`]): someone may have resumed
//! the torrent there since. One the client still runs is paused there first, the same way.
//! The asking stops for good once the client no longer has the torrent, or its config
//! directory is gone.
//!
//! "Stopped" is the client's own answer, polled after the pause: asking is not enough. Then
//! its trackers get [`ANNOUNCE_WAIT`] to hear its `stopped`, so a tracker sees one client
//! quit before another starts. The other client's totals stay out of announces: the engine
//! reports only bytes moved since its own `started`.
//!
//! "Not running" needs two things: nothing answers, *and* no process of that client uses
//! that config directory. A client that runs but can't be reached is an error, never a
//! take-over.
//!
//! # Running there, running here
//!
//! What a take-over starts here is what the client was running: [`look`] says which, before
//! anything is stopped.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use apitorrent_import::{
    ClientSettings, ClientState, Found, Which, biglybt, qbittorrent as qbt, rtorrent, transmission,
    utorrent,
};
use apitorrent_types::{ClientKind, ClientLogin, ClientReach, ImportOrigin};

mod closed;
mod deluge;
mod remote;

/// How long a client gets to stop the torrents it was asked to pause.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the client's trackers get to answer its `stopped` before apitorrent starts
/// anyway: the engine's own wait between a `stopped` and the next `started`
/// (`announce::STOP_WAIT`).
const ANNOUNCE_WAIT: Duration = Duration::from_secs(20);

/// How taking over went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TakeOver {
    /// The client paused them (or no longer had them) and they have stopped.
    Paused,
    /// The client isn't running with that config directory (or the directory is gone):
    /// nothing else runs them.
    NotRunning,
}

/// Read everything the client has. Writes nothing.
///
/// # Errors
///
/// A message for the user: the directory isn't that client's, or can't be read.
pub fn load(origin: &ImportOrigin) -> Result<ClientState, String> {
    load_some(origin, Which::All)
}

/// [`load`], with only some of its torrents.
///
/// # Errors
///
/// As [`load`].
pub fn load_some(origin: &ImportOrigin, which: Which<'_>) -> Result<ClientState, String> {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => apitorrent_deluge::load_some(dir, which).map_err(|e| e.to_string()),
        ClientKind::Qbittorrent => qbt::load_some(dir, which).map_err(|e| e.to_string()),
        ClientKind::Transmission => transmission::load_some(dir, which).map_err(|e| e.to_string()),
        ClientKind::Rtorrent => rtorrent::load_some(dir, which).map_err(|e| e.to_string()),
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            utorrent::load_some(kind, dir, which).map_err(|e| e.to_string())
        }
        kind @ (ClientKind::Biglybt | ClientKind::Vuze) => {
            biglybt::load_some(kind, dir, which).map_err(|e| e.to_string())
        }
    }
}

/// The client's settings as a new installation has them, for telling which were changed.
#[must_use]
pub fn default_settings(client: ClientKind) -> ClientSettings {
    match client {
        ClientKind::Deluge => apitorrent_deluge::default_settings(),
        ClientKind::Qbittorrent => qbt::default_settings(),
        ClientKind::Transmission => transmission::default_settings(),
        ClientKind::Rtorrent => rtorrent::default_settings(),
        ClientKind::Utorrent | ClientKind::Bittorrent => utorrent::default_settings(),
        ClientKind::Biglybt | ClientKind::Vuze => biglybt::default_settings(),
    }
}

/// Every client's installations on this machine, running ones first.
#[must_use]
pub fn discover() -> Vec<Found> {
    let mut found: Vec<Found> = ClientKind::ALL
        .iter()
        .flat_map(|client| match client {
            ClientKind::Deluge => {
                use apitorrent_deluge::discover::{discover, places};
                discover(&places())
            }
            ClientKind::Qbittorrent => qbt::discover::discover(&qbt::discover::places()),
            ClientKind::Transmission => {
                use transmission::discover::{discover, places};
                discover(&places())
            }
            ClientKind::Rtorrent => {
                use rtorrent::discover::{discover, places};
                discover(&places())
            }
            &kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
                use utorrent::discover::{discover, places};
                discover(kind, &places(kind))
            }
            &kind @ (ClientKind::Biglybt | ClientKind::Vuze) => {
                use biglybt::discover::{discover, places};
                discover(kind, &places(kind))
            }
        })
        .collect();
    // Stable: each client's own order stands, in `ClientKind::ALL`'s order.
    found.sort_by_key(|f| !f.running);
    found
}

/// Whether the client that owns `origin` could be asked to [`pause`] torrents now, without a
/// login. Changes nothing there.
pub async fn probe(origin: &ImportOrigin) -> ClientReach {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::probe(dir).await,
        ClientKind::Qbittorrent => remote::probe::<qbt::Install>(dir).await,
        ClientKind::Transmission => remote::probe::<transmission::Install>(dir).await,
        ClientKind::Rtorrent => remote::probe::<rtorrent::Install>(dir).await,
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => closed::probe(kind, dir),
        ClientKind::Biglybt => remote::probe::<biglybt::Biglybt>(dir).await,
        ClientKind::Vuze => remote::probe::<biglybt::Vuze>(dir).await,
    }
}

/// Which of `ids` (the client's own ids) the client that owns `origin` runs now, queued ones
/// too, and which it has stopped. Those it doesn't have aren't in the answer, and none are
/// when it isn't running: then its files say ([`load_some`]). Changes nothing there.
///
/// # Errors
///
/// As [`pause`], which can't stop them then either.
pub async fn look(
    origin: &ImportOrigin,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<HashMap<String, bool>, String> {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::look(dir, ids).await,
        ClientKind::Qbittorrent => remote::look::<qbt::Install>(dir, ids, login).await,
        ClientKind::Transmission => remote::look::<transmission::Install>(dir, ids, login).await,
        ClientKind::Rtorrent => remote::look::<rtorrent::Install>(dir, ids, login).await,
        // Closed, or it has none of them.
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            closed::pause(kind, dir, ids).await.map(|_| HashMap::new())
        }
        ClientKind::Biglybt => remote::look::<biglybt::Biglybt>(dir, ids, login).await,
        ClientKind::Vuze => remote::look::<biglybt::Vuze>(dir, ids, login).await,
    }
}

/// Which of `ids` the client goes on with until it is closed, even when asked to stop them.
/// Leave these out of a [`pause`], or it fails for the others too.
///
/// `BiglyBT`'s plugin doesn't pass a stop on to a magnet link that is still without its
/// metadata.
pub async fn until_closed(origin: &ImportOrigin, ids: &[String]) -> HashSet<String> {
    if !matches!(origin.client, ClientKind::Biglybt | ClientKind::Vuze) || ids.is_empty() {
        return HashSet::new();
    }
    let (origin, ids) = (origin.clone(), ids.iter().cloned().collect());
    tokio::task::spawn_blocking(move || match load_some(&origin, Which::These(&ids)) {
        Ok(state) => state
            .torrents
            .into_iter()
            .filter(|t| t.magnet.is_some())
            .map(|t| t.id)
            .collect(),
        Err(e) => {
            tracing::warn!(client = %origin.client, dir = %origin.config_dir, error = %e, "couldn't read which are magnet links");
            HashSet::new()
        }
    })
    .await
    .expect("reading a client's files panicked")
}

/// Why one of those [`until_closed`] doesn't start here yet.
#[must_use]
pub fn still_fetching(client: ClientKind) -> String {
    format!(
        "{client} is still fetching this magnet link's metadata. Resume it here once {client} \
         has the metadata or is closed"
    )
}

/// Pause `ids` (the client's own ids) in the client that owns `origin`, and wait until they
/// have stopped. `login` is for the clients that ask for one; it is used here and forgotten.
///
/// # Errors
///
/// A message for the user: the client is running but couldn't be reached properly (wrong
/// certificate, login refused, a timeout) or didn't stop them in time. The caller must then
/// leave its copies stopped.
pub async fn pause(
    origin: &ImportOrigin,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<TakeOver, String> {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::pause(dir, ids).await,
        ClientKind::Qbittorrent => remote::pause::<qbt::Install>(dir, ids, login).await,
        ClientKind::Transmission => remote::pause::<transmission::Install>(dir, ids, login).await,
        ClientKind::Rtorrent => remote::pause::<rtorrent::Install>(dir, ids, login).await,
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            closed::pause(kind, dir, ids).await
        }
        ClientKind::Biglybt => remote::pause::<biglybt::Biglybt>(dir, ids, login).await,
        ClientKind::Vuze => remote::pause::<biglybt::Vuze>(dir, ids, login).await,
    }
}

/// What [`recheck`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rechecked {
    /// The ids the client has let go of for good: those it no longer has, or all of them when
    /// its config directory is gone. A client that isn't running releases nothing: it may
    /// start again.
    pub released: Vec<String>,
    /// Those it was running again, and has stopped now.
    pub stopped: Vec<String>,
}

impl Rechecked {
    /// It let go of these, and ran none.
    fn released(ids: Vec<String>) -> Self {
        Self {
            released: ids,
            stopped: Vec::new(),
        }
    }
}

/// Before a torrent taken over earlier starts here again: make sure the client that owns
/// `origin` isn't running any of `ids` (its own ids), pausing those it is, as [`pause`]
/// does. Torrents it already has stopped cost one question.
///
/// # Errors
///
/// As [`pause`]: the caller must then leave its copies stopped.
pub async fn recheck(origin: &ImportOrigin, ids: &[String]) -> Result<Rechecked, String> {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::recheck(dir, ids).await,
        ClientKind::Qbittorrent => remote::recheck::<qbt::Install>(dir, ids).await,
        ClientKind::Transmission => remote::recheck::<transmission::Install>(dir, ids).await,
        ClientKind::Rtorrent => remote::recheck::<rtorrent::Install>(dir, ids).await,
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => closed::recheck(kind, dir, ids)
            .await
            .map(Rechecked::released),
        ClientKind::Biglybt => remote::recheck::<biglybt::Biglybt>(dir, ids).await,
        ClientKind::Vuze => remote::recheck::<biglybt::Vuze>(dir, ids).await,
    }
}
