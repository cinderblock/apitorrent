//! Where the API listens: any number of addresses and network interfaces, from `--api` or, in
//! their place, the interfaces chosen in the settings.
//!
//! An interface is listened on by its addresses, whichever it has at the moment: one that
//! comes up later, or gets another address, is followed. A connection lasts as long as the
//! address it came in on is listened on, so taking an interface away ends what came through
//! it too.
//!
//! **A change that could lock its maker out is on trial first.** When the address the request
//! came in on isn't kept, the old addresses stay open beside the new ones, and the change is
//! undone after [`TRIAL`] unless the link it gives out is opened from a new address. Only
//! then is it stored, so a restart in between undoes it too. This machine's own address is
//! always kept, as a way back in.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, Request};
use axum::serve::IncomingStream;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tower::Layer as _;

use apitorrent_core::Core;
use apitorrent_netif::Interface;
use apitorrent_tls::ACME_TLS_ALPN;
use apitorrent_types::network::{WebNetwork, WebTrial};

use crate::tls::{HANDSHAKE_TIMEOUT, MAX_HANDSHAKES};
use crate::{AuthMode, ServeError, ServerConfig, handover};

/// How long open requests have to finish once the server stops.
const FINISH: Duration = Duration::from_secs(5);
/// How long a change that could lock its maker out waits to be confirmed.
pub const TRIAL: Duration = Duration::from_secs(60);
/// The page of the web UI that confirms a change, with the token after it.
const CONFIRM_PAGE: &str = "/keep-network";

/// One place to listen: `127.0.0.1:8742`, `[::1]:8742`, or an interface as `wg0:8742`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listen {
    Address(SocketAddr),
    /// Every address the interface has.
    Interface {
        name: String,
        port: u16,
    },
}

impl Listen {
    pub fn port(&self) -> u16 {
        match self {
            Listen::Address(a) => a.port(),
            Listen::Interface { port, .. } => *port,
        }
    }

    /// The addresses it stands for, given the machine's interfaces.
    pub fn addresses(&self, all: &[Interface]) -> Vec<SocketAddr> {
        match self {
            Listen::Address(a) => vec![*a],
            Listen::Interface { name, port } => all
                .iter()
                .filter(|i| i.up && i.is(name))
                .flat_map(Interface::usable_addresses)
                .map(|ip| SocketAddr::new(ip, *port))
                .collect(),
        }
    }

    fn is_loopback(&self) -> bool {
        matches!(self, Listen::Address(a) if a.ip().is_loopback())
    }
}

impl From<SocketAddr> for Listen {
    fn from(a: SocketAddr) -> Self {
        Listen::Address(a)
    }
}

impl std::fmt::Display for Listen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Listen::Address(a) => a.fmt(f),
            Listen::Interface { name, port } => write!(f, "{name}:{port}"),
        }
    }
}

impl FromStr for Listen {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if let Ok(a) = s.parse() {
            return Ok(Listen::Address(a));
        }
        let wanted = || {
            format!(
                "`{s}` is neither an address and port, such as 127.0.0.1:8742 or [::1]:8742, nor \
                 a network interface and port, such as wg0:8742"
            )
        };
        let (name, port) = s.rsplit_once(':').ok_or_else(wanted)?;
        let port = port.parse().map_err(|_| wanted())?;
        // An address written wrong, or a host name, would otherwise wait for ever for an
        // interface of that name.
        let address = name.contains(['[', ']']) || name.parse::<IpAddr>().is_ok();
        let no_name = name.is_empty() || name.eq_ignore_ascii_case("localhost");
        if no_name || address || port == 0 {
            return Err(wanted());
        }
        Ok(Listen::Interface {
            name: name.to_owned(),
            port,
        })
    }
}

/// The addresses a connection came from and to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Conn {
    pub peer: SocketAddr,
    /// This server's side, with IPv4 as IPv4 on a dual-stack socket.
    pub local: SocketAddr,
}

/// The address of this server a request came in on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Local(pub SocketAddr);

/// Whether something listening on `on` takes connections to `to`.
fn covers(on: SocketAddr, to: SocketAddr) -> bool {
    on.port() == to.port()
        && (on.ip() == to.ip()
            // An IPv6 wildcard takes IPv4 too on most systems.
            || (on.ip().is_unspecified() && (on.is_ipv6() || to.is_ipv4())))
}

fn plain(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

/// What may listen where, from the server's configuration.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four settings that don't depend on each other"
)]
struct Rules {
    no_auth: bool,
    proxies: bool,
    allow_insecure_lan: bool,
    https: bool,
}

impl Rules {
    fn of(config: &ServerConfig, https: bool) -> Self {
        Self {
            no_auth: matches!(config.auth, AuthMode::DisabledOnLoopback),
            proxies: !config.trusted_proxies.is_empty(),
            allow_insecure_lan: config.allow_insecure_lan,
            https,
        }
    }

    /// Whether other machines may be let in at all.
    fn beyond_this_machine(self) -> bool {
        !self.no_auth && (self.https || self.proxies || self.allow_insecure_lan)
    }

    /// Whether the API may listen on each of `listen` (see the crate docs).
    fn check(self, listen: &[Listen]) -> Result<(), ServeError> {
        if self.no_auth {
            if let Some(l) = listen.iter().find(|l| !l.is_loopback()) {
                return Err(ServeError::NoAuthNotLoopback(l.clone()));
            }
            if self.proxies {
                return Err(ServeError::NoAuthWithProxies);
            }
            tracing::warn!(
                "AUTHENTICATION IS DISABLED (--insecure-no-auth-loopback): every program and user \
                 on this machine has full control of the daemon. Use this for development only."
            );
        }
        if self.https {
            return Ok(());
        }
        for l in listen.iter().filter(|l| !l.is_loopback()) {
            if !self.beyond_this_machine() {
                return Err(ServeError::InsecureLan(l.clone()));
            }
            tracing::warn!(
                on = %l,
                "SERVING PLAIN HTTP ON A NON-LOOPBACK ADDRESS. Anyone on the network path can \
                 read session cookies, tokens and passwords sent directly to this port. Put the \
                 daemon behind a reverse proxy with TLS (Caddy, nginx) that preserves the Host \
                 header, and point browsers at the proxy."
            );
        }
        Ok(())
    }
}

