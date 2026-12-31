//! The media server for the TVs on a network (DLNA).
//!
//! TVs don't sign in, so everything here keeps to what the user asked for. It is off until it
//! is turned on: before that nothing listens and nothing is announced. It has a listener of its
//! own, which has the shared media and nothing else of this server. It is for the network
//! interfaces the user chose, with a listener on each: that answers only devices on the
//! interface's own network, and only when they ask for it by its address there, so a website
//! can't reach it through a browser. What it says names no folder on the disk, and no tracker.
//!
//! [`http`] is what TVs ask, [`discovery`] is how they find it, and [`events`] tells those that
//! want to know when something changed. What they are shown comes from a [`Library`].

mod discovery;
mod events;
mod http;
mod mp4;
mod names;

use apitorrent_text::{Text, text};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use ipnet::Ipv4Net;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use apitorrent_dlna::description::path;
use apitorrent_dlna::ssdp;
use apitorrent_http::{Contents, Door, Grant, Slots, serve};
use apitorrent_media::covers::Cover;
use apitorrent_media::in_use::InUse;
use apitorrent_media::{Everything, MediaError, Own};
use apitorrent_netif::Interface;
use apitorrent_types::media::{TvNetworkStatus, TvSettings, TvState, TvStatus};

pub use mp4::{Mp4, Offers, Player};

/// How many files may be on their way to TVs at once, so that they can't take all there is.
const MOST: usize = 16;
/// Of those, how many to one device: a TV opens a few connections for one film.
const MOST_EACH: usize = 8;
/// How long TVs get to hear that it goes.
const GOODBYE: Duration = Duration::from_secs(2);

/// What TVs are shown, and how the server for them is set up. The daemon has one, and so does
/// `apitorrent-dlnad`.
pub trait Library: Clone + Send + Sync + 'static {
    /// The media it shares itself.
    type Own: Own;
    /// A file of that, open.
    type File: Contents;
    /// Whether TVs may still have it.
    type Grant: Grant;

    /// The UUID that TVs know it by.
    fn device(&self) -> impl Future<Output = Result<String, Text>> + Send;

    fn settings(&self) -> TvSettings;

    /// Whether MKV films of other servers are offered as MP4 too.
    fn mp4(&self) -> &Offers {
        static NONE: Offers = Offers::NONE;
        &NONE
    }

    /// Wait until the settings may have changed.
    fn changed(&self) -> impl Future<Output = ()> + Send;

    /// How the media server is doing now.
    fn set_status(&self, status: TvStatus);

    /// What is told that files go out.
    fn in_use(&self) -> &InUse;

    /// Goes up when what is shared changes.
    fn version(&self) -> impl Future<Output = u32> + Send;

    fn everything(&self) -> impl Future<Output = Everything<'_, Self::Own>> + Send;

    /// The cover of an entry. `name` is what the entry calls it.
    fn cover(
        &self,
        id: &str,
        name: &str,
        small: bool,
    ) -> impl Future<Output = Result<Cover, MediaError>> + Send;

    /// Open a file that it shares itself.
    fn open(&self, id: &str) -> impl Future<Output = Opened<Self>> + Send;
}

/// A file of a [`Library`], or why it can't be had.
pub type Opened<L> = Result<
    (<L as Library>::File, <L as Library>::Grant),
    <<L as Library>::File as Contents>::Error,
>;

/// An interface, and its own networks.
type Found = (Interface, Vec<(Ipv4Addr, u8)>);

/// Why the media server ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    ForGood,
    /// It restarts. TVs aren't told that it goes: some would leave its folders, and what plays.
    BackSoon,
}

/// Where and as what it is there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    on: SocketAddrV4,
    /// The interface's networks at that address.
    networks: Vec<Ipv4Net>,
    name: String,
}

impl Place {
    /// `None` while the interface isn't there, or has no address.
    fn find(s: &TvSettings, interface: &str, all: &[Found]) -> Option<Self> {
        let (i, networks) = all.iter().find(|(i, _)| i.up && i.is(interface))?;
        let ip = i.pick_v4(None)?;
        let name = s.name.trim();
        Some(Self {
            on: SocketAddrV4::new(ip, s.port),
            networks: networks
                .iter()
                .filter(|(a, _)| *a == ip)
                .filter_map(|(a, prefix)| Ipv4Net::new(*a, *prefix).ok())
                .collect(),
            name: if name.is_empty() { "apitorrent" } else { name }.to_owned(),
        })
    }

    /// Whether an address is on the interface's own network.
    fn has(&self, ip: Ipv4Addr) -> bool {
        self.networks.iter().any(|n| n.contains(&ip))
    }
}

/// The media server on one network, while it is there.
struct Running {
    place: Place,
    door: Door,
    discovery: JoinHandle<()>,
    events: JoinHandle<()>,
    leave: oneshot::Sender<()>,
    stop: watch::Sender<bool>,
}

