//! The peer and DHT ports: chosen at random the first time, then kept.
//!
//! The BitTorrent ports most clients default to (6881 and up) are the ones another client
//! on the same machine is most likely to hold already. So when the daemon or the desktop
//! app isn't told a port, [`resolve`] picks a free one from a high range and stores it in
//! the instance settings: trackers, peers and port forwards then see the same port on
//! every start. An explicit port (`--peer-listen`, `--dht-port`, a desktop profile's
//! port) always wins and is never stored.
//!
//! [`apply_discovery`] applies the stored discovery settings (DHT, LSD, port forwarding)
//! the same way, before the session starts.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::Path;

use apitorrent_engine::SessionConfig;
use apitorrent_types::Settings;
use rand::RngExt;

use crate::db::Database;
use crate::{CoreError, SETTINGS_KEY, settings};

/// Ports picked at random come from here: above the registered ports most services use,
/// and below the range operating systems hand out for outgoing connections.
pub const RANGE: std::ops::RangeInclusive<u16> = 20_000..=48_999;

/// How many random ports to try before giving up and letting the OS choose.
const ATTEMPTS: usize = 64;

/// Turn off the DHT and LSD where the stored settings say so (a session started without
/// them stays without), and set up port forwarding as they say. Run before [`resolve`],
/// with the daemon not running.
///
/// # Errors
///
/// The database can't be opened.
pub fn apply_discovery(data_dir: &Path, session: &mut SessionConfig) -> Result<(), CoreError> {
    let d = if data_dir.join("apitorrent.db").exists() {
        let db = Database::open(&data_dir.join("apitorrent.db"))?;
        db.meta(SETTINGS_KEY)?
            .and_then(|j| serde_json::from_str::<Settings>(&j).ok())
            .map(|s| s.discovery)
            .unwrap_or_default()
    } else {
        apitorrent_types::DiscoverySettings::default()
    };
    discovery_into(d, session);
    Ok(())
}

fn discovery_into(d: apitorrent_types::DiscoverySettings, session: &mut SessionConfig) {
    if !d.dht {
        session.dht = None;
    }
    if !d.lsd {
        session.lsd = None;
    }
    session.port_mapping = (d.upnp || d.natpmp).then(|| apitorrent_portmap::Config {
        natpmp: d.natpmp,
        upnp: d.upnp,
        description: "apitorrent".to_owned(),
    });
}

/// Fill in `session`'s automatic ports (port 0 on the peer listen addresses or the DHT's
/// bind addresses): the stored one if it is still free, else a new free one, which is
/// stored. Run before `Core::start`, with the daemon not running.
///
/// # Errors
///
/// The database can't be opened or written.
pub fn resolve(data_dir: &Path, session: &mut SessionConfig) -> Result<(), CoreError> {
    let peer_auto = !session.listen.is_empty() && session.listen.iter().all(|a| a.port() == 0);
    let dht_auto = session
        .dht
        .as_ref()
        .is_some_and(|d| d.bind_v4.or(d.bind_v6).is_some_and(|a| a.port() == 0));
    if !peer_auto && !dht_auto {
        return Ok(());
    }
    std::fs::create_dir_all(data_dir)?;
    let db = Database::open(&data_dir.join("apitorrent.db"))?;
    let mut s: Settings = db
        .meta(SETTINGS_KEY)?
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_else(|| settings::defaults(session));
    let before = (s.peer_port, s.dht_port);
    if peer_auto {
        let ips: Vec<std::net::IpAddr> = session.listen.iter().map(SocketAddr::ip).collect();
        let utp = session.utp;
        let free = |port| apitorrent_engine::peer_port_free(&ips, port, utp);
        let stored = s.peer_port;
        let port = if stored != 0 && free(stored) {
            stored
        } else {
            let port = pick(|p| free(p) && p != s.dht_port);
            if stored != 0 {
                tracing::warn!(
                    old = stored,
                    new = port,
                    "the stored peer port is taken; using a new one (update any port forward)"
                );
            }
            port
        };
        session.set_listen_port(port);
        s.peer_port = port;
    }
    let peer = session.listen_port();
    if dht_auto && let Some(dht) = session.dht.as_mut() {
        let stored = s.dht_port;
        let port = if stored != 0 && stored != peer && udp_free(stored) {
            stored
        } else {
            let port = pick(|p| p != peer && udp_free(p));
            if stored != 0 {
                tracing::warn!(
                    old = stored,
                    new = port,
                    "the stored DHT port is taken; using a new one"
                );
            }
            port
        };
        for a in [dht.bind_v4.as_mut(), dht.bind_v6.as_mut()]
            .into_iter()
            .flatten()
        {
            if a.port() == 0 {
                a.set_port(port);
            }
        }
        s.dht_port = port;
    }
    if (s.peer_port, s.dht_port) != before {
        let json = serde_json::to_string(&s).expect("settings serialize");
        db.set_meta(SETTINGS_KEY, &json)?;
        tracing::info!(peer = s.peer_port, dht = s.dht_port, "chose ports");
    }
    Ok(())
}