/// Which addresses to listen on.
#[derive(Debug, Clone)]
struct Plan {
    /// `--api`.
    started: Vec<Listen>,
    /// The port for interfaces chosen in the settings.
    port: u16,
}

impl Plan {
    /// The addresses for a choice (`None`: as started).
    fn addresses(&self, chosen: Option<&[String]>, all: &[Interface]) -> Vec<SocketAddr> {
        let mut out: Vec<SocketAddr> = Vec::new();
        let mut add = |a: SocketAddr| {
            if !out.contains(&a) {
                out.push(a);
            }
        };
        match chosen {
            None => self
                .started
                .iter()
                .flat_map(|l| l.addresses(all))
                .for_each(&mut add),
            Some(names) => {
                add(SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)));
                for name in names {
                    let on = Listen::Interface {
                        name: name.clone(),
                        port: self.port,
                    };
                    on.addresses(all).into_iter().for_each(&mut add);
                }
            }
        }
        out
    }

    /// Whether any of it depends on what the interfaces are doing.
    fn follows_interfaces(&self, chosen: Option<&[String]>) -> bool {
        chosen.map_or_else(
            || {
                self.started
                    .iter()
                    .any(|l| matches!(l, Listen::Interface { .. }))
            },
            |names| !names.is_empty(),
        )
    }
}

/// Reads the machine's interfaces; tests put their own here.
type Interfaces = Arc<dyn Fn() -> Vec<Interface> + Send + Sync>;

/// A change waiting to be confirmed.
#[derive(Debug, Clone)]
struct Trial {
    /// What to go back to.
    before: Option<Vec<String>>,
    token: String,
    ends: Instant,
}

struct State {
    /// The interfaces in the settings; `None`: as started.
    chosen: Option<Vec<String>>,
    trial: Option<Trial>,
    /// The token that confirmed the change in force, so its link still says so when opened
    /// again.
    confirmed: Option<String>,
    api: Door,
    /// Plain HTTP, redirected to HTTPS.
    redirect: Option<Door>,
}

/// Why a change of interfaces wasn't made.
#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub(crate) enum ChangeError {
    Invalid(Text),
    InsecureLan,
    Unreachable,
    Over,
    WrongAddress,
    Core(#[from] apitorrent_core::CoreError),
}

impl ChangeError {
    /// What to tell a person.
    pub(crate) fn text(&self) -> Text {
        match self {
            Self::Invalid(why) => why.clone(),
            Self::InsecureLan => text!(
                "the server uses plain HTTP, so only this machine may reach it. Start it with HTTPS (--tls-self-signed, --tls-cert or --acme-domain), behind a trusted proxy (--trusted-proxy), or with --allow-insecure-lan"
            ),
            Self::Unreachable => text!(
                "none of these interfaces can be reached now, so the change couldn't be confirmed"
            ),
            Self::Over => text!("the change was already undone, or replaced by another"),
            Self::WrongAddress => text!("open the link from one of the new addresses"),
            Self::Core(e) => e.text(),
        }
    }
}

apitorrent_text::told!(ChangeError);

/// The API's listeners. Cheap to clone.
#[derive(Clone)]
pub(crate) struct Listeners {
    inner: Arc<Inner>,
}

struct Inner {
    plan: Plan,
    rules: Rules,
    interfaces: Interfaces,
    /// Whether the settings can change where it listens (`ServerConfig::interfaces_in_settings`).
    in_settings: bool,
    /// One change at a time.
    state: tokio::sync::Mutex<State>,
}

impl std::fmt::Debug for Listeners {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listeners")
            .field("plan", &self.inner.plan)
            .finish_non_exhaustive()
    }
}

/// What [`Listeners::open`] opened, ready to serve.
pub(crate) struct Opened {
    pub listeners: Listeners,
    api: Incoming,
    redirect: Option<Incoming>,
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.listeners.fmt(f)
    }
}

impl Opened {
    /// Serve `app`, and `redirect` on the plain-HTTP listeners, until `shutdown` resolves;
    /// then let open requests finish, for up to [`FINISH`]. A film goes on for hours.
    pub async fn run(
        self,
        app: Router,
        redirect: Option<Router>,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> io::Result<()> {
        let follow = tokio::spawn(self.listeners.clone().follow());
        let (stop, stopped) = watch::channel(false);
        let listeners = self.listeners;
        tokio::spawn(async move {
            shutdown.await;
            follow.abort();
            let _ = follow.await;
            listeners.close().await;
            let _ = stop.send(true);
            tokio::time::sleep(FINISH).await;
            listeners.end_connections().await;
        });
        let until = |mut stopped: watch::Receiver<bool>| async move {
            let _ = stopped.wait_for(|s| *s).await;
        };
        let api = serve(self.api, app, until(stopped.clone()));
        let redirect = async {
            match (self.redirect, redirect) {
                (Some(incoming), Some(app)) => serve(incoming, app, until(stopped)).await,
                _ => Ok(()),
            }
        };
        let (api, redirect) = tokio::join!(api, redirect);
        api.and(redirect)
    }
}

impl Listeners {
    /// Check the listen rules and open everything. An address of `--api` that can't be
    /// opened is an error; an interface's is retried.
    pub async fn open(
        core: &Core,
        config: &ServerConfig,
        tls: Option<TlsAcceptor>,
        redirect_port: Option<u16>,
    ) -> Result<Opened, ServeError> {
        let read: Interfaces = Arc::new(apitorrent_netif::interfaces);
        let rules = Rules::of(config, tls.is_some());
        rules.check(&config.listen)?;
        let mut chosen = None;
        if config.interfaces_in_settings {
            chosen = core
                .web_interfaces()
                .await
                .map_err(|e| ServeError::Io(io::Error::other(e.to_string())))?;
            // The server may be started another way than when they were chosen.
            if chosen.as_ref().is_some_and(|c| !c.is_empty()) && !rules.beyond_this_machine() {
                tracing::error!(
                    "the network interfaces chosen for the web UI are not used: the server now \
                     uses plain HTTP without --trusted-proxy or --allow-insecure-lan. Only this \
                     machine can reach it"
                );
                chosen = Some(Vec::new());
            }
        }
        Self::open_with(config, rules, chosen, read, tls, redirect_port).await
    }

