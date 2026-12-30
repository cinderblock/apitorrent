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
//! # On another machine
//!
//! A client on another machine ([`Host::other`]) is read and asked in the same way, from
//! there. Its files aren't the ones here, so once a torrent has stopped there, the client
//! isn't asked again. That it isn't running counts only when that is certain.
//!
//! # Running there, running here
//!
//! What a take-over starts here is what the client was running: [`look`] says which, before
//! anything is stopped.

use apitorrent_text::{Text, text};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use apitorrent_import::system::{Places, There};
use apitorrent_import::{
    ClientSettings, ClientState, Found, Which, biglybt, qbittorrent as qbt, rtorrent, transmission,
    utorrent,
};
use apitorrent_types::{ClientKind, ClientLogin, ClientReach, ImportOrigin};

mod closed;
mod deluge;
mod host;
mod remote;

pub use host::Host;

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

/// Where `client`'s installations can be: on this machine, or another.
fn places(client: ClientKind, there: Option<&There>) -> Places {
    use apitorrent_deluge::discover as deluge;
    match (client, there) {
        (ClientKind::Deluge, None) => deluge::places(),
        (ClientKind::Deluge, Some(t)) => deluge::places_there(t),
        (ClientKind::Qbittorrent, None) => qbt::discover::places(),
        (ClientKind::Qbittorrent, Some(t)) => qbt::discover::places_there(t),
        (ClientKind::Transmission, None) => transmission::discover::places(),
        (ClientKind::Transmission, Some(t)) => transmission::discover::places_there(t),
        (ClientKind::Rtorrent, None) => rtorrent::discover::places(),
        (ClientKind::Rtorrent, Some(t)) => rtorrent::discover::places_there(t),
        (ClientKind::Utorrent | ClientKind::Bittorrent, None) => utorrent::discover::places(client),
        (ClientKind::Utorrent | ClientKind::Bittorrent, Some(t)) => {
            utorrent::discover::places_there(client, t)
        }
        (ClientKind::Biglybt | ClientKind::Vuze, None) => biglybt::discover::places(client),
        (ClientKind::Biglybt | ClientKind::Vuze, Some(t)) => {
            biglybt::discover::places_there(client, t)
        }
    }
}

/// Read everything the client has. Writes nothing.
///
/// # Errors
///
/// A message for the user: the directory isn't that client's, or can't be read.
pub fn load(origin: &ImportOrigin) -> Result<ClientState, Text> {
    load_some(origin, Which::All)
}

/// [`load`], with only some of its torrents.
///
/// # Errors
///
/// As [`load`].
pub fn load_some(origin: &ImportOrigin, which: Which<'_>) -> Result<ClientState, Text> {
    load_on(&places(origin.client, None), origin, which)
}

/// [`load`], on any machine. With `only`, just the torrents with these ids.
pub(crate) async fn load_from(
    host: &Host,
    origin: &ImportOrigin,
    only: Option<HashSet<String>>,
) -> Result<ClientState, Text> {
    let origin = origin.clone();
    host.read(move |places| {
        let which = only.as_ref().map_or(Which::All, Which::These);
        load_on(&places(origin.client), &origin, which)
    })
    .await?
}

fn load_on(places: &Places, origin: &ImportOrigin, which: Which<'_>) -> Result<ClientState, Text> {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => {
            apitorrent_deluge::load_on(&places.files, dir, which).map_err(Text::from)
        }
        ClientKind::Qbittorrent => qbt::load_on(places, dir, which).map_err(Text::from),
        ClientKind::Transmission => transmission::load_on(places, dir, which).map_err(Text::from),
        ClientKind::Rtorrent => rtorrent::load_on(places, dir, which).map_err(Text::from),
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            utorrent::load_on(kind, places, dir, which).map_err(Text::from)
        }
        kind @ (ClientKind::Biglybt | ClientKind::Vuze) => {
            biglybt::load_on(kind, places, dir, which).map_err(Text::from)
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

/// Every client's installations on that machine, running ones first.
///
/// # Errors
///
/// A message for the user: the connection was lost.
pub async fn discover(host: &Host) -> Result<Vec<Found>, Text> {
    host.read(|places| {
        let mut found: Vec<Found> = ClientKind::ALL
            .iter()
            .flat_map(|&client| {
                let places = places(client);
                match client {
                    ClientKind::Deluge => apitorrent_deluge::discover::discover(&places),
                    ClientKind::Qbittorrent => qbt::discover::discover(&places),
                    ClientKind::Transmission => transmission::discover::discover(&places),
                    ClientKind::Rtorrent => rtorrent::discover::discover(&places),
                    ClientKind::Utorrent | ClientKind::Bittorrent => {
                        utorrent::discover::discover(client, &places)
                    }
                    ClientKind::Biglybt | ClientKind::Vuze => {
                        biglybt::discover::discover(client, &places)
                    }
                }
            })
            .collect();
        // Stable: each client's own order stands, in `ClientKind::ALL`'s order.
        found.sort_by_key(|f| !f.running);
        found
    })
    .await
}

/// Whether the client that owns `origin` could be asked to [`pause`] torrents now, without a
/// login. Changes nothing there.
pub async fn probe(host: &Host, origin: &ImportOrigin) -> ClientReach {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::probe(host, dir).await,
        ClientKind::Qbittorrent => remote::probe::<qbt::Install>(host, dir).await,
        ClientKind::Transmission => remote::probe::<transmission::Install>(host, dir).await,
        ClientKind::Rtorrent => remote::probe::<rtorrent::Install>(host, dir).await,
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            closed::probe(host, kind, dir).await
        }
        ClientKind::Biglybt => remote::probe::<biglybt::Biglybt>(host, dir).await,
        ClientKind::Vuze => remote::probe::<biglybt::Vuze>(host, dir).await,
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
    host: &Host,
    origin: &ImportOrigin,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<HashMap<String, bool>, Text> {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::look(host, dir, ids).await,
        ClientKind::Qbittorrent => remote::look::<qbt::Install>(host, dir, ids, login).await,
        ClientKind::Transmission => {
            remote::look::<transmission::Install>(host, dir, ids, login).await
        }
        ClientKind::Rtorrent => remote::look::<rtorrent::Install>(host, dir, ids, login).await,
        // Closed, or it has none of them.
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            let gone = closed::pause(host, kind, dir, ids).await;
            gone.map(|_| HashMap::new())
        }
        ClientKind::Biglybt => remote::look::<biglybt::Biglybt>(host, dir, ids, login).await,
        ClientKind::Vuze => remote::look::<biglybt::Vuze>(host, dir, ids, login).await,
    }
}

