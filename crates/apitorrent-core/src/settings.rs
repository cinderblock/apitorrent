//! Instance settings, and the pure decisions built on them: which group a torrent belongs
//! to, and which torrents the queue lets run.

use apitorrent_text::{Text, text};
use std::collections::HashSet;
use std::net::IpAddr;

use apitorrent_engine::limits::GroupLimits;
use apitorrent_engine::netif;
use apitorrent_engine::{NetworkMember, NetworkSet, Networks, SessionConfig, UplinkReport};
use apitorrent_types::network::{self, NetworkChoice, NetworkSettings, ProxyWay, WebRtcSettings};
use apitorrent_types::spaces::Space;
use apitorrent_types::trash::MAX_KEEP_DAYS;
use apitorrent_types::{GroupSettings, QueueSettings, Settings};

/// The settings a fresh instance starts with, taken from the session configuration (the
/// daemon's command line). Stored settings replace them after the first change.
pub fn defaults(session: &SessionConfig) -> Settings {
    Settings {
        download_rate: session.download_rate,
        upload_rate: session.upload_rate,
        max_connections: clamp_u32(session.max_connections),
        max_half_open: clamp_u32(session.max_half_open),
        max_open_files: clamp_u32(session.max_open_files),
        connect_rate: u32::try_from(session.connect_rate).unwrap_or(u32::MAX),
        min_free_space: 0,
        reserve_space: false,
        queue: QueueSettings::default(),
        downloads: apitorrent_types::downloads::DownloadSettings::default(),
        groups: Vec::new(),
        naming: apitorrent_types::NamingPolicy::Portable,
        library: apitorrent_types::LibrarySettings::default(),
        encryption: encryption_setting(session.encryption),
        seed_limits: apitorrent_types::SeedLimits::default(),
        peer_port: session.listen_port(),
        dht_port: session
            .dht
            .as_ref()
            .and_then(|d| d.bind_v4.or(d.bind_v6))
            .map_or(0, |a| a.port()),
        discovery: apitorrent_types::DiscoverySettings {
            dht: session.dht.is_some(),
            lsd: session.lsd.is_some(),
            ..apitorrent_types::DiscoverySettings::default()
        },
        file_order: apitorrent_types::files::FileOrder::default(),
        move_completed: apitorrent_types::files::MoveCompleted::default(),
        unpack: apitorrent_types::unpack::Unpack::default(),
        unpack_passwords: None,
        unpack_password_count: 0,
        usenet: apitorrent_types::usenet::UsenetSettings::default(),
        unfinished: apitorrent_types::files::UnfinishedFiles::default(),
        skip_files: apitorrent_types::files::SkipFiles::default(),
        top_folder: apitorrent_types::files::TopFolder::default(),
        new_torrent_trackers: Vec::new(),
        watch_folders: Vec::new(),
        cross_seed: apitorrent_types::cross_seed::CrossSeedSettings::default(),
        proxy: apitorrent_types::ProxySettings::default(),
        blocklist: apitorrent_types::blocklist::BlocklistSettings::default(),
        peer_countries: apitorrent_types::countries::PeerCountriesSettings::default(),
        alt_speeds: apitorrent_types::speeds::AltSpeeds::default(),
        trash: apitorrent_types::trash::TrashSettings::default(),
        read_only_folder: apitorrent_types::read_only_folder::ReadOnlyFolder::default(),
        backup: apitorrent_types::backup::BackupSettings::default(),
        media: apitorrent_types::media::MediaSettings::default(),
        networks: Some(NetworkSettings::default()),
        i2p: Some(apitorrent_types::i2p::I2pSettings::default()),
        webrtc: Some(WebRtcSettings::default()),
        mcp: apitorrent_types::McpSettings::default(),
    }
}

/// The settings as the database has them, or the defaults when it has none. Settings that
/// don't parse are replaced by the defaults too, except for the network interfaces and WebRTC:
/// losing those would send traffic out another way.
///
/// # Errors
///
/// The stored settings can't be read at all, so the interfaces to use aren't known.
pub fn from_stored(stored: Option<&str>, session: &SessionConfig) -> Result<Settings, Text> {
    let Some(json) = stored else {
        return Ok(defaults(session));
    };
    let networks = Some(stored_networks(json).map_err(|e| {
        text!("the stored settings can't be read, so the network interfaces to use aren't known"; e)
    })?);
    let settings = serde_json::from_str::<Settings>(json).unwrap_or_else(|error| {
        tracing::warn!(%error, "stored settings don't parse; using defaults");
        defaults(session)
    });
    let mut settings = Settings {
        networks,
        // `None` before torrents could be on I2P.
        i2p: Some(settings.i2p.unwrap_or_default()),
        webrtc: Some(stored_webrtc(json)),
        ..settings
    };
    // `None` before there was a choice.
    settings.proxy.way.get_or_insert_default();
    if let Some(i2p) = &mut settings.i2p {
        i2p.way.get_or_insert_default();
    }
    Ok(settings)
}