    async fn open_with(
        config: &ServerConfig,
        rules: Rules,
        chosen: Option<Vec<String>>,
        interfaces: Interfaces,
        tls: Option<TlsAcceptor>,
        redirect_port: Option<u16>,
    ) -> Result<Opened, ServeError> {
        let all = read(&interfaces).await;
        let mut plan = Plan {
            started: config.listen.clone(),
            port: config.listen.first().map_or(0, Listen::port),
        };
        let (mut api, incoming) = Door::new(tls);
        let (redirect, redirect_incoming) = match redirect_port {
            Some(port) => {
                let (d, i) = Door::new(None);
                (Some((d, port)), Some(i))
            }
            None => (None, None),
        };
        // Those given by address must open now: the caller hears why not.
        let fixed: Vec<SocketAddr> = match chosen {
            Some(_) => Vec::new(),
            None => config
                .listen
                .iter()
                .filter_map(|l| match l {
                    Listen::Address(a) => Some(*a),
                    Listen::Interface { .. } => None,
                })
                .collect(),
        };
        let mut opened = Vec::new();
        for a in &fixed {
            opened.push(api.open_now(*a, &fixed)?);
        }
        // Port 0 is whatever the system picked, from here on.
        if plan.port == 0 {
            let first = match opened.first() {
                Some(a) => *a,
                None => api.open_now(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), &[])?,
            };
            plan.port = first.port();
        }
        for (l, a) in plan
            .started
            .iter_mut()
            .filter(|l| matches!(l, Listen::Address(_)))
            .zip(&opened)
        {
            *l = Listen::Address(*a);
        }
        let mut state = State {
            chosen,
            trial: None,
            confirmed: None,
            api,
            redirect: None,
        };
        if let Some((mut door, mut port)) = redirect {
            for a in &fixed {
                port = door.open_now(SocketAddr::new(a.ip(), port), &[])?.port();
            }
            door.port = port;
            state.redirect = Some(door);
        }
        let listeners = Self {
            inner: Arc::new(Inner {
                plan,
                rules,
                interfaces,
                in_settings: config.interfaces_in_settings,
                state: tokio::sync::Mutex::new(state),
            }),
        };
        let mut state = listeners.inner.state.lock().await;
        listeners.inner.arrange(&mut state, &all).await;
        let nothing = state.api.open.is_empty();
        drop(state);
        if nothing {
            tracing::warn!(
                on = ?listeners.inner.plan.started.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "none of the network interfaces to listen on is up; the API will listen when one is"
            );
        }
        Ok(Opened {
            listeners,
            api: incoming,
            redirect: redirect_incoming,
        })
    }

    /// The API's port, on every interface chosen in the settings.
    pub fn port(&self) -> u16 {
        self.inner.plan.port
    }

    /// Accept nothing more. Connections stay.
    async fn close(&self) {
        let mut state = self.inner.state.lock().await;
        state.api.close();
        if let Some(door) = &mut state.redirect {
            door.close();
        }
    }

    async fn end_connections(&self) {
        let state = self.inner.state.lock().await;
        // Connections are kept only as long as their address is.
        state.api.keep(Vec::new());
        if let Some(door) = &state.redirect {
            door.keep(Vec::new());
        }
    }

    /// The addresses listened on now.
    pub async fn addresses(&self) -> Vec<SocketAddr> {
        self.inner.state.lock().await.api.addresses()
    }

    /// Those of the plain-HTTP listener that redirects to HTTPS.
    pub async fn redirect_addresses(&self) -> Vec<SocketAddr> {
        let state = self.inner.state.lock().await;
        state
            .redirect
            .as_ref()
            .map_or_else(Vec::new, Door::addresses)
    }

    /// Follow the interfaces, and undo what isn't confirmed in time.
    pub async fn follow(self) {
        let mut every = tokio::time::interval(apitorrent_netif::WATCH_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            self.look().await;
        }
    }

    async fn look(&self) {
        let mut state = self.inner.state.lock().await;
        if state
            .trial
            .as_ref()
            .is_some_and(|t| t.ends <= Instant::now())
        {
            tracing::warn!(
                "the change of the web UI's network interfaces wasn't confirmed; undone"
            );
            state.undo();
        } else if !self.inner.plan.follows_interfaces(state.chosen.as_deref())
            && state.trial.is_none()
            && !state.retrying()
        {
            return;
        }
        let all = read(&self.inner.interfaces).await;
        self.inner.arrange(&mut state, &all).await;
    }

    /// What the settings page shows; `None` when the settings don't decide it.
    pub async fn status(&self) -> Option<WebNetwork> {
        if !self.inner.in_settings {
            return None;
        }
        let all = read(&self.inner.interfaces).await;
        let state = self.inner.state.lock().await;
        Some(self.inner.status(&state, &all))
    }

