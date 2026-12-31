//! Showing the upstream's media to TVs until the program ends.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use apitorrent_http::{Always, handover};
use apitorrent_media::cache::{Cache, Cached, CopyError, EVERY, clear};
use apitorrent_media::covers::{Cover, pictures};
use apitorrent_media::in_use::InUse;
use apitorrent_media::servers::{Server, Stored, Tried, presented_key, why_not};
use apitorrent_media::{Everything, MediaError, Nothing};
use apitorrent_text::Text;
use apitorrent_tv::{Leaving, Library, Offers, Opened, serve_tvs};
use apitorrent_types::media::{MediaAddress, MediaTransport, TvSettings, TvState, TvStatus};
use sha2::{Digest as _, Sha256};
use tokio::sync::Semaphore;

use crate::config::{Config, Copies, Upstream, networks};
use crate::home;
use crate::state::{Known, Pinned, State};

/// How many covers are fetched at once.
const COVERS_AT_ONCE: usize = 8;
const TIDY_COVERS_EVERY: Duration = Duration::from_hours(1);

/// Run until `stop` resolves.
pub async fn run(config: Config, stop: impl Future<Output = ()> + Send) -> Result<(), String> {
    let dir = &config.data_dir;
    std::fs::create_dir_all(dir).map_err(|e| {
        format!(
            "{}: {e}. Set another `data-dir` if it can't be there",
            dir.display()
        )
    })?;
    let mut state = State::read(dir)?;
    let key = key(&config.upstream, &mut state, dir).await?;
    let id = id(&config.upstream, &mut state, dir)?;
    let server = Arc::new(server(&config.upstream, id, key)?);
    first_look(&server).await?;
    let copies = copies(config.copies.as_ref(), &mut state, dir, &server).await?;

    let shown = Shown(Arc::new(Inner {
        device: state.device,
        tvs: config.tvs,
        mp4: config.mp4,
        server,
        copies: copies.clone(),
        covers: dir.join("covers"),
        covers_going: Semaphore::new(COVERS_AT_ONCE),
        in_use: InUse::default(),
        started: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(1, |d| u32::try_from(d.as_secs()).unwrap_or(1)),
        told: Mutex::default(),
        home: Mutex::default(),
    }));
    shown.look_for_home(true).await;
    let here = shown.clone();
    let upkeep = tokio::spawn(async move {
        tokio::join!(look_after(copies), tidy(&here.0.covers), here.follow_home());
    });
    // Whatever listens has opened by then, or its network isn't there.
    let rest = tokio::spawn(async {
        tokio::time::sleep(Duration::from_mins(1)).await;
        handover::let_go_of_the_rest();
    });
    serve_tvs(shown.clone(), async move {
        stop.await;
        Leaving::ForGood
    })
    .await;
    upkeep.abort();
    rest.abort();
    let _ = upkeep.await;
    if let Some(copies) = &shown.0.copies {
        copies.clone().close(false).await;
    }
    Ok(())
}

/// The host of an address, as the name of the server there.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

/// The key that the server's pairing code names, which is asked for once.
async fn key(up: &Upstream, state: &mut State, dir: &Path) -> Result<Option<String>, String> {
    let Some(code) = &up.pairing_code else {
        return Ok(None);
    };
    if let Some(p) = state.pinned.as_ref().filter(|p| p.pairing_code == *code) {
        return Ok(Some(p.key.clone()));
    }
    let mut wrong = Vec::new();
    for a in &up.addresses {
        match presented_key(a, code).await {
            Ok(key) => {
                let key = key.to_hex();
                state.pinned = Some(Pinned {
                    pairing_code: code.clone(),
                    key: key.clone(),
                });
                state.write(dir)?;
                return Ok(Some(key));
            }
            Err(e) => wrong.push(format!("{}: {e}", a.url)),
        }
    }
    Err(wrong.join("; "))
}

/// The upstream's id, which stays the same as long as one of its addresses does, so that TVs find
/// what they had, and copies are used again.
fn id(up: &Upstream, state: &mut State, dir: &Path) -> Result<String, String> {
    let urls: Vec<String> = up.addresses.iter().map(|a| a.url.clone()).collect();
    let known = state.server.as_ref();
    let same = known.filter(|k| k.urls.iter().any(|u| urls.contains(u)));
    // As it was before 0.6.8, when it wasn't written down.
    let new = || hex::encode(&Sha256::digest(urls[0].as_bytes())[..4]);
    let id = same.map_or_else(new, |k| k.id.clone());
    if known.is_none_or(|k| k.id != id || k.urls != urls) {
        let id = id.clone();
        state.server = Some(Known { id, urls });
        state.write(dir)?;
    }
    Ok(id)
}