/// What an update of the settings doesn't say about the ways to the proxy and the I2P router
/// stays as it is: a password, which the API never gives out, and the ways, which a client that
/// doesn't know them leaves out.
pub(crate) fn keep_unsaid(new: &mut Settings, now: &Settings) {
    let password = |new: &mut Option<String>, now: Option<&String>| match new.as_deref() {
        None => *new = now.cloned(),
        Some("") => *new = None,
        Some(_) => {}
    };
    password(&mut new.proxy.password, now.proxy.password.as_ref());
    new.proxy.password_set = false;
    password(&mut new.backup.passphrase, now.backup.passphrase.as_ref());
    new.backup.passphrase_set = false;
    password(&mut new.media.covers.token, now.media.covers.token.as_ref());
    new.media.covers.token_set = false;
    if new.proxy.way.is_none() {
        new.proxy.way.clone_from(&now.proxy.way);
    }
    let Some(i2p) = &mut new.i2p else {
        new.i2p.clone_from(&now.i2p);
        return;
    };
    let before = now.i2p.as_ref();
    if i2p.way.is_none() {
        i2p.way = before.and_then(|b| b.way.clone());
    }
    if let Some(own) = i2p.own_proxy_mut() {
        let before = before.and_then(apitorrent_types::i2p::I2pSettings::own_proxy);
        password(&mut own.password, before.and_then(|p| p.password.as_ref()));
        own.password_set = false;
    }
}

/// The stored WebRTC settings: the defaults when they are from before there were any, and off
/// when they can't be read.
fn stored_webrtc(json: &str) -> WebRtcSettings {
    #[derive(serde::Deserialize)]
    struct Stored {
        webrtc: Option<WebRtcSettings>,
    }
    match serde_json::from_str::<Stored>(json) {
        Ok(stored) => stored.webrtc.unwrap_or_default(),
        Err(_) => WebRtcSettings {
            enabled: false,
            ..WebRtcSettings::default()
        },
    }
}

/// The engine's WebRTC settings for these. A STUN server that isn't one was refused when it was
/// set.
pub fn webrtc(s: &Settings) -> apitorrent_engine::WebRtc {
    let s = s.webrtc.clone().unwrap_or_default();
    apitorrent_engine::WebRtc {
        on: s.enabled,
        stun: s.stun_server.parse().ok(),
    }
}

/// Which network interfaces the stored settings name. Those from before there could be
/// several have one, as `bind`.
fn stored_networks(json: &str) -> serde_json::Result<NetworkSettings> {
    #[derive(serde::Deserialize)]
    struct Stored {
        networks: Option<NetworkSettings>,
        bind: Option<NetworkChoice>,
    }
    let stored: Stored = serde_json::from_str(json)?;
    Ok(stored.networks.unwrap_or_else(|| NetworkSettings {
        interfaces: stored
            .bind
            .into_iter()
            .filter(|b| !b.interface.is_empty())
            .collect(),
        ..NetworkSettings::default()
    }))
}

/// The set the engine uses for these settings.
pub fn network_set(s: &NetworkSettings) -> NetworkSet {
    let member = |c: &NetworkChoice| NetworkMember {
        binding: netif::Binding {
            interface: c.interface.trim().to_owned(),
            // Validated when they were set.
            dns: c.dns.iter().filter_map(|d| d.trim().parse().ok()).collect(),
        },
        port: (c.peer_port != 0).then_some(c.peer_port),
        backup: c.backup,
    };
    NetworkSet {
        members: s.interfaces.iter().map(member).collect(),
        private_on_all: s.private_on_all,
    }
}

/// Which network interfaces the engine uses.
pub fn networks<'a>(s: &Settings, spaces: impl IntoIterator<Item = &'a Space>) -> Networks {
    let own = |s: &Space| {
        let own = s.settings.networks.as_ref()?.own.as_ref()?;
        Some((crate::engine_space(s.id), network_set(own)))
    };
    Networks {
        server: s.networks.as_ref().map(network_set).unwrap_or_default(),
        spaces: spaces.into_iter().filter_map(own).collect(),
    }
}

/// At most this many interfaces in a set: each keeps sockets of its own open.
const MAX_INTERFACES: usize = 16;