    /// Listen on these interfaces from now on, or (`None`) as started. `via`: the address
    /// the request came in on. The change is on trial when that address isn't kept.
    pub async fn choose(
        &self,
        core: &Core,
        chosen: Option<Vec<String>>,
        via: Option<SocketAddr>,
    ) -> Result<WebNetwork, ChangeError> {
        let inner = &self.inner;
        if !inner.in_settings {
            return Err(ChangeError::Invalid(text!(
                "this server's listeners aren't chosen in the settings"
            )));
        }
        let chosen = chosen.map(clean).transpose()?;
        if chosen.as_ref().is_some_and(|c| !c.is_empty()) && !inner.rules.beyond_this_machine() {
            return Err(ChangeError::InsecureLan);
        }
        let all = read(&inner.interfaces).await;
        let new = inner.plan.addresses(chosen.as_deref(), &all);
        let mut state = inner.state.lock().await;
        let before = match &state.trial {
            Some(t) => t.before.clone(),
            None => state.chosen.clone(),
        };
        if via.is_some_and(|via| new.iter().any(|a| covers(*a, via))) {
            core.set_web_interfaces(chosen.as_deref()).await?;
            state.chosen = chosen;
            state.trial = None;
            state.confirmed = None;
            inner.arrange(&mut state, &all).await;
            return Ok(inner.status(&state, &all));
        }
        state.chosen = chosen;
        state.confirmed = None;
        state.trial = Some(Trial {
            before,
            token: token(),
            ends: Instant::now() + TRIAL,
        });
        inner.arrange(&mut state, &all).await;
        if inner.links(&state, &all).is_empty() {
            state.undo();
            inner.arrange(&mut state, &all).await;
            return Err(ChangeError::Unreachable);
        }
        Ok(inner.status(&state, &all))
    }

    /// Keep the change on trial: `via` is one of its addresses, so it works.
    pub async fn confirm(
        &self,
        core: &Core,
        token: &str,
        via: Option<SocketAddr>,
    ) -> Result<(), ChangeError> {
        let inner = &self.inner;
        let all = read(&inner.interfaces).await;
        let mut state = inner.state.lock().await;
        if state.confirmed.as_ref().is_some_and(|c| same(c, token)) {
            return Ok(());
        }
        let Some(trial) = state.trial.as_ref().filter(|t| t.ends > Instant::now()) else {
            return Err(ChangeError::Over);
        };
        if !same(&trial.token, token) {
            return Err(ChangeError::Over);
        }
        let new = inner.plan.addresses(state.chosen.as_deref(), &all);
        if !via.is_some_and(|via| new.iter().any(|a| covers(*a, via))) {
            return Err(ChangeError::WrongAddress);
        }
        core.set_web_interfaces(state.chosen.as_deref()).await?;
        state.confirmed = state.trial.take().map(|t| t.token);
        inner.arrange(&mut state, &all).await;
        tracing::info!(interfaces = ?state.chosen, "the web UI's network interfaces are confirmed");
        Ok(())
    }

    /// Undo the change on trial now.
    pub async fn cancel(&self) -> Result<WebNetwork, ChangeError> {
        let all = read(&self.inner.interfaces).await;
        let mut state = self.inner.state.lock().await;
        if state.trial.is_none() {
            return Err(ChangeError::Over);
        }
        state.undo();
        self.inner.arrange(&mut state, &all).await;
        Ok(self.inner.status(&state, &all))
    }
}

/// Read the interfaces off the async threads.
async fn read(interfaces: &Interfaces) -> Vec<Interface> {
    let interfaces = interfaces.clone();
    tokio::task::spawn_blocking(move || interfaces())
        .await
        .expect("reading the network interfaces panicked")
}

/// The names as chosen, trimmed and each once.
fn clean(names: Vec<String>) -> Result<Vec<String>, ChangeError> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(ChangeError::Invalid(text!(
                "a network interface needs a name"
            )));
        }
        if !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

fn token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system has random numbers");
    bytes.iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Compare secrets without giving away where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

impl State {
    fn undo(&mut self) {
        if let Some(t) = self.trial.take() {
            self.chosen = t.before;
        }
    }

    fn retrying(&self) -> bool {
        !self.api.problems.is_empty()
            || self
                .redirect
                .as_ref()
                .is_some_and(|d| !d.problems.is_empty())
    }
}

impl Inner {
    /// Open and close listeners so that they are what the choice asks for, and during a
    /// trial also what it was before.
    async fn arrange(&self, state: &mut State, all: &[Interface]) {
        let mut wanted = self.plan.addresses(state.chosen.as_deref(), all);
        if let Some(t) = &state.trial {
            for a in self.plan.addresses(t.before.as_deref(), all) {
                if !wanted.contains(&a) {
                    wanted.push(a);
                }
            }
        }
        state.api.arrange(&wanted).await;
        if let Some(door) = &mut state.redirect {
            let port = door.port;
            let wanted: Vec<SocketAddr> = wanted
                .iter()
                .map(|a| SocketAddr::new(a.ip(), port))
                .collect();
            door.arrange(&wanted).await;
        }
    }

    /// The links that confirm the change on trial, on each of its addresses. This machine's
    /// own only when it is all there is.
    fn links(&self, state: &State, all: &[Interface]) -> Vec<String> {
        let Some(trial) = &state.trial else {
            return Vec::new();
        };
        let scheme = if self.rules.https { "https" } else { "http" };
        let new: Vec<SocketAddr> = self
            .plan
            .addresses(state.chosen.as_deref(), all)
            .into_iter()
            .flat_map(|on| {
                // A wildcard is reached on any address of its family.
                let any = on.ip().is_unspecified();
                let ips = all.iter().filter(move |i| any && i.up);
                ips.flat_map(Interface::usable_addresses)
                    .map(move |ip| SocketAddr::new(ip, on.port()))
                    .filter(move |a| covers(on, *a))
                    .chain((!any).then_some(on))
            })
            .filter(|a| state.api.open.keys().any(|on| covers(*on, *a)))
            .collect();
        let (here, elsewhere): (Vec<_>, Vec<_>) = new.into_iter().partition(|a| {
            [
                IpAddr::from(Ipv4Addr::LOCALHOST),
                Ipv6Addr::LOCALHOST.into(),
            ]
            .contains(&a.ip())
        });
        let named = state.chosen.as_ref().is_some_and(|c| !c.is_empty());
        let of = if elsewhere.is_empty() && !named {
            here
        } else {
            elsewhere
        };
        of.iter()
            .map(|a| format!("{scheme}://{a}{CONFIRM_PAGE}#token={}", trial.token))
            .collect()
    }

