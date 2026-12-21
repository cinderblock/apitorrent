//! Instance settings, and the pure decisions built on them: which group a torrent belongs
//! to, and which torrents the queue lets run.

use std::collections::HashSet;
use std::net::IpAddr;

use apitorrent_engine::SessionConfig;
use apitorrent_engine::limits::GroupLimits;
use apitorrent_engine::netif::{self, Net};
use apitorrent_types::network::{self, BindSettings};
use apitorrent_types::trash::MAX_KEEP_DAYS;
use apitorrent_types::{GroupSettings, QueueSettings, Settings};
use serde::Deserialize as _;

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
        queue: QueueSettings::default(),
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
        unfinished: apitorrent_types::files::UnfinishedFiles::default(),
        new_torrent_trackers: Vec::new(),
        watch_folders: Vec::new(),
        proxy: apitorrent_types::ProxySettings::default(),
        blocklist: apitorrent_types::blocklist::BlocklistSettings::default(),
        alt_speeds: apitorrent_types::speeds::AltSpeeds::default(),
        trash: apitorrent_types::trash::TrashSettings::default(),
        bind: Some(BindSettings::default()),
    }
}

/// The settings as the database has them, or the defaults when it has none. Settings that
/// don't parse are replaced by the defaults too, except for the network interface: losing
/// that would send traffic out another way.
///
/// # Errors
///
/// The stored settings can't be read at all, so the interface to use isn't known.
pub fn from_stored(stored: Option<&str>, session: &SessionConfig) -> Result<Settings, String> {
    let Some(json) = stored else {
        return Ok(defaults(session));
    };
    let error = match serde_json::from_str::<Settings>(json) {
        Ok(mut s) => {
            s.bind.get_or_insert_default();
            return Ok(s);
        }
        Err(e) => e,
    };
    let unknown = |e: serde_json::Error| {
        format!(
            "the stored settings can't be read, so the network interface to use isn't known: {e}"
        )
    };
    let raw: serde_json::Value = serde_json::from_str(json).map_err(unknown)?;
    let bind = match raw.get("bind") {
        None | Some(serde_json::Value::Null) => BindSettings::default(),
        Some(b) => BindSettings::deserialize(b).map_err(unknown)?,
    };
    tracing::warn!(%error, "stored settings don't parse; using defaults");
    Ok(Settings {
        bind: Some(bind),
        ..defaults(session)
    })
}

/// What the engine binds to; `None` for any interface.
pub fn binding(s: &Settings) -> Option<netif::Binding> {
    let b = s.bind.as_ref()?;
    let interface = b.interface.trim();
    (!interface.is_empty()).then(|| netif::Binding {
        interface: interface.to_owned(),
        // Validated when they were set.
        dns: b.dns.iter().filter_map(|d| d.trim().parse().ok()).collect(),
    })
}

fn validate_bind(b: &BindSettings) -> Result<(), String> {
    // An interface that isn't there now may come later, so only its form is checked.
    // Blanks alone mustn't pass for "any".
    let blank = !b.interface.is_empty() && b.interface.trim().is_empty();
    if blank || b.interface.len() > 255 || b.interface.chars().any(char::is_control) {
        return Err("that is not the name of a network interface".into());
    }
    if let Some(bad) = b.dns.iter().find(|d| d.trim().parse::<IpAddr>().is_err()) {
        return Err(format!(
            "{bad:?} is not an IP address; DNS servers are given by address"
        ));
    }
    Ok(())
}