/// Which of `ids` the client goes on with until it is closed, even when asked to stop them.
/// Leave these out of a [`pause`], or it fails for the others too.
///
/// `BiglyBT`'s plugin doesn't pass a stop on to a magnet link that is still without its
/// metadata.
pub async fn until_closed(host: &Host, origin: &ImportOrigin, ids: &[String]) -> HashSet<String> {
    if !matches!(origin.client, ClientKind::Biglybt | ClientKind::Vuze) || ids.is_empty() {
        return HashSet::new();
    }
    match load_from(host, origin, Some(ids.iter().cloned().collect())).await {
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
    }
}

/// Why one of those [`until_closed`] doesn't start here yet.
#[must_use]
pub fn still_fetching(client: ClientKind) -> Text {
    text!(
        "{client} is still fetching this magnet link's metadata. Resume it here once {client} \
         has the metadata or is closed",
        client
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
    host: &Host,
    origin: &ImportOrigin,
    ids: &[String],
    login: Option<&ClientLogin>,
) -> Result<TakeOver, Text> {
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::pause(host, dir, ids).await,
        ClientKind::Qbittorrent => remote::pause::<qbt::Install>(host, dir, ids, login).await,
        ClientKind::Transmission => {
            remote::pause::<transmission::Install>(host, dir, ids, login).await
        }
        ClientKind::Rtorrent => remote::pause::<rtorrent::Install>(host, dir, ids, login).await,
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            closed::pause(host, kind, dir, ids).await
        }
        ClientKind::Biglybt => remote::pause::<biglybt::Biglybt>(host, dir, ids, login).await,
        ClientKind::Vuze => remote::pause::<biglybt::Vuze>(host, dir, ids, login).await,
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
/// does. Torrents it already has stopped cost one question. Only for a client on this
/// machine, whose files are the ones here.
///
/// # Errors
///
/// As [`pause`]: the caller must then leave its copies stopped.
pub async fn recheck(origin: &ImportOrigin, ids: &[String]) -> Result<Rechecked, Text> {
    let host = &Host::here();
    let dir = Path::new(&origin.config_dir);
    match origin.client {
        ClientKind::Deluge => deluge::recheck(host, dir, ids).await,
        ClientKind::Qbittorrent => remote::recheck::<qbt::Install>(host, dir, ids).await,
        ClientKind::Transmission => remote::recheck::<transmission::Install>(host, dir, ids).await,
        ClientKind::Rtorrent => remote::recheck::<rtorrent::Install>(host, dir, ids).await,
        kind @ (ClientKind::Utorrent | ClientKind::Bittorrent) => {
            closed::recheck(host, kind, dir, ids)
                .await
                .map(Rechecked::released)
        }
        ClientKind::Biglybt => remote::recheck::<biglybt::Biglybt>(host, dir, ids).await,
        ClientKind::Vuze => remote::recheck::<biglybt::Vuze>(host, dir, ids).await,
    }
}

/// Holds the port of [`closed_port`]: a connection from that port, and what it is connected to.
#[cfg(test)]
type HeldPort = (std::net::TcpStream, std::net::TcpListener);

/// A port on loopback that refuses connections. Keep the first value for as long as that matters:
/// it keeps the port in use, so no test running beside this one is given it. (macOS doesn't refuse
/// connections to a port that is only bound: it doesn't answer them.)
#[cfg(test)]
fn closed_port() -> (HeldPort, u16) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let held = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let port = held.local_addr().unwrap().port();
    ((held, listener), port)
}