fn server(up: &Upstream, id: String, key: Option<String>) -> Result<Server, String> {
    let url = &up.addresses[0].url;
    let stored = Stored {
        id,
        name: host(url).to_owned(),
        token: up.token.clone(),
        key,
        addresses: up.addresses.clone(),
    };
    Server::new(stored).map_err(|e| format!("{url}: {e}"))
}

/// Ask the server once, so that a wrong address or token is noticed now and not on the sofa. One
/// that is off may come back. With several addresses, say of each whether it works: a broken one is
/// hardly noticed later, since another is used then.
async fn first_look(server: &Server) -> Result<(), String> {
    let addresses = server.addresses();
    let (all, url) = (addresses.all(), &addresses.all()[0].url);
    let each = async {
        let first = &all[0];
        if all.len() > 1 || first.transport == Some(MediaTransport::Udp) || first.proxy.is_some() {
            addresses.try_each().await
        } else {
            Vec::new()
        }
    };
    let (page, each) = tokio::join!(server.page(None, None, 0, 1), each);
    for Tried {
        address,
        answer,
        over_udp,
        proxy,
    } in each
    {
        let MediaAddress { url, priority, .. } = &address;
        // The system may have none for it, and that is worth seeing.
        let proxy = match (&address.proxy, proxy) {
            (None, _) => None,
            (Some(_), Some(p)) => Some(p),
            (Some(_), None) => Some("the system has none for this address".to_owned()),
        };
        match answer {
            Ok(took) => {
                let ms = took.as_millis();
                tracing::info!(%url, proxy, priority, ms, udp = over_udp, "server address works");
                if address.transport == Some(MediaTransport::Udp) && over_udp == Some(false) {
                    tracing::warn!(%url, "UDP doesn't work by this address, and it is set to `transport: udp`, so copies don't come from it");
                }
            }
            Err(why) => tracing::warn!(%url, proxy, priority, %why, "server address doesn't work"),
        }
    }
    match page {
        Ok(_) => {
            tracing::info!(%url, "showing what this server shares");
            Ok(())
        }
        Err(e @ MediaError::Unreachable(_)) if !server.refuses() => {
            tracing::warn!(%url, why = %why_not(e), "the server can't be reached now; it is asked again whenever a TV looks");
            Ok(())
        }
        Err(e) => Err(format!("{url}: {}", why_not(e))),
    }
}

/// Open the copies, if any are to be kept, and delete those that nobody wants any more.
async fn copies(
    wanted: Option<&Copies>,
    state: &mut State,
    dir: &Path,
    server: &Arc<Server>,
) -> Result<Option<Arc<Cache>>, String> {
    // In a folder of their own: another server may use the same one.
    let folder = format!("apitorrent-dlnad-{}", &state.device[..8]);
    let root = wanted.map(|c| c.within.join(folder));
    if state.copies != root {
        if let Some(old) = state.copies.take() {
            tracing::info!(folder = %old.display(), "deleting the copies that were kept there");
            blocking(move || clear(&old)).await;
        }
        state.copies.clone_from(&root);
        state.write(dir)?;
    }
    let (Some(root), Some(wanted)) = (root, wanted) else {
        return Ok(None);
    };
    let (shown, limits, servers) = (root.clone(), wanted.limits, [server.clone()]);
    let opened = blocking(move || Cache::open(root, limits, &servers)).await;
    let cache = opened.map_err(|e| format!("{}: {e}", shown.display()))?;
    tracing::info!(folder = %shown.display(), "keeping copies of what plays");
    Ok(Some(cache))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f)
        .await
        .expect("blocking work panicked")
}

/// Keep the copies within their limits.
async fn look_after(copies: Option<Arc<Cache>>) {
    let Some(copies) = copies else {
        return;
    };
    let mut tick = tokio::time::interval(EVERY);
    let mut told: Option<Text> = None;
    loop {
        tick.tick().await;
        copies.sweep().await;
        let problem = copies.status().problem;
        if let Some(p) = problem.as_ref().filter(|p| told.as_ref() != Some(p)) {
            tracing::warn!(problem = %p, "not everything can be copied");
        }
        told = problem;
    }
}