pub(crate) fn validate_networks(s: &NetworkSettings) -> Result<(), Text> {
    if s.interfaces.len() > MAX_INTERFACES {
        return Err(text!(
            "at most {most} network interfaces can be used",
            most = MAX_INTERFACES
        ));
    }
    let mut names = HashSet::new();
    for c in &s.interfaces {
        // An interface that isn't there now may come later, so only its form is checked.
        let name = c.interface.trim();
        validate_interface(name)?;
        if !names.insert(name) {
            return Err(text!("the network interface {name} is listed twice", name));
        }
        if let Some(bad) = c.dns.iter().find(|d| d.trim().parse::<IpAddr>().is_err()) {
            return Err(text!(
                "\"{bad}\" is not an IP address; DNS servers are given by address",
                bad
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_interface(name: &str) -> Result<(), Text> {
    let bare = name.trim();
    if bare.is_empty() || bare.len() > 255 || bare.chars().any(char::is_control) {
        return Err(text!(
            "\"{name}\" is not the name of a network interface",
            name
        ));
    }
    Ok(())
}

/// How a network interface is, and what it has when it is up. `None` for what isn't one.
pub(crate) fn link_and_state(
    path: netif::Path,
) -> Option<(Option<netif::Link>, network::NetworkState)> {
    use network::NetworkState;
    Some(match path {
        netif::Path::Up(l) => (Some(l), NetworkState::Up),
        netif::Path::Down { why, .. } => (
            None,
            match why {
                netif::Why::Missing => NetworkState::Missing,
                netif::Why::Off => NetworkState::Off,
                netif::Why::NoAddress => NetworkState::NoAddress,
            },
        ),
        netif::Path::Any | netif::Path::Standby | netif::Path::Overlay => return None,
    })
}

/// How the interfaces of a set are doing; empty when it is any interface.
pub(crate) fn network_statuses(uplinks: Vec<UplinkReport>) -> Vec<network::NetworkStatus> {
    use network::NetworkStatus;
    uplinks
        .into_iter()
        .filter_map(|u| {
            let (link, state) = link_and_state(u.path)?;
            let address = |ip: Option<IpAddr>| ip.map(|ip| ip.to_string());
            Some(NetworkStatus {
                interface: u.interface?,
                state,
                backup: u.backup,
                in_use: u.in_use,
                ipv4: address(link.as_ref().and_then(|l| l.source(false))),
                ipv6: address(link.as_ref().and_then(|l| l.source(true))),
                dns: link
                    .iter()
                    .flat_map(netif::Link::dns_servers)
                    .map(|ip| ip.to_string())
                    .collect(),
                problem: u.problem,
                peer_port: u.peer_port,
                port_forward: u.port_mapping.map(crate::port_forward),
                reachability: crate::reachability(&u.reachability),
            })
        })
        .collect()
}

/// This machine's network interfaces, the ones that can be used first. Reads the system's
/// tables.
pub(crate) fn network_interfaces() -> Vec<network::NetworkInterface> {
    let mut all: Vec<_> = netif::interfaces()
        .into_iter()
        // Nothing beyond this machine is reached through loopback.
        .filter(|i| !i.loopback)
        .map(|i| network::NetworkInterface {
            addresses: i
                .usable_addresses()
                .iter()
                .map(ToString::to_string)
                .collect(),
            up: i.up,
            name: i.name,
        })
        .collect();
    all.sort_by_key(|i| (!i.up || i.addresses.is_empty(), i.name.to_lowercase()));
    all
}

/// The engine's proxy settings; `None` when there is no proxy.
pub fn proxy_settings(s: &Settings) -> Option<apitorrent_engine::ProxySettings> {
    use apitorrent_engine::Way;
    let p = &s.proxy;
    Some(apitorrent_engine::ProxySettings {
        proxy: engine_proxy(p)?,
        way: match p.way.as_ref() {
            None | Some(ProxyWay::AsTorrents) => Way::AsTorrents,
            Some(ProxyWay::Own { interface }) => own_way(s, interface),
            Some(ProxyWay::Direct) => Way::Direct,
        },
        peers: p.proxy_peers,
        trackers: p.proxy_trackers,
        force: p.force,
    })
}

/// A way over this interface alone, which asks the DNS servers chosen for it, if it is one of
/// the torrents' too.
pub(crate) fn own_way(s: &Settings, interface: &str) -> apitorrent_engine::Way {
    let interface = interface.trim();
    let chosen = s.networks.iter().flat_map(|n| &n.interfaces);
    let same = chosen.filter(|c| c.interface.trim() == interface);
    apitorrent_engine::Way::Own(netif::Binding {
        interface: interface.to_owned(),
        dns: same
            .flat_map(|c| &c.dns)
            .filter_map(|d| d.trim().parse().ok())
            .collect(),
    })
}

/// The proxy itself; `None` when there is none.
pub(crate) fn engine_proxy(
    p: &apitorrent_types::ProxySettings,
) -> Option<apitorrent_engine::Proxy> {
    use apitorrent_engine::ProxyKind;
    use apitorrent_types::ProxyType;
    let kind = match p.kind {
        ProxyType::None => return None,
        ProxyType::Socks4 => ProxyKind::Socks4,
        ProxyType::Socks5 => ProxyKind::Socks5,
        ProxyType::Http => ProxyKind::Http,
    };
    let password = p.password.clone().unwrap_or_default();
    let credentials =
        (!p.username.is_empty() || !password.is_empty()).then(|| apitorrent_engine::Credentials {
            username: p.username.clone(),
            password,
        });
    Some(apitorrent_engine::Proxy {
        credentials,
        remote_dns: p.proxy_hostnames,
        ..apitorrent_engine::Proxy::new(kind, p.host.trim(), p.port)
    })
}

/// Whether the stored settings force everything through a proxy, so the session starts
/// without what can't go through one (see [`apitorrent_types::ProxySettings::force`]).
pub fn forces_proxy(s: &Settings) -> bool {
    s.proxy.force && s.proxy.kind != apitorrent_types::ProxyType::None
}

/// Reject proxy settings that can't be used.
pub(crate) fn validate_proxy(p: &apitorrent_types::ProxySettings) -> Result<(), Text> {
    use apitorrent_types::ProxyType;
    if let Some(ProxyWay::Own { interface }) = &p.way {
        validate_interface(interface)?;
    }
    if p.kind == ProxyType::None {
        return Ok(());
    }
    let host = p.host.trim();
    if host.is_empty() {
        return Err(text!("the proxy needs a host"));
    }
    if host
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "/@?#".contains(c))
    {
        return Err(text!("\"{host}\" is not a host name or address", host));
    }
    if p.port == 0 {
        return Err(text!("the proxy needs a port"));
    }
    let password = p.password.as_deref().unwrap_or_default();
    // SOCKS5 sends each in one length byte.
    if p.username.len() > 255 || password.len() > 255 {
        return Err(text!(
            "the proxy username and password must each be at most 255 bytes"
        ));
    }
    if p.username
        .chars()
        .chain(password.chars())
        .any(char::is_control)
    {
        return Err(text!(
            "the proxy username and password can't hold control characters"
        ));
    }
    if p.kind == ProxyType::Http && p.username.contains(':') {
        return Err(text!("an HTTP proxy username can't hold a colon"));
    }
    if !is_host(host) {
        return Err(text!("\"{host}\" is not a host name or address", host));
    }
    Ok(())
}

/// Whether something could be at this name or IP address, an IPv6 one with brackets or without.
fn is_host(host: &str) -> bool {
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<IpAddr>().is_ok() || url::Host::parse(host).is_ok()
}

/// The engine's policy for an encryption setting.
pub fn encryption_policy(e: apitorrent_types::EncryptionPolicy) -> apitorrent_mse::Policy {
    use apitorrent_mse::{Policy, Preference};
    use apitorrent_types::EncryptionPolicy as E;
    match e {
        E::Disabled => Policy::Disabled,
        E::Enabled => Policy::Enabled(Preference::Rc4),
        E::PreferPlaintext => Policy::Enabled(Preference::Plaintext),
        E::Required => Policy::Required,
    }
}

/// The setting for an engine policy.
pub fn encryption_setting(p: apitorrent_mse::Policy) -> apitorrent_types::EncryptionPolicy {
    use apitorrent_mse::{Policy, Preference};
    use apitorrent_types::EncryptionPolicy as E;
    match p {
        Policy::Disabled => E::Disabled,
        Policy::Enabled(Preference::Rc4) => E::Enabled,
        Policy::Enabled(Preference::Plaintext) => E::PreferPlaintext,
        Policy::Required => E::Required,
    }
}

fn clamp_u32(v: usize) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// Reject settings that can't be applied.
pub fn validate(s: &Settings) -> Result<(), Text> {
    let ratio_ok = |l: &apitorrent_types::SeedLimits| l.ratio.is_finite() && l.ratio >= 0.0;
    if !ratio_ok(&s.seed_limits)
        || s.groups
            .iter()
            .filter_map(|g| g.seed_limits.as_ref())
            .any(|l| !ratio_ok(l))
    {
        return Err(text!("a seed ratio must be a number, 0 or more"));
    }
    crate::files::validate_move(&s.move_completed)?;
    for g in &s.groups {
        if let Some(m) = &g.move_completed {
            crate::files::validate_move(m).map_err(|e| text!("group {name}", name = g.name; e))?;
        }
        if let Some(u) = &g.unpack {
            crate::unpack::validate(u).map_err(|e| text!("group {name}", name = g.name; e))?;
        }
    }
    crate::unpack::validate(&s.unpack)?;
    crate::unpack::validate_passwords(s.unpack_passwords.as_deref().unwrap_or_default())?;
    crate::unfinished::validate(&s.unfinished)?;
    crate::skip::validate(&s.skip_files)?;
    crate::backup::validate(&s.backup)?;
    crate::media::validate(&s.media)?;
    crate::cross_seed::validate(&s.cross_seed)?;
    if s.trash.keep_days > MAX_KEEP_DAYS {
        return Err(text!(
            "files can stay in the trash for at most {most} days; 0 keeps them until someone empties it",
            most = MAX_KEEP_DAYS
        ));
    }
    if s.peer_port != 0 && s.peer_port == s.dht_port {
        return Err(text!("the peer port and the DHT port must differ"));
    }
    validate_proxy(&s.proxy)?;
    if let Some(n) = &s.networks {
        validate_networks(n)?;
        if s.dht_port != 0 && n.interfaces.iter().any(|c| c.peer_port == s.dht_port) {
            return Err(text!("a peer port and the DHT port must differ"));
        }
    }
    if let Some(i2p) = &s.i2p {
        crate::i2p::validate(i2p)?;
    }
    if let Some(w) = &s.webrtc
        && !w.stun_server.trim().is_empty()
    {
        w.stun_server
            .parse::<apitorrent_engine::StunServer>()
            .map_err(Text::raw)?;
    }
    crate::blocklist::validate(&s.blocklist)?;
    crate::countries::validate(&s.peer_countries)?;
    crate::speeds::validate(&s.alt_speeds)?;
    let mut names = HashSet::new();
    let mut labels = HashSet::new();
    for g in &s.groups {
        let name = g.name.trim();
        if name.is_empty() {
            return Err(text!("a group needs a name"));
        }
        if !names.insert(name.to_owned()) {
            return Err(text!("two groups are called \"{name}\"", name));
        }
        for l in &g.labels {
            if !labels.insert(l.clone()) {
                return Err(text!(
                    "label \"{label}\" is in more than one group",
                    label = l
                ));
            }
        }
    }
    Ok(())
}

pub fn group_limits(g: &GroupSettings) -> GroupLimits {
    GroupLimits {
        download_rate: g.download_rate,
        upload_rate: g.upload_rate,
        max_connections: g.max_connections as usize,
    }
}

/// The group a torrent with `label` belongs to.
pub fn group_for<'a>(settings: &'a Settings, label: Option<&str>) -> Option<&'a str> {
    let label = label?;
    settings
        .groups
        .iter()
        .find(|g| g.labels.iter().any(|l| l == label))
        .map(|g| g.name.as_str())
}

/// One torrent as the queue sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct QueueItem {
    pub id: String,
    pub position: u32,
    /// Every wanted piece is downloaded.
    pub finished: bool,
    /// Started by force.
    pub forced: bool,
    /// Running, but below the slow rate for long enough (and the queue ignores slow
    /// torrents).
    pub slow: bool,
    /// Still downloading, and waiting for free space on its disk (see `disk_floor`).
    pub no_room: bool,
}

/// Which of `items` may run, in queue order: the first downloads up to the download limit,
/// the first finished torrents up to the seed limit, and no more than the total limit. 0
/// means unlimited. `items` are the torrents not paused by the user and not in error.
///
/// A slow torrent (see [`QueueItem::slow`]) skips the download and seed limits and takes
/// no slot there, but still counts toward the total, as in libtorrent. Slow torrents are
/// placed first, so a fast torrent can't push an already running slow one off the total,
/// only for it to restart, lose its slowness and come back, over and over.
///
/// A forced torrent always runs. It is counted before all others, so they make room for it.
///
/// Downloads that wait for free space come after the others, so they don't hold up those
/// on another disk.
pub fn plan(items: &[QueueItem], q: &QueueSettings) -> HashSet<String> {
    let mut order: Vec<&QueueItem> = items.iter().collect();
    order.sort_by(|a, b| {
        (a.no_room, a.position)
            .cmp(&(b.no_room, b.position))
            .then_with(|| a.id.cmp(&b.id))
    });
    let under = |count: u32, limit: u32| limit == 0 || count < limit;
    let (mut downloads, mut seeds, mut total) = (0, 0, 0);
    let mut active = HashSet::new();
    for item in order.iter().filter(|i| i.forced) {
        if !item.slow {
            if item.finished {
                seeds += 1;
            } else {
                downloads += 1;
            }
        }
        total += 1;
        active.insert(item.id.clone());
    }
    for item in order.iter().filter(|i| i.slow && !i.forced) {
        if under(total, q.max_active) {
            total += 1;
            active.insert(item.id.clone());
        }
    }
    for item in order.iter().filter(|i| !i.slow && !i.forced) {
        let fits = if item.finished {
            under(seeds, q.max_active_seeds)
        } else {
            under(downloads, q.max_active_downloads)
        } && under(total, q.max_active);
        if fits {
            if item.finished {
                seeds += 1;
            } else {
                downloads += 1;
            }
            total += 1;
            active.insert(item.id.clone());
        }
    }
    active
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_types::{ProxySettings, ProxyType};

    fn socks5() -> ProxySettings {
        ProxySettings {
            kind: ProxyType::Socks5,
            host: " proxy.example ".into(),
            port: 1080,
            username: "me".into(),
            password: Some("secret".into()),
            ..ProxySettings::default()
        }
    }

    #[test]
    fn what_an_update_leaves_out_stays() {
        use apitorrent_types::i2p::{I2pSettings, RouterProxy, RouterWay};
        let own = |password: Option<&str>| RouterWay::Own {
            interface: None,
            proxy: Some(RouterProxy {
                kind: ProxyType::Http,
                host: "other.example".into(),
                port: 3128,
                username: "me".into(),
                password: password.map(str::to_owned),
                password_set: false,
            }),
        };
        let i2p = |way| {
            Some(I2pSettings {
                way,
                ..I2pSettings::default()
            })
        };
        let now = Settings {
            proxy: ProxySettings {
                way: Some(ProxyWay::Direct),
                ..socks5()
            },
            i2p: i2p(Some(own(Some("hush")))),
            ..defaults(&SessionConfig::default())
        };
        let password = |s: &Settings| {
            let own = s.i2p.as_ref().unwrap().own_proxy().unwrap();
            assert!(!own.password_set);
            own.password.clone()
        };
        // As from a client that has never heard of the ways.
        let mut json = serde_json::to_value(now.clone().redacted()).unwrap();
        assert!(!json.to_string().contains("hush"), "{json}");
        json["proxy"].as_object_mut().unwrap().remove("way");
        json["i2p"].as_object_mut().unwrap().remove("way");
        let mut new: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(new.proxy.way, None);
        keep_unsaid(&mut new, &now);
        assert_eq!(new.proxy, now.proxy);
        assert_eq!(new.i2p.unwrap().way, now.i2p.as_ref().unwrap().way);
        // As from the web UI, which sends back what it was given.
        let mut new = now.clone().redacted();
        keep_unsaid(&mut new, &now);
        assert_eq!(password(&new).as_deref(), Some("hush"));
        new.i2p = i2p(Some(own(Some(""))));
        keep_unsaid(&mut new, &now);
        assert_eq!(password(&new), None);
        new.i2p = i2p(Some(RouterWay::Direct));
        keep_unsaid(&mut new, &now);
        assert_eq!(new.i2p.unwrap().way, Some(RouterWay::Direct));
    }

    fn choice(interface: &str, dns: &[&str]) -> NetworkChoice {
        NetworkChoice {
            interface: interface.into(),
            dns: dns.iter().map(|d| (*d).to_owned()).collect(),
            ..NetworkChoice::default()
        }
    }

    #[test]
    fn unreadable_settings_keep_the_interfaces() {
        let session = SessionConfig::default();
        let read = |json: &str| from_stored(Some(json), &session);
        let any = Networks::default();
        assert_eq!(networks(&from_stored(None, &session).unwrap(), []), any);
        // Settings from another version: they don't parse, but the interfaces are kept.
        let json = r#"{"networks": {"interfaces": [
            {"interface": "wg0", "dns": ["10.2.0.1"], "peerPort": 51000},
            {"interface": "eth0", "backup": true}
        ]}}"#;
        let kept = read(json).unwrap();
        let member = |interface: &str, dns: &[&str], port, backup| NetworkMember {
            binding: netif::Binding {
                interface: interface.into(),
                dns: dns.iter().map(|d| d.parse().unwrap()).collect(),
            },
            port,
            backup,
        };
        assert_eq!(
            networks(&kept, []).server.members,
            [
                member("wg0", &["10.2.0.1"], Some(51000), false),
                member("eth0", &[], None, true)
            ]
        );
        assert_eq!(
            Settings {
                networks: defaults(&session).networks,
                ..kept
            },
            defaults(&session)
        );
        // Without any they were never set. When they can't be read, nothing may start.
        assert_eq!(networks(&read("{}").unwrap(), []), any);
        assert!(read(r#"{"networks": {"interfaces": 7}}"#).is_err());
        // WebRTC stays off when it was, and when that can't be read.
        for webrtc in [r#"{"enabled": false}"#, "7"] {
            let json = format!(r#"{{"maxConnections": "many", "webrtc": {webrtc}}}"#);
            assert!(!super::webrtc(&read(&json).unwrap()).on, "{webrtc}");
        }
        assert!(super::webrtc(&read("{}").unwrap()).on);
        assert!(read(r#"{"networks": {"interfaces": [{"backup": true}]}}"#).is_err());
        assert!(read("{").is_err());
        // Settings stored before there were any.
        let mut old = serde_json::to_value(defaults(&session)).unwrap();
        old.as_object_mut().unwrap().remove("networks");
        assert_eq!(read(&old.to_string()).unwrap(), defaults(&session));
    }

    #[test]
    fn the_one_interface_stored_before_becomes_a_set() {
        let session = SessionConfig::default();
        let mut old = serde_json::to_value(defaults(&session)).unwrap();
        let fields = old.as_object_mut().unwrap();
        fields.remove("networks");
        fields.insert(
            "bind".into(),
            serde_json::json!({ "interface": "wg0", "dns": ["10.2.0.1"] }),
        );
        let read = from_stored(Some(&old.to_string()), &session).unwrap();
        let mut expected = defaults(&session);
        expected.networks = Some(NetworkSettings {
            interfaces: vec![choice("wg0", &["10.2.0.1"])],
            private_on_all: false,
        });
        assert_eq!(read, expected);
        // Also when the rest doesn't parse; and one that can't be read stops the start.
        let rest = from_stored(Some(r#"{"bind": {"interface": "wg0"}}"#), &session).unwrap();
        assert_eq!(rest.networks.unwrap().interfaces, [choice("wg0", &[])]);
        assert!(from_stored(Some(r#"{"bind": {"interface": 7}}"#), &session).is_err());
        // Any interface.
        let any = from_stored(Some(r#"{"bind": {"interface": "", "dns": []}}"#), &session);
        assert_eq!(any.unwrap(), defaults(&session));
    }

    #[test]
    fn interface_validation() {
        let with = |interfaces: &[NetworkChoice]| {
            let mut s = defaults(&SessionConfig::default());
            s.networks = Some(NetworkSettings {
                interfaces: interfaces.to_vec(),
                private_on_all: false,
            });
            s
        };
        // One that isn't there now is fine.
        let good = [
            choice("no such interface", &[]),
            choice("wg0", &["10.2.0.1", "fd00::1"]),
        ];
        assert_eq!(validate(&with(&good)), Ok(()));
        for bad in [
            choice("wg1", &["dns.example"]),
            choice("wg\u{7}0", &[]),
            choice("  ", &[]),
            choice("", &[]),
            choice(" wg0", &[]),
        ] {
            assert!(validate(&with(&[good[1].clone(), bad])).is_err());
        }
        let mut s = with(&good);
        s.dht_port = 5000;
        s.networks.as_mut().unwrap().interfaces[1].peer_port = 5000;
        assert!(validate(&s).is_err());
        s.dht_port = 5001;
        assert_eq!(validate(&s), Ok(()));
    }

    #[test]
    fn proxy_maps_to_the_engine() {
        assert_eq!(engine_proxy(&ProxySettings::default()), None);
        let mut p = socks5();
        p.proxy_trackers = false;
        p.proxy_hostnames = false;
        let session = SessionConfig::default();
        let with = |proxy: &ProxySettings| Settings {
            proxy: proxy.clone(),
            ..defaults(&session)
        };
        let e = proxy_settings(&with(&p)).unwrap();
        assert_eq!(e.proxy.kind, apitorrent_engine::ProxyKind::Socks5);
        assert_eq!(e.proxy.host, "proxy.example");
        assert!(!e.proxy.remote_dns);
        assert!(e.peers && !e.trackers && !e.force);
        let c = e.proxy.credentials.unwrap();
        assert_eq!((c.username.as_str(), c.password.as_str()), ("me", "secret"));
        // No username and no password: no authentication.
        p.username.clear();
        p.password = None;
        assert_eq!(engine_proxy(&p).unwrap().credentials, None);
    }

    #[test]
    fn proxy_validation() {
        let mut s = defaults(&SessionConfig::default());
        s.proxy = socks5();
        assert_eq!(validate(&s), Ok(()));
        // Anything goes while the proxy is off.
        s.proxy.kind = ProxyType::None;
        s.proxy.host.clear();
        assert_eq!(validate(&s), Ok(()));
        let bad = [
            ProxySettings {
                host: String::new(),
                ..socks5()
            },
            ProxySettings {
                host: "a b".into(),
                ..socks5()
            },
            ProxySettings {
                host: "user@host".into(),
                ..socks5()
            },
            ProxySettings {
                port: 0,
                ..socks5()
            },
            ProxySettings {
                password: Some("x".repeat(256)),
                ..socks5()
            },
            ProxySettings {
                username: "a\nb".into(),
                ..socks5()
            },
            ProxySettings {
                kind: ProxyType::Http,
                username: "a:b".into(),
                ..socks5()
            },
        ];
        for p in bad {
            s.proxy = p.clone();
            assert!(validate(&s).is_err(), "{p:?}");
        }
        s.proxy = ProxySettings {
            host: "::1".into(),
            ..socks5()
        };
        assert_eq!(validate(&s), Ok(()));
    }

    #[test]
    fn force_needs_a_proxy() {
        let mut s = defaults(&SessionConfig::default());
        s.proxy.force = true;
        assert!(!forces_proxy(&s));
        s.proxy.kind = ProxyType::Http;
        assert!(forces_proxy(&s));
    }

    #[test]
    fn redaction() {
        let mut s = defaults(&SessionConfig::default());
        s.proxy = socks5();
        let r = s.clone().redacted();
        assert_eq!(r.proxy.password, None);
        assert!(r.proxy.password_set);
        let json = serde_json::to_string(&r).unwrap();
        assert!(
            !json.contains("secret") && !json.contains("\"password\""),
            "{json}"
        );
        s.proxy.password = Some(String::new());
        assert!(!s.redacted().proxy.password_set);
    }

    #[test]
    fn the_token_for_covers() {
        let mut now = defaults(&SessionConfig::default());
        now.media.covers.token = Some("hush".into());
        let shown = now.clone().redacted();
        assert!(shown.media.covers.token_set);
        assert!(!serde_json::to_string(&shown).unwrap().contains("hush"));
        let mut new = shown.clone();
        keep_unsaid(&mut new, &now);
        assert_eq!(new.media, now.media);
        let mut new = shown;
        new.media.covers.token = Some(String::new());
        keep_unsaid(&mut new, &now);
        assert_eq!(new.media.covers.token, None);
    }

    fn item(id: &str, position: u32, finished: bool) -> QueueItem {
        QueueItem {
            id: id.into(),
            position,
            finished,
            forced: false,
            slow: false,
            no_room: false,
        }
    }

    #[test]
    fn downloads_without_room_come_last() {
        let full = |id: &str, position: u32| QueueItem {
            no_room: true,
            ..item(id, position, false)
        };
        let items = [
            full("d0", 0),
            item("d1", 1, false),
            full("d2", 2),
            item("d3", 3, false),
        ];
        let run = |n: u32| {
            let q = QueueSettings {
                max_active_downloads: n,
                ..QueueSettings::default()
            };
            let mut ids: Vec<String> = plan(&items, &q).into_iter().collect();
            ids.sort();
            ids
        };
        assert_eq!(run(2), ["d1", "d3"]);
        assert_eq!(run(3), ["d0", "d1", "d3"], "in their own order after that");
    }

    fn sorted(active: &HashSet<String>) -> Vec<&str> {
        let mut got: Vec<&str> = active.iter().map(String::as_str).collect();
        got.sort_unstable();
        got
    }

    #[test]
    fn slow_torrents_free_their_slots() {
        let slow = |id: &str, position: u32, finished: bool| QueueItem {
            slow: true,
            ..item(id, position, finished)
        };
        let items = [
            slow("d0", 0, false),
            item("d1", 1, false),
            item("d2", 2, false),
            slow("s3", 3, true),
            item("s4", 4, true),
        ];
        let q = QueueSettings {
            max_active_downloads: 1,
            max_active_seeds: 1,
            ..QueueSettings::default()
        };
        // d0 and s3 are slow, so d1 and s4 get the slots.
        assert_eq!(sorted(&plan(&items, &q)), ["d0", "d1", "s3", "s4"]);

        // The total limit still binds slow torrents, and they keep their place in it.
        let q = QueueSettings { max_active: 3, ..q };
        assert_eq!(sorted(&plan(&items, &q)), ["d0", "d1", "s3"]);
    }

    #[test]
    fn forced_torrents_always_run_and_take_slots() {
        let forced = |id: &str, position: u32, finished: bool| QueueItem {
            forced: true,
            ..item(id, position, finished)
        };
        let items = [
            item("d0", 0, false),
            item("d1", 1, false),
            forced("d2", 2, false),
            item("s3", 3, true),
            forced("s4", 4, true),
            forced("s5", 5, true),
        ];
        let q = QueueSettings {
            max_active_downloads: 2,
            max_active_seeds: 1,
            ..QueueSettings::default()
        };
        // d2 leaves one download slot, and the forced seeds go over their limit.
        assert_eq!(sorted(&plan(&items, &q)), ["d0", "d2", "s4", "s5"]);

        // Over the total too, which leaves nothing for the others.
        let q = QueueSettings { max_active: 1, ..q };
        assert_eq!(sorted(&plan(&items, &q)), ["d2", "s4", "s5"]);

        // A slow one takes no download slot.
        let mut items = items;
        items[2].slow = true;
        let q = QueueSettings { max_active: 0, ..q };
        assert_eq!(sorted(&plan(&items, &q)), ["d0", "d1", "d2", "s4", "s5"]);
    }

    #[test]
    fn unlimited_runs_everything() {
        let items = [item("a", 0, false), item("b", 1, true)];
        assert_eq!(plan(&items, &QueueSettings::default()).len(), 2);
    }

    #[test]
    fn limits_apply_in_queue_order() {
        let items = [
            item("d3", 3, false),
            item("d1", 1, false),
            item("s0", 0, true),
            item("d2", 2, false),
            item("s4", 4, true),
            item("s5", 5, true),
        ];
        let q = QueueSettings {
            max_active_downloads: 2,
            max_active_seeds: 1,
            ..QueueSettings::default()
        };
        let active = plan(&items, &q);
        let mut got: Vec<&str> = active.iter().map(String::as_str).collect();
        got.sort_unstable();
        assert_eq!(got, ["d1", "d2", "s0"]);

        let q = QueueSettings {
            max_active: 2,
            ..QueueSettings::default()
        };
        let active = plan(&items, &q);
        let mut got: Vec<&str> = active.iter().map(String::as_str).collect();
        got.sort_unstable();
        assert_eq!(got, ["d1", "s0"]);
    }

    #[test]
    fn settings_round_trip_through_json() {
        let s = defaults(&SessionConfig::default());
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn groups_are_found_by_label_and_validated() {
        let mut s = defaults(&SessionConfig::default());
        s.groups.push(GroupSettings {
            name: "linux".into(),
            labels: vec!["iso".into(), "distro".into()],
            download_rate: 0,
            upload_rate: 0,
            max_connections: 0,
            seed_limits: None,
            file_order: None,
            move_completed: None,
            unpack: None,
        });
        assert_eq!(group_for(&s, Some("iso")), Some("linux"));
        assert_eq!(group_for(&s, Some("other")), None);
        assert_eq!(group_for(&s, None), None);
        assert!(validate(&s).is_ok());
        s.groups.push(GroupSettings {
            name: "dupe".into(),
            labels: vec!["iso".into()],
            download_rate: 0,
            upload_rate: 0,
            max_connections: 0,
            seed_limits: None,
            file_order: None,
            move_completed: None,
            unpack: None,
        });
        assert!(validate(&s).is_err());
    }
}
