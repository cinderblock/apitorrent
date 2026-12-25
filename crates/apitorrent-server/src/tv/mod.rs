//! The media server for the TVs on a network (DLNA).
//!
//! TVs don't sign in, so everything here keeps to what the user asked for. It is off until it
//! is turned on: before that nothing listens and nothing is announced. It has a listener of its
//! own, which has the shared media and nothing else of this server. It is for one network
//! interface: it answers only devices on that interface's own network, and only when they ask
//! for it by its address, so a website can't reach it through a browser there. What it says
//! names no file, folder, tracker, or torrent.
//!
//! [`http`] is what TVs ask, [`discovery`] is how they find it, and [`events`] tells those that
//! want to know when something changed.

mod discovery;
mod events;
mod http;

use apitorrent_text::{Text, text};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use ipnet::Ipv4Net;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use apitorrent_core::Core;
use apitorrent_dlna::description::path;
use apitorrent_dlna::ssdp;
use apitorrent_netif::Interface;
use apitorrent_types::media::{TvSettings, TvState, TvStatus};

use crate::content_routes::Slots;
use crate::listen::{Door, serve};

/// How many files may be on their way to TVs at once, so that they can't take all there is.
const MOST: usize = 16;
/// Of those, how many to one device: a TV opens a few connections for one film.
const MOST_EACH: usize = 8;
/// How long TVs get to hear that it goes.
const GOODBYE: Duration = Duration::from_secs(2);

/// An interface, and its own networks.
type Found = (Interface, Vec<(Ipv4Addr, u8)>);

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
    fn find(s: &TvSettings, all: &[Found]) -> Option<Self> {
        let (i, networks) = all.iter().find(|(i, _)| i.up && i.is(&s.interface))?;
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

/// The media server while it is there.
struct Running {
    place: Place,
    door: Door,
    slots: Slots,
    discovery: JoinHandle<()>,
    events: JoinHandle<()>,
    leave: oneshot::Sender<()>,
    stop: watch::Sender<bool>,
}

impl Running {
    async fn start(core: &Core, place: Place) -> Result<Self, Text> {
        let identity = core.media_identity().await.map_err(|e| e.text())?;
        let (mut door, incoming) = Door::new(None);
        let on = SocketAddr::V4(place.on);
        let opened = door.open_now(on, &[]).map_err(|e| e.text())?;
        let server = ssdp::Server {
            id: identity.device.clone(),
            location: format!("http://{opened}{}", path::DEVICE),
        };
        let sockets = discovery::Sockets::open(*place.on.ip()).map_err(|e| {
            text!(
                "TVs can't find it, because port {port} can't be used",
                port = ssdp::PORT;
                e
            )
        })?;
        let slots = Slots::new(core.sending(), MOST, MOST_EACH);
        let subscribers = events::Subscribers::default();
        let app = http::router(http::Tv {
            core: core.clone(),
            on: opened,
            place: place.clone(),
            device: identity.device,
            slots: slots.clone(),
            subscribers: subscribers.clone(),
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
            events: tokio::spawn(events::follow(subscribers, core.clone())),
            place,
            door,
            slots,
            leave,
            stop,
        })
    }

    /// Say goodbye, and end everything, what is being played too.
    async fn stop(mut self) {
        self.events.abort();
        let _ = self.leave.send(());
        if tokio::time::timeout(GOODBYE, &mut self.discovery)
            .await
            .is_err()
        {
            self.discovery.abort();
        }
        self.door.close();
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
/// It follows the settings and its network interface: while that has no address, or the port is
/// taken, it waits and tries again.
pub async fn serve_tvs(core: Core, shutdown: impl Future<Output = ()> + Send) {
    let mut shutdown = std::pin::pin!(shutdown);
    let mut running: Option<Running> = None;
    let mut told = TvStatus::default();
    loop {
        let settings = core.settings().media.tvs;
        let place = if settings.enabled {
            let all = tokio::task::spawn_blocking(apitorrent_netif::with_networks).await;
            Place::find(
                &settings,
                &all.expect("reading the network interfaces panicked"),
            )
        } else {
            None
        };
        if running.as_ref().map(|r| &r.place) != place.as_ref()
            && let Some(r) = running.take()
        {
            r.stop().await;
        }
        let mut problem = None;
        if let (None, Some(place)) = (&running, &place) {
            match Running::start(&core, place.clone()).await {
                Ok(r) => running = Some(r),
                Err(e) => problem = Some(e),
            }
        }
        let status = TvStatus {
            state: match (&running, &problem) {
                (Some(_), _) => TvState::On,
                (None, Some(_)) => TvState::Failed,
                (None, None) if settings.enabled => TvState::NoNetwork,
                (None, None) => TvState::Off,
            },
            address: running.as_ref().map(|r| r.place.on.to_string()),
            public: place.is_some_and(|p| apitorrent_netif::is_public((*p.on.ip()).into())),
            playing: running
                .as_ref()
                .map_or(0, |r| u32::try_from(r.slots.holders()).unwrap_or(u32::MAX)),
            problem,
        };
        if status != told {
            if let (Some(p), true) = (&status.problem, status.problem != told.problem) {
                tracing::warn!(problem = %p, "the media server for TVs can't start; trying again");
            }
            core.set_tv_status(status.clone());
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
            () = &mut shutdown => break,
            () = core.media_changed() => {}
            () = look_again => {}
        }
    }
    if let Some(r) = running {
        r.stop().await;
    }
    core.set_tv_status(TvStatus::default());
}