/// Delete the covers that nobody has looked at for long.
async fn tidy(covers: &Path) {
    let mut tick = tokio::time::interval(TIDY_COVERS_EVERY);
    loop {
        tick.tick().await;
        let dir = covers.to_owned();
        if let Err(e) = blocking(move || pictures::tidy(&dir, SystemTime::now())).await {
            tracing::warn!(error = %e, "couldn't delete old covers");
        }
    }
}

/// What TVs see: the upstream's media, and nothing else.
#[derive(Clone)]
struct Shown(Arc<Inner>);

struct Inner {
    device: String,
    tvs: TvSettings,
    mp4: Offers,
    server: Arc<Server>,
    copies: Option<Arc<Cache>>,
    /// Where covers are kept.
    covers: PathBuf,
    covers_going: Semaphore,
    in_use: InUse,
    /// Seconds since 1970, so that it is higher with every start.
    started: u32,
    /// The interfaces that people were told aren't there.
    told: Mutex<Vec<String>>,
    /// The home network's interface, for `auto`.
    home: Mutex<Option<String>>,
}

impl Shown {
    fn home(&self) -> MutexGuard<'_, Option<String>> {
        self.0.home.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Find the home network's interface, if that is what is set. The `first` time, say also that
    /// there is none yet.
    async fn look_for_home(&self, first: bool) {
        if self.0.tvs.interface != home::AUTO {
            return;
        }
        let before = self.home().clone();
        let current = before.clone();
        let now = blocking(move || home::find(current.as_deref())).await;
        match &now {
            Some(interface) if now != before => {
                tracing::info!(%interface, "this is the home network's interface");
            }
            None if first || before.is_some() => {
                tracing::warn!(
                    "no network interface has a router and a private address; waiting for one. This machine has {}",
                    networks()
                );
            }
            _ => {}
        }
        *self.home() = now;
    }

    async fn follow_home(&self) {
        loop {
            tokio::time::sleep(apitorrent_netif::WATCH_EVERY).await;
            self.look_for_home(false).await;
        }
    }
}

impl Library for Shown {
    type Own = Nothing;
    type File = Cached;
    type Grant = Always;

    fn device(&self) -> impl Future<Output = Result<String, Text>> + Send {
        std::future::ready(Ok(self.0.device.clone()))
    }

    fn settings(&self) -> TvSettings {
        let mut tvs = self.0.tvs.clone();
        if tvs.interface == home::AUTO {
            tvs.interface = self.home().clone().unwrap_or_default();
        }
        tvs
    }

    fn mp4(&self) -> &Offers {
        &self.0.mp4
    }

    /// They are read once. The home network's interface is asked for whenever the networks are
    /// looked at.
    fn changed(&self) -> impl Future<Output = ()> + Send {
        std::future::pending()
    }

    fn set_status(&self, status: TvStatus) {
        let missing = status.networks.into_iter();
        let missing: Vec<String> = missing
            .filter(|n| n.state == TvState::NoNetwork)
            .map(|n| n.interface)
            .collect();
        let told = self.0.told.lock();
        let mut told = told.unwrap_or_else(PoisonError::into_inner);
        for interface in missing.iter().filter(|m| !told.contains(m)) {
            tracing::warn!(%interface, "this network interface isn't there or has no IPv4 address; waiting for it. This machine has {}", networks());
        }
        *told = missing;
    }

    fn in_use(&self) -> &InUse {
        &self.0.in_use
    }

    fn version(&self) -> impl Future<Output = u32> + Send {
        std::future::ready(self.0.started)
    }

    fn everything(&self) -> impl Future<Output = Everything<'_, Nothing>> + Send {
        std::future::ready(Everything {
            own: &Nothing,
            servers: vec![self.0.server.clone()],
            cache: self.0.copies.clone(),
        })
    }

    async fn cover(&self, id: &str, name: &str, small: bool) -> Result<Cover, MediaError> {
        let all = self.everything().await;
        all.cover(id, name, small, &self.0.covers, &self.0.covers_going)
            .await
    }

    /// It has none of its own.
    fn open(&self, _: &str) -> impl Future<Output = Opened<Self>> + Send {
        std::future::ready(Err(CopyError::NotFound))
    }
}