/// How the interface traffic is bound to is doing; `None` when it may use any.
pub(crate) fn network_status(net: &Net, problem: Option<String>) -> Option<network::NetworkStatus> {
    use network::{NetworkState, NetworkStatus};
    Some(match net.path() {
        netif::Path::Any => return None,
        netif::Path::Up(l) => NetworkStatus {
            state: NetworkState::Up,
            ipv4: l.v4.map(|ip| ip.to_string()),
            ipv6: l.v6.map(|ip| ip.to_string()),
            dns: l.dns_servers().map(|ip| ip.to_string()).collect(),
            problem,
            interface: l.interface,
        },
        netif::Path::Down { interface, why } => NetworkStatus {
            interface,
            state: match why {
                netif::Why::Missing => NetworkState::Missing,
                netif::Why::Off => NetworkState::Off,
                netif::Why::NoAddress => NetworkState::NoAddress,
            },
            ipv4: None,
            ipv6: None,
            dns: Vec::new(),
            problem: None,
        },
    })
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
pub fn proxy_settings(
    p: &apitorrent_types::ProxySettings,
) -> Option<apitorrent_engine::ProxySettings> {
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
    Some(apitorrent_engine::ProxySettings {
        proxy: apitorrent_engine::Proxy {
            kind,
            host: p.host.trim().to_owned(),
            port: p.port,
            credentials,
            remote_dns: p.proxy_hostnames,
        },
        peers: p.proxy_peers,
        trackers: p.proxy_trackers,
        force: p.force,
    })
}

/// Whether the stored settings force everything through a proxy, so the session starts
/// without what can't go through one (see [`apitorrent_types::ProxySettings::force`]).
pub fn forces_proxy(s: &Settings) -> bool {
    s.proxy.force && s.proxy.kind != apitorrent_types::ProxyType::None
}

/// Reject proxy settings that can't be used.
pub(crate) fn validate_proxy(p: &apitorrent_types::ProxySettings) -> Result<(), String> {
    use apitorrent_types::ProxyType;
    if p.kind == ProxyType::None {
        return Ok(());
    }
    let host = p.host.trim();
    if host.is_empty() {
        return Err("the proxy needs a host".into());
    }
    if host
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "/@?#".contains(c))
    {
        return Err(format!("{host:?} is not a host name or address"));
    }
    if p.port == 0 {
        return Err("the proxy needs a port".into());
    }
    let password = p.password.as_deref().unwrap_or_default();
    // SOCKS5 sends each in one length byte.
    if p.username.len() > 255 || password.len() > 255 {
        return Err("the proxy username and password must each be at most 255 bytes".into());
    }
    if p.username
        .chars()
        .chain(password.chars())
        .any(char::is_control)
    {
        return Err("the proxy username and password can't hold control characters".into());
    }
    if p.kind == ProxyType::Http && p.username.contains(':') {
        return Err("an HTTP proxy username can't hold a colon".into());
    }
    let engine = proxy_settings(p).expect("a proxy kind");
    engine
        .proxy
        .url()
        .map_err(|_| format!("{host:?} is not a host name or address"))?;
    Ok(())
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
pub fn validate(s: &Settings) -> Result<(), String> {
    let ratio_ok = |l: &apitorrent_types::SeedLimits| l.ratio.is_finite() && l.ratio >= 0.0;
    if !ratio_ok(&s.seed_limits)
        || s.groups
            .iter()
            .filter_map(|g| g.seed_limits.as_ref())
            .any(|l| !ratio_ok(l))
    {
        return Err("a seed ratio must be a number, 0 or more".into());
    }
    crate::files::validate_move(&s.move_completed)?;
    for g in &s.groups {
        if let Some(m) = &g.move_completed {
            crate::files::validate_move(m).map_err(|e| format!("group {}: {e}", g.name))?;
        }
    }
    crate::unfinished::validate(&s.unfinished)?;
    if s.trash.keep_days > MAX_KEEP_DAYS {
        return Err(format!(
            "files can stay in the trash for at most {MAX_KEEP_DAYS} days; 0 keeps them until someone empties it"
        ));
    }
    if s.peer_port != 0 && s.peer_port == s.dht_port {
        return Err("the peer port and the DHT port must differ".into());
    }
    validate_proxy(&s.proxy)?;
    if let Some(b) = &s.bind {
        validate_bind(b)?;
    }
    crate::blocklist::validate(&s.blocklist)?;
    crate::speeds::validate(&s.alt_speeds)?;
    let mut names = HashSet::new();
    let mut labels = HashSet::new();
    for g in &s.groups {
        let name = g.name.trim();
        if name.is_empty() {
            return Err("a group needs a name".into());
        }
        if !names.insert(name.to_owned()) {
            return Err(format!("two groups are called {name:?}"));
        }
        for l in &g.labels {
            if !labels.insert(l.clone()) {
                return Err(format!("label {l:?} is in more than one group"));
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
    fn unreadable_settings_keep_the_interface() {
        let session = SessionConfig::default();
        let read = |json: &str| from_stored(Some(json), &session);
        assert_eq!(binding(&from_stored(None, &session).unwrap()), None);
        // Settings from another version: they don't parse, but the interface is kept.
        let kept = read(r#"{"bind": {"interface": "wg0", "dns": ["10.2.0.1"]}}"#).unwrap();
        let expected = netif::Binding {
            interface: "wg0".into(),
            dns: vec!["10.2.0.1".parse().unwrap()],
        };
        assert_eq!(binding(&kept), Some(expected));
        assert_eq!(
            Settings {
                bind: defaults(&session).bind,
                ..kept
            },
            defaults(&session)
        );
        // Without one it was never set. When it can't be read, nothing may start.
        assert_eq!(binding(&read("{}").unwrap()), None);
        assert!(read(r#"{"bind": {"interface": 7}}"#).is_err());
        assert!(read("{").is_err());
        // Settings stored before there was one.
        let mut old = serde_json::to_value(defaults(&session)).unwrap();
        old.as_object_mut().unwrap().remove("bind");
        assert_eq!(read(&old.to_string()).unwrap(), defaults(&session));
    }

    #[test]
    fn interface_validation() {
        let with = |interface: &str, dns: &[&str]| {
            let mut s = defaults(&SessionConfig::default());
            s.bind = Some(BindSettings {
                interface: interface.into(),
                dns: dns.iter().map(|d| (*d).to_owned()).collect(),
            });
            s
        };
        // One that isn't there now is fine.
        assert_eq!(validate(&with("no such interface", &[])), Ok(()));
        assert_eq!(validate(&with("wg0", &["10.2.0.1", "fd00::1"])), Ok(()));
        assert!(validate(&with("wg0", &["dns.example"])).is_err());
        assert!(validate(&with("wg\u{7}0", &[])).is_err());
        assert!(validate(&with("  ", &[])).is_err());
        assert_eq!(binding(&with("", &["10.2.0.1"])), None);
    }

    #[test]
    fn proxy_maps_to_the_engine() {
        assert_eq!(proxy_settings(&ProxySettings::default()), None);
        let mut p = socks5();
        p.proxy_trackers = false;
        p.proxy_hostnames = false;
        let e = proxy_settings(&p).unwrap();
        assert_eq!(e.proxy.kind, apitorrent_engine::ProxyKind::Socks5);
        assert_eq!(e.proxy.host, "proxy.example");
        assert!(!e.proxy.remote_dns);
        assert!(e.peers && !e.trackers && !e.force);
        let c = e.proxy.credentials.unwrap();
        assert_eq!((c.username.as_str(), c.password.as_str()), ("me", "secret"));
        // No username and no password: no authentication.
        p.username.clear();
        p.password = None;
        assert_eq!(proxy_settings(&p).unwrap().proxy.credentials, None);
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
        });
        assert!(validate(&s).is_err());
    }
}