    fn status(&self, state: &State, all: &[Interface]) -> WebNetwork {
        WebNetwork {
            https: self.rules.https,
            port: self.plan.port,
            this_machine_only: !self.rules.beyond_this_machine(),
            interfaces: state.chosen.clone(),
            started: self.plan.started.iter().map(ToString::to_string).collect(),
            listening: state
                .api
                .addresses()
                .iter()
                .map(ToString::to_string)
                .collect(),
            problems: state.api.problems.values().cloned().collect(),
            trial: state.trial.as_ref().map(|t| WebTrial {
                seconds_left: u32::try_from(
                    t.ends.saturating_duration_since(Instant::now()).as_secs(),
                )
                .unwrap_or(u32::MAX),
                links: self.links(state, all),
            }),
        }
    }
}

/// Listeners that hand their connections to one server.
pub(crate) struct Door {
    open: HashMap<SocketAddr, JoinHandle<()>>,
    /// Addresses that should be open and can't be, and why.
    problems: std::collections::BTreeMap<SocketAddr, Text>,
    /// The one port of a redirect's listeners.
    port: u16,
    tls: Option<TlsAcceptor>,
    tx: mpsc::Sender<(Stream, Conn)>,
    handshakes: Arc<Semaphore>,
    /// The addresses connections may stay on.
    kept: watch::Sender<Arc<[SocketAddr]>>,
}

impl Door {
    pub(crate) fn new(tls: Option<TlsAcceptor>) -> (Self, Incoming) {
        let (tx, rx) = mpsc::channel(64);
        let door = Self {
            open: HashMap::new(),
            problems: std::collections::BTreeMap::new(),
            port: 0,
            tls,
            tx,
            handshakes: Arc::new(Semaphore::new(MAX_HANDSHAKES)),
            kept: watch::Sender::new(Arc::from([])),
        };
        (door, Incoming { rx })
    }

    fn addresses(&self) -> Vec<SocketAddr> {
        let mut all: Vec<SocketAddr> = self.open.keys().copied().collect();
        all.sort_by_key(|a| (!a.ip().is_loopback(), *a));
        all
    }

    /// Open `addr`; `beside` is what else will be. Returns the address with its port.
    pub(crate) fn open_now(
        &mut self,
        addr: SocketAddr,
        beside: &[SocketAddr],
    ) -> Result<SocketAddr, ServeError> {
        let listener = bind(addr, beside)?;
        let on = listener.local_addr()?;
        handover::keep(&listener, on);
        tracing::info!(addr = %on, https = self.tls.is_some(), "listening");
        let task = tokio::spawn(accept_loop(
            listener,
            self.tls.clone(),
            self.tx.clone(),
            self.handshakes.clone(),
            self.kept.subscribe(),
        ));
        self.open.insert(on, task);
        self.keep(self.open.keys().copied().collect());
        Ok(on)
    }

    /// Accept nothing more. What systemd keeps stays open for the next process.
    pub(crate) fn close(&mut self) {
        for (_, task) in self.open.drain() {
            task.abort();
        }
    }

    /// Accept nothing more, now or after a restart.
    pub(crate) fn close_for_good(&mut self) {
        for on in self.open.keys() {
            handover::let_go(*on);
        }
        self.close();
    }

    pub(crate) fn keep(&self, addresses: Vec<SocketAddr>) {
        self.kept.send_replace(Arc::from(addresses));
    }

    /// Have exactly `wanted` open. New ones open before old ones close, except where an old
    /// one is in their way.
    async fn arrange(&mut self, wanted: &[SocketAddr]) {
        let mut problems = std::collections::BTreeMap::new();
        let mut open = |door: &mut Self, blocked: bool| {
            let mut later = false;
            for a in wanted {
                if door.open.contains_key(a) {
                    continue;
                }
                match door.open_now(*a, wanted) {
                    Ok(_) => {
                        problems.remove(a);
                    }
                    // A wildcard of ours has the port, which takes these connections too.
                    Err(_) if blocked && door.open.keys().any(|on| covers(*on, *a)) => {
                        later = true;
                    }
                    Err(_)
                        if door
                            .open
                            .keys()
                            .any(|on| covers(*on, *a) && wanted.contains(on)) => {}
                    Err(e) => {
                        problems.insert(*a, text!("{address}", address = a.to_string(); e));
                    }
                }
            }
            later
        };
        // Connections on an address that stays wanted survive its listener being replaced.
        self.keep(
            wanted
                .iter()
                .copied()
                .chain(self.open.keys().copied())
                .collect(),
        );
        let later = open(self, true);
        let old: Vec<SocketAddr> = self
            .open
            .keys()
            .copied()
            .filter(|a| !wanted.contains(a))
            .collect();
        for a in old {
            if let Some(task) = self.open.remove(&a) {
                task.abort();
                // The socket closes with the task.
                let _ = task.await;
                handover::let_go(a);
                tracing::info!(addr = %a, "no longer listening");
            }
        }
        if later {
            open(self, false);
        }
        self.keep(wanted.to_vec());
        for (a, problem) in &problems {
            if self.problems.get(a) != Some(problem) {
                tracing::warn!(%problem, "can't listen; trying again");
            }
        }
        self.problems = problems;
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.close();
    }
}

fn bind(addr: SocketAddr, beside: &[SocketAddr]) -> Result<TcpListener, ServeError> {
    // Both wildcards on one port: each takes its own family.
    let both = addr.ip().is_unspecified()
        && beside
            .iter()
            .any(|a| a.is_ipv4() && a.ip().is_unspecified() && a.port() == addr.port());
    if let Some(l) = handover::take(addr, both) {
        return TcpListener::from_std(l).map_err(|e| ServeError::Bind(addr, e));
    }
    let bound = || {
        let socket = if addr.is_ipv6() {
            TcpSocket::new_v6()?
        } else {
            TcpSocket::new_v4()?
        };
        // Elsewhere it lets another program take the port over.
        #[cfg(unix)]
        socket.set_reuseaddr(true)?;
        if addr.is_ipv6() && both {
            socket2::SockRef::from(&socket).set_only_v6(true)?;
        }
        socket.bind(addr)?;
        socket.listen(1024)
    };
    let mut opened = bound();
    if matches!(&opened, Err(e) if e.kind() == io::ErrorKind::AddrInUse) && handover::make_way(addr)
    {
        opened = bound();
    }
    match opened {
        Ok(l) => Ok(l),
        Err(e) if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied => {
            Err(ServeError::Reserved(addr))
        }
        Err(e) => Err(ServeError::Bind(addr, e)),
    }
}