impl Running {
    async fn start(library: &impl Library, place: Place, slots: Slots) -> Result<Self, Text> {
        let device = library.device().await?;
        let (mut door, incoming) = Door::new(None);
        let on = SocketAddr::V4(place.on);
        let opened = door.open_now(on, &[]).map_err(|e| e.text())?;
        let server = ssdp::Server {
            id: device.clone(),
            location: format!("http://{opened}{}", path::DEVICE),
        };
        let sockets = discovery::Sockets::open(*place.on.ip()).map_err(|e| {
            text!(
                "TVs can't find it, because port {port} can't be used",
                port = ssdp::PORT;
                e
            )
        })?;
        let subscribers = events::Subscribers::new(*place.on.ip());
        let app = http::router(http::Tv {
            library: library.clone(),
            on: opened,
            place: place.clone(),
            device,
            slots,
            subscribers: subscribers.clone(),
            plans: mp4::Plans::default(),
            players: http::Players::default(),
        });
        let (stop, mut stopped) = watch::channel(false);
        tokio::spawn(async move {
            let until = async move {
                let _ = stopped.wait_for(|s| *s).await;
            };
            if let Err(e) = serve(incoming, app, until).await {
                tracing::error!(error = %e, "the media server for TVs stopped");
            }
        });
        let (leave, left) = oneshot::channel();
        tracing::info!(addr = %opened, "the media server for TVs is on");
        Ok(Self {
            discovery: tokio::spawn(discovery::run(sockets, server, place.clone(), left)),
            events: tokio::spawn(events::follow(subscribers, library.clone())),
            place,
            door,
            leave,
            stop,
        })
    }

    /// End everything, what is being played too. Say goodbye first, unless it is back soon.
    async fn stop(mut self, leaving: Leaving) {
        self.events.abort();
        match leaving {
            Leaving::ForGood => {
                let _ = self.leave.send(());
                if tokio::time::timeout(GOODBYE, &mut self.discovery)
                    .await
                    .is_err()
                {
                    self.discovery.abort();
                }
                self.door.close_for_good();
            }
            Leaving::BackSoon => {
                self.discovery.abort();
                self.door.close();
            }
        }
        // Connections are kept only as long as their address is.
        self.door.keep(Vec::new());
        let _ = self.stop.send(true);
        // They notice before the door goes.
        tokio::task::yield_now().await;
        tracing::info!(addr = %self.place.on, "the media server for TVs is off");
    }
}

/// Run the media server for TVs as the settings say, until `shutdown` resolves.
///
/// It follows the settings and its network interfaces: while one has no address, or the port is
/// taken there, it waits and tries again. The other networks aren't affected.
pub async fn serve_tvs(library: impl Library, shutdown: impl Future<Output = Leaving> + Send) {
    let mut shutdown = std::pin::pin!(shutdown);
    let mut running: Vec<Running> = Vec::new();
    // All networks share them, so that more networks don't take more of the connection.
    let slots = Slots::new(library.in_use(), MOST, MOST_EACH);
    let mut told = TvStatus::default();
    let leaving = loop {
        let settings = library.settings();
        let wanted: Vec<(&str, Option<Place>)> = if settings.enabled {
            let all = tokio::task::spawn_blocking(apitorrent_netif::with_networks).await;
            let all = all.expect("reading the network interfaces panicked");
            let names = settings.interfaces().into_iter();
            names
                .map(|name| (name, Place::find(&settings, name, &all)))
                .collect()
        } else {
            Vec::new()
        };
        let (stay, go): (Vec<_>, Vec<_>) = std::mem::take(&mut running)
            .into_iter()
            .partition(|r| wanted.iter().any(|(_, p)| p.as_ref() == Some(&r.place)));
        running = stay;
        for r in go {
            r.stop(Leaving::ForGood).await;
        }
        let mut networks = Vec::with_capacity(wanted.len());
        for (name, place) in wanted {
            let mut now = TvNetworkStatus {
                interface: name.to_owned(),
                state: TvState::NoNetwork,
                ..TvNetworkStatus::default()
            };
            if let Some(place) = place {
                now.public = apitorrent_netif::is_public((*place.on.ip()).into());
                // It is there already if it stayed, or if two names mean one interface.
                if !running.iter().any(|r| r.place == place) {
                    match Running::start(&library, place.clone(), slots.clone()).await {
                        Ok(r) => running.push(r),
                        Err(e) => now.problem = Some(e),
                    }
                }
                if now.problem.is_some() {
                    now.state = TvState::Failed;
                } else {
                    now.state = TvState::On;
                    now.address = Some(place.on.to_string());
                }
            }
            networks.push(now);
        }
        let first = networks.first().cloned().unwrap_or_default();
        let status = TvStatus {
            state: first.state,
            address: first.address,
            public: first.public,
            problem: first.problem,
            playing: u32::try_from(slots.holders()).unwrap_or(u32::MAX),
            networks,
        };
        if status != told {
            for n in &status.networks {
                if let Some(p) = &n.problem
                    && !told.networks.contains(n)
                {
                    tracing::warn!(interface = %n.interface, problem = %p, "the media server for TVs can't start; trying again");
                }
            }
            library.set_status(status.clone());
            told = status;
        }
        let look_again = async {
            if settings.enabled {
                tokio::time::sleep(apitorrent_netif::WATCH_EVERY).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            leaving = &mut shutdown => break leaving,
            () = library.changed() => {}
            () = look_again => {}
        }
    };
    for r in running {
        r.stop(leaving).await;
    }
    library.set_status(TvStatus::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_network_has_its_own_place() {
        let all: Vec<Found> = apitorrent_netif::with_networks();
        let (own, _) = all
            .iter()
            .find(|(i, _)| i.loopback && i.up)
            .expect("a loopback interface");
        let s = TvSettings {
            interface: own.name.clone(),
            more_interfaces: vec![" ".into(), own.name.clone(), "no such interface".into()],
            ..TvSettings::default()
        };
        assert_eq!(s.interfaces(), [own.name.as_str(), "no such interface"]);
        let here = Place::find(&s, &own.name, &all).unwrap();
        assert!(here.has(Ipv4Addr::LOCALHOST) && !here.has(Ipv4Addr::new(192, 0, 2, 1)));
        assert_eq!(Place::find(&s, "no such interface", &all), None);
    }
}