/// A random port in [`RANGE`] that `free` accepts; 0 (the OS chooses, not kept) if none
/// does after a good number of tries.
fn pick(free: impl Fn(u16) -> bool) -> u16 {
    let mut rng = rand::rng();
    (0..ATTEMPTS)
        .map(|_| rng.random_range(RANGE))
        .find(|&p| free(p))
        .unwrap_or(0)
}

/// Whether UDP can bind `port` on all IPv4 addresses right now.
fn udp_free(port: u16) -> bool {
    UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto_session() -> SessionConfig {
        SessionConfig {
            listen: vec![SocketAddr::from(([127, 0, 0, 1], 0))],
            dht: Some(apitorrent_dht::DhtConfig {
                bind_v4: Some(SocketAddr::from(([0, 0, 0, 0], 0))),
                bind_v6: None,
                ..apitorrent_dht::DhtConfig::default()
            }),
            ..SessionConfig::default()
        }
    }

    #[test]
    fn picks_once_then_keeps() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = auto_session();
        resolve(dir.path(), &mut first).unwrap();
        let peer = first.listen_port();
        let dht = first.dht.as_ref().unwrap().bind_v4.unwrap().port();
        assert!(RANGE.contains(&peer), "{peer}");
        assert!(RANGE.contains(&dht), "{dht}");
        assert_ne!(peer, dht);

        let mut second = auto_session();
        resolve(dir.path(), &mut second).unwrap();
        assert_eq!(second.listen_port(), peer);
        assert_eq!(second.dht.as_ref().unwrap().bind_v4.unwrap().port(), dht);
    }

    #[test]
    fn a_taken_port_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = auto_session();
        resolve(dir.path(), &mut first).unwrap();
        let peer = first.listen_port();
        // Something else takes it before the next start.
        let _held = std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], peer))).unwrap();
        let mut second = auto_session();
        resolve(dir.path(), &mut second).unwrap();
        assert_ne!(second.listen_port(), peer);
        let mut third = auto_session();
        resolve(dir.path(), &mut third).unwrap();
        assert_eq!(
            third.listen_port(),
            second.listen_port(),
            "the new one is kept"
        );
    }

    /// The port has to be free on every listen address: one held on IPv6 alone is replaced.
    #[test]
    fn a_port_taken_on_one_family_is_replaced() {
        let dual = || SessionConfig {
            listen: vec![
                SocketAddr::from(([127, 0, 0, 1], 0)),
                SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0)),
            ],
            dht: None,
            ..SessionConfig::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let mut first = dual();
        resolve(dir.path(), &mut first).unwrap();
        let peer = first.listen_port();
        assert!(first.listen.iter().all(|a| a.port() == peer));
        let _held =
            std::net::UdpSocket::bind(SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, peer)))
                .unwrap();
        let mut second = dual();
        resolve(dir.path(), &mut second).unwrap();
        assert_ne!(second.listen_port(), peer);
        assert!(
            second
                .listen
                .iter()
                .all(|a| a.port() == second.listen_port())
        );
    }

    #[test]
    fn explicit_ports_are_left_alone_and_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = SessionConfig {
            listen: vec![SocketAddr::from(([127, 0, 0, 1], 6881))],
            dht: None,
            ..SessionConfig::default()
        };
        resolve(dir.path(), &mut s).unwrap();
        assert_eq!(s.listen_port(), 6881);
        assert!(!dir.path().join("apitorrent.db").exists());
    }
}