/// Accept connections, and run each TLS handshake in its own task so that a stalled client
/// can't hold up others.
async fn accept_loop(
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    tx: mpsc::Sender<(Stream, Conn)>,
    handshakes: Arc<Semaphore>,
    kept: watch::Receiver<Arc<[SocketAddr]>>,
) {
    loop {
        let (tcp, peer) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                use io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
                if !matches!(
                    e.kind(),
                    ConnectionAborted | ConnectionRefused | ConnectionReset
                ) {
                    // Out of file descriptors and the like: back off instead of spinning.
                    tracing::warn!(error = %e, "accept failed");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                continue;
            }
        };
        let Ok(local) = tcp.local_addr() else {
            continue;
        };
        let conn = Conn {
            peer,
            local: plain(local),
        };
        let _ = tcp.set_nodelay(true);
        let ended = ended(kept.clone(), conn.local);
        let Some(acceptor) = tls.clone() else {
            let stream = Stream {
                io: Io::Plain(tcp),
                ended,
            };
            if tx.send((stream, conn)).await.is_err() {
                return;
            }
            continue;
        };
        let Ok(permit) = handshakes.clone().try_acquire_owned() else {
            tracing::debug!(%peer, "too many TLS handshakes in progress; dropping a connection");
            continue;
        };
        let tx = tx.clone();
        tokio::spawn(async move {
            let stream = match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    tracing::debug!(%peer, error = %e, "TLS handshake failed");
                    return;
                }
                Err(_) => {
                    tracing::debug!(%peer, "TLS handshake timed out");
                    return;
                }
            };
            drop(permit);
            // A TLS-ALPN-01 validation is complete once the handshake is: it never speaks
            // HTTP (RFC 8737 §3).
            if stream.get_ref().1.alpn_protocol() == Some(ACME_TLS_ALPN) {
                tracing::debug!(%peer, "answered an ACME TLS-ALPN-01 validation");
                return;
            }
            let stream = Stream {
                io: Io::Tls(Box::new(stream)),
                ended,
            };
            let _ = tx.send((stream, conn)).await;
        });
    }
}

/// Resolves once the server no longer listens on `local`.
fn ended(mut kept: watch::Receiver<Arc<[SocketAddr]>>, local: SocketAddr) -> Ended {
    Box::pin(async move {
        // Without a sender the server is stopping, which lets requests finish.
        if kept
            .wait_for(|k| !k.iter().any(|on| covers(*on, local)))
            .await
            .is_err()
        {
            std::future::pending::<()>().await;
        }
    })
}

type Ended = Pin<Box<dyn Future<Output = ()> + Send>>;

enum Io {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

/// A connection, which ends when the address it came in on is no longer listened on.
pub(crate) struct Stream {
    io: Io,
    ended: Ended,
}

impl Stream {
    fn poll_ended(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        match self.ended.as_mut().poll(cx) {
            Poll::Ready(()) => Err(io::ErrorKind::ConnectionAborted.into()),
            Poll::Pending => Ok(()),
        }
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll_ended(cx)?;
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Io::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll_ended(cx)?;
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Io::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.poll_ended(cx)?;
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_write_vectored(cx, bufs),
            Io::Tls(s) => Pin::new(s).poll_write_vectored(cx, bufs),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match &self.io {
            Io::Plain(s) => s.is_write_vectored(),
            Io::Tls(s) => s.is_write_vectored(),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_flush(cx),
            Io::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.io {
            Io::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Io::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// The connections of a door, for axum.
pub(crate) struct Incoming {
    rx: mpsc::Receiver<(Stream, Conn)>,
}

impl axum::serve::Listener for Incoming {
    type Io = Stream;
    type Addr = Conn;

    async fn accept(&mut self) -> (Stream, Conn) {
        match self.rx.recv().await {
            Some(conn) => conn,
            // Shutting down: nothing more comes.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Conn> {
        // Only asked for logging; there is no one address.
        let a = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        Ok(Conn { peer: a, local: a })
    }
}

impl Connected<IncomingStream<'_, Incoming>> for Conn {
    fn connect_info(stream: IncomingStream<'_, Incoming>) -> Self {
        *stream.remote_addr()
    }
}

/// Serve `app` on the connections until `stop` resolves, then let open requests finish.
/// Requests carry the peer's address (`ConnectInfo<SocketAddr>`) and [`Local`].
pub(crate) async fn serve(
    incoming: Incoming,
    app: Router,
    stop: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let app = tower::util::MapRequestLayer::new(|mut req: Request| {
        if let Some(ConnectInfo(conn)) = req.extensions().get::<ConnectInfo<Conn>>().copied() {
            req.extensions_mut().insert(ConnectInfo(conn.peer));
            req.extensions_mut().insert(Local(conn.local));
        }
        req
    })
    .layer(app);
    let app = Router::new().fallback_service(app);
    axum::serve(incoming, app.into_make_service_with_connect_info::<Conn>())
        .with_graceful_shutdown(stop)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interface(name: &str, addresses: &[&str]) -> Interface {
        let ips: Vec<IpAddr> = addresses.iter().map(|a| a.parse().unwrap()).collect();
        Interface {
            name: name.into(),
            device: name.into(),
            index: 1,
            up: true,
            loopback: false,
            ipv4: ips
                .iter()
                .filter_map(|ip| match ip {
                    IpAddr::V4(v4) => Some(*v4),
                    IpAddr::V6(_) => None,
                })
                .collect(),
            ipv6: ips
                .iter()
                .filter_map(|ip| match ip {
                    IpAddr::V6(v6) => Some(apitorrent_netif::V6 {
                        addr: *v6,
                        temporary: false,
                        unusable: false,
                    }),
                    IpAddr::V4(_) => None,
                })
                .collect(),
            gateway: None,
            dns: vec![],
        }
    }

    fn addrs(list: &[&str]) -> Vec<SocketAddr> {
        list.iter().map(|a| a.parse().unwrap()).collect()
    }

    #[test]
    fn listens_on_addresses_and_interfaces() {
        let parse = |s: &str| s.parse::<Listen>();
        assert_eq!(
            parse("[::1]:80").unwrap(),
            Listen::Address("[::1]:80".parse().unwrap())
        );
        let named = |name: &str| Listen::Interface {
            name: name.into(),
            port: 8742,
        };
        assert_eq!(parse(" wg0:8742 ").unwrap(), named("wg0"));
        assert_eq!(parse("Ethernet 2:8742").unwrap(), named("Ethernet 2"));
        for wrong in [
            "",
            "wg0",
            "10.0.0.1",
            "::1:8742",
            "[::1",
            ":8742",
            "wg0:port",
            "localhost:8742",
            "wg0:70000",
            "wg0:0",
        ] {
            assert!(parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_choice_replaces_where_it_was_started_and_keeps_this_machine() {
        let plan = Plan {
            started: vec![
                "0.0.0.0:8742".parse().unwrap(),
                "eth0:9000".parse().unwrap(),
            ],
            port: 8742,
        };
        let mut all = vec![
            interface("eth0", &["10.1.1.5", "2001:db8::5", "fe80::1"]),
            interface("wg0", &["10.2.0.2"]),
        ];
        assert_eq!(
            plan.addresses(None, &all),
            addrs(&["0.0.0.0:8742", "10.1.1.5:9000", "[2001:db8::5]:9000"])
        );
        let wg0 = ["wg0".to_owned()];
        assert_eq!(
            plan.addresses(Some(&wg0), &all),
            addrs(&["127.0.0.1:8742", "10.2.0.2:8742"])
        );
        assert_eq!(plan.addresses(Some(&[]), &all), addrs(&["127.0.0.1:8742"]));
        all[1].up = false;
        assert_eq!(plan.addresses(Some(&wg0), &all), addrs(&["127.0.0.1:8742"]));
    }

    #[test]
    fn a_wildcard_takes_its_family() {
        let covers = |on: &str, to: &str| covers(on.parse().unwrap(), to.parse().unwrap());
        assert!(covers("0.0.0.0:80", "10.0.0.1:80"));
        assert!(covers("[::]:80", "[2001:db8::1]:80"));
        assert!(covers("[::]:80", "10.0.0.1:80"));
        assert!(!covers("0.0.0.0:80", "[2001:db8::1]:80"));
        assert!(!covers("0.0.0.0:80", "10.0.0.1:81"));
        assert!(!covers("10.0.0.1:80", "10.0.0.2:80"));
    }

    #[test]
    fn plain_http_stays_on_this_machine() {
        let rules = Rules {
            no_auth: false,
            proxies: false,
            allow_insecure_lan: false,
            https: false,
        };
        let on = |s: &str| [s.parse::<Listen>().unwrap()];
        assert!(rules.check(&on("127.0.0.1:80")).is_ok());
        // One wrong address among several is enough, and an interface is never loopback.
        let both = [on("127.0.0.1:80"), on("10.0.0.1:80")].concat();
        for wrong in [&both[..], &on("wg0:80"), &on("lo:80")] {
            assert!(matches!(
                rules.check(wrong),
                Err(ServeError::InsecureLan(_))
            ));
        }
        for open in [
            Rules {
                https: true,
                ..rules
            },
            Rules {
                proxies: true,
                ..rules
            },
            Rules {
                allow_insecure_lan: true,
                ..rules
            },
        ] {
            assert!(open.check(&both).is_ok());
            let no_auth = Rules {
                no_auth: true,
                ..open
            };
            assert!(no_auth.check(&both).is_err());
            assert!(!no_auth.beyond_this_machine());
        }
    }

    /// A server on `127.0.0.1`, on a machine with a LAN and a VPN. macOS has no other
    /// loopback addresses to stand in for theirs.
    #[cfg(not(target_os = "macos"))]
    mod trial {
        use std::sync::Mutex;

        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        use super::*;

        struct Machine {
            core: Core,
            listeners: Listeners,
            interfaces: Arc<Mutex<Vec<Interface>>>,
            _dir: tempfile::TempDir,
        }

        const LAN: &str = "127.0.0.2";
        const VPN: &str = "127.0.0.3";

        async fn start() -> Machine {
            let dir = tempfile::tempdir().unwrap();
            let core = Core::start(apitorrent_core::CoreConfig {
                data_dir: dir.path().join("data"),
                download_dir: dir.path().join("downloads"),
                session: apitorrent_engine::SessionConfig {
                    listen: vec!["127.0.0.1:0".parse().unwrap()],
                    dht: None,
                    lsd: None,
                    port_mapping: None,
                    ..apitorrent_engine::SessionConfig::default()
                },
            })
            .await
            .unwrap();
            let auth = apitorrent_auth::AuthConfig::new(dir.path().join("auth.db"));
            let config = ServerConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                interfaces_in_settings: true,
                public_hosts: Vec::new(),
                base_paths: crate::BasePaths::default(),
                web_ui: crate::WebUi::None,
                auth: AuthMode::Enabled(apitorrent_auth::Auth::open(auth).unwrap()),
                trusted_proxies: crate::TrustedProxies::default(),
                allow_insecure_lan: true,
                plugins: None,
                updates: None,
                space_hosts: crate::SpaceHosts::default(),
            };
            let interfaces = Arc::new(Mutex::new(vec![
                interface("lan", &[LAN]),
                interface("vpn", &[VPN]),
            ]));
            let read = interfaces.clone();
            let opened = Listeners::open_with(
                &config,
                Rules::of(&config, false),
                None,
                Arc::new(move || read.lock().unwrap().clone()),
                None,
                None,
            )
            .await
            .unwrap();
            let listeners = opened.listeners.clone();
            let app = crate::build_router(core.clone(), &config, None, Some(listeners.clone()));
            tokio::spawn(opened.run(app, None, std::future::pending()));
            Machine {
                core,
                listeners,
                interfaces,
                _dir: dir,
            }
        }

        impl Machine {
            fn at(&self, ip: &str) -> SocketAddr {
                SocketAddr::new(ip.parse().unwrap(), self.listeners.port())
            }

            async fn choose(&self, names: &[&str], via: &str) -> Result<WebNetwork, ChangeError> {
                let names = names.iter().map(|n| (*n).to_owned()).collect();
                let via = Some(self.at(via));
                self.listeners.choose(&self.core, Some(names), via).await
            }

            async fn listening(&self) -> Vec<String> {
                let on = self.listeners.addresses().await;
                on.iter().map(|a| a.ip().to_string()).collect()
            }

            async fn stored(&self) -> Option<Vec<String>> {
                self.core.web_interfaces().await.unwrap()
            }

            /// Open the link's page and confirm, as a browser there does.
            async fn confirm(&self, at: &str, token: &str) -> String {
                let addr = self.at(at);
                let body = format!(r#"{{"token":"{token}"}}"#);
                let mut s = TcpStream::connect(addr).await.unwrap();
                let request = format!(
                    "POST /api/v1/network/web/confirm HTTP/1.1\r\nHost: {addr}\r\n\
                     Origin: http://{addr}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(request.as_bytes()).await.unwrap();
                let mut answer = String::new();
                s.read_to_string(&mut answer).await.unwrap();
                answer
            }
        }

        fn token_of(now: &WebNetwork) -> String {
            let links = &now.trial.as_ref().unwrap().links;
            links[0].split_once("#token=").unwrap().1.to_owned()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_change_is_kept_once_a_new_address_confirms_it() {
            let m = start().await;
            // This machine's own address always stays, so whoever comes by it risks nothing.
            let now = m.choose(&["lan"], "127.0.0.1").await.unwrap();
            assert_eq!(now.trial, None);
            assert_eq!(m.listening().await, ["127.0.0.1", LAN]);
            assert_eq!(m.stored().await, Some(vec!["lan".into()]));

            let mut open = TcpStream::connect(m.at(LAN)).await.unwrap();
            let now = m.choose(&["vpn"], LAN).await.unwrap();
            let trial = now.trial.clone().unwrap();
            assert_eq!(trial.links.len(), 1, "{trial:?}");
            let page = format!("http://{}/keep-network#token=", m.at(VPN));
            assert!(trial.links[0].starts_with(&page), "{trial:?}");
            // Both are open for now, and a restart would undo it.
            assert_eq!(m.listening().await, ["127.0.0.1", LAN, VPN]);
            assert_eq!(m.stored().await, Some(vec!["lan".into()]));

            let token = token_of(&now);
            let r = m.confirm(VPN, &token.replace(['a', 'b', '1'], "0")).await;
            assert!(r.contains("trial_over"), "{r}");
            // The old address proves nothing.
            let r = m.confirm(LAN, &token).await;
            assert!(r.contains("wrong_address"), "{r}");
            let r = m.confirm(VPN, &token).await;
            assert!(r.starts_with("HTTP/1.1 204"), "{r}");
            // Opening the link again says the same, until there is another change.
            let r = m.confirm(VPN, &token).await;
            assert!(r.starts_with("HTTP/1.1 204"), "{r}");
            assert_eq!(m.stored().await, Some(vec!["vpn".into()]));
            assert_eq!(m.listening().await, ["127.0.0.1", VPN]);
            // What came in on the old address ends with it.
            let mut byte = [0];
            let ended = tokio::time::timeout(Duration::from_secs(10), open.read(&mut byte)).await;
            assert!(matches!(ended.unwrap(), Ok(0) | Err(_)));
            assert!(TcpStream::connect(m.at(LAN)).await.is_err());
            m.choose(&["vpn", "lan"], VPN).await.unwrap();
            let r = m.confirm(VPN, &token).await;
            assert!(r.contains("trial_over"), "{r}");
            m.core.shutdown().await.unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_change_nobody_confirms_is_undone() {
            let m = start().await;
            m.choose(&["lan"], "127.0.0.1").await.unwrap();
            let first = m.choose(&["vpn"], LAN).await.unwrap();
            // A second change before the first is confirmed still goes back to the start.
            let now = m.choose(&[], LAN).await.unwrap();
            assert!(now.trial.as_ref().unwrap().links[0].contains("//127.0.0.1:"));
            m.listeners.look().await;
            assert_eq!(m.listening().await, ["127.0.0.1", LAN]);
            m.listeners
                .inner
                .state
                .lock()
                .await
                .trial
                .as_mut()
                .unwrap()
                .ends = Instant::now();
            m.listeners.look().await;
            let after = m.listeners.status().await.unwrap();
            assert_eq!(after.interfaces, Some(vec!["lan".into()]));
            assert_eq!(after.trial, None);
            assert_eq!(m.listening().await, ["127.0.0.1", LAN]);
            for late in [&first, &now] {
                let r = m.confirm("127.0.0.1", &token_of(late)).await;
                assert!(r.contains("trial_over"), "{r}");
            }
            // One that can't be reached at all isn't tried.
            let r = m.choose(&["gone"], LAN).await;
            assert!(matches!(r, Err(ChangeError::Unreachable)), "{r:?}");
            assert_eq!(m.listening().await, ["127.0.0.1", LAN]);
            assert_eq!(m.stored().await, Some(vec!["lan".into()]));
            m.core.shutdown().await.unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn follows_an_interface_that_goes_and_returns() {
            let m = start().await;
            m.choose(&["lan", "vpn"], "127.0.0.1").await.unwrap();
            let vpn = m.interfaces.lock().unwrap().pop().unwrap();
            m.listeners.look().await;
            assert_eq!(m.listening().await, ["127.0.0.1", LAN]);
            m.interfaces.lock().unwrap().push(vpn);
            m.listeners.look().await;
            assert_eq!(m.listening().await, ["127.0.0.1", LAN, VPN]);
            m.core.shutdown().await.unwrap();
        }
    }
}
