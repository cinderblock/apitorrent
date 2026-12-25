//! Peers added to a torrent by hand.
//!
//! They get no exemption: the engine holds them to the bans, the blocklist, the proxy, the
//! network interfaces and the connection limits, and says which of these stopped one.
//!
//! A private torrent refuses them. BEP 27 has its peers come from its tracker alone, and a
//! tracker that sees a transfer with someone it didn't name may take it for cheating, which
//! costs the user their account.

use apitorrent_text::text;
use std::collections::HashSet;
use std::net::IpAddr;
use std::time::Duration;

use apitorrent_engine::ban::Blocked;
use apitorrent_engine::{ByHand, PeerAddr};
use apitorrent_types::i2p::TorrentNetwork;
use apitorrent_types::{AddPeerOutcome, AddPeersReport, AddedPeer};

use crate::{Core, CoreError, Key};

/// The most one request may add.
const MAX: usize = 1000;

/// A peer's address as people write it: `203.0.113.5:6881`, `[2001:db8::1]:6881`, or its name on
/// I2P, ending in `.b32.i2p`.
fn address(text: &str) -> Option<PeerAddr> {
    let addr: PeerAddr = text.trim().parse().ok()?;
    let Some(socket) = addr.socket() else {
        return Some(addr);
    };
    let ip = socket.ip().to_canonical();
    let nobody = ip.is_unspecified()
        || ip.is_multicast()
        || matches!(ip, IpAddr::V4(v4) if v4.is_broadcast());
    (socket.port() != 0 && !nobody).then(|| {
        if socket.is_ipv6() && ip.is_ipv6() {
            // As it is, with its scope.
            addr
        } else {
            std::net::SocketAddr::new(ip, socket.port()).into()
        }
    })
}

/// Whether a torrent on these networks can use a peer at this address.
fn reaches(network: TorrentNetwork, peer: &PeerAddr) -> bool {
    match network {
        TorrentNetwork::Internet => peer.socket().is_some(),
        TorrentNetwork::I2p => peer.socket().is_none(),
        TorrentNetwork::Both => true,
    }
}

/// Every address once, in order; or which aren't one.
fn addresses(peers: &[String]) -> Result<Vec<PeerAddr>, CoreError> {
    if peers.is_empty() {
        return Err(CoreError::InvalidRequest(text!("no peers given")));
    }
    if peers.len() > MAX {
        return Err(CoreError::InvalidRequest(text!(
            "too many peers at once: the most is {most}",
            most = MAX
        )));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut bad = Vec::new();
    for (i, text) in peers.iter().enumerate() {
        match address(text) {
            Some(a) if seen.insert(a.clone()) => out.push(a),
            Some(_) => {}
            None => bad.push(format!("{} (`{}`)", i + 1, text.trim())),
        }
    }
    if bad.is_empty() {
        return Ok(out);
    }
    Err(CoreError::InvalidRequest(text!(
        "not a peer's address and port, like 203.0.113.5:6881 or [2001:db8::1]:6881, nor a name on I2P ending in .b32.i2p: number {bad}",
        bad = bad.join(", ")
    )))
}

fn refused(why: Blocked) -> AddPeerOutcome {
    match why {
        Blocked::Banned => AddPeerOutcome::Banned,
        Blocked::Listed => AddPeerOutcome::Blocklisted,
    }
}

impl Core {
    /// Try these peers for a torrent now, and wait up to `patience` to see how it goes. One bad
    /// address refuses them all.
    pub async fn add_peers(
        &self,
        key: &Key,
        peers: &[String],
        patience: Duration,
    ) -> Result<AddPeersReport, CoreError> {
        let peers = addresses(peers)?;
        if let Some(report) = self.add_peers_to_fetch(key, &peers) {
            return Ok(report);
        }
        let private = {
            let torrents = self.inner.torrents.read().expect("torrents lock poisoned");
            let e = torrents.get(key).ok_or(CoreError::NotFound)?;
            e.torrent.info.private
        };
        if private {
            return Err(CoreError::Private);
        }
        let answers = self
            .handle(key)?
            .add_peers_by_hand(key.engine(), peers.clone())
            .await
            .ok_or(CoreError::NotFound)?;
        let until = tokio::time::Instant::now() + patience;
        let mut out = Vec::with_capacity(peers.len());
        for (peer, answer) in peers.into_iter().zip(answers) {
            let mut detail = None;
            let outcome = match answer {
                ByHand::AlreadyConnected => AddPeerOutcome::AlreadyConnected,
                ByHand::NotRunning => AddPeerOutcome::NotRunning,
                ByHand::NoSlot => AddPeerOutcome::NoSlot,
                ByHand::NoNetwork => AddPeerOutcome::NoNetwork,
                ByHand::OtherNetwork => AddPeerOutcome::OtherNetwork,
                ByHand::Blocked(why) => refused(why),
                ByHand::Dialing(end) => match tokio::time::timeout_at(until, end).await {
                    Ok(Ok(Ok(()))) => AddPeerOutcome::Connected,
                    Ok(Ok(Err(why))) => {
                        detail = Some(why);
                        AddPeerOutcome::Failed
                    }
                    // Not over yet, or the torrent has something else to do first.
                    Ok(Err(_)) | Err(_) => AddPeerOutcome::Connecting,
                },
            };
            tracing::info!(torrent = %key, %peer, ?outcome, detail = detail.as_ref().map(tracing::field::display), "peer added by hand");
            out.push(AddedPeer {
                address: peer.to_string(),
                outcome,
                detail,
            });
        }
        Ok(AddPeersReport { peers: out })
    }

    /// The same for a magnet link that waits for its metadata. Whether it is private isn't
    /// known yet, and it needs a peer to find out. `None` when it isn't one.
    fn add_peers_to_fetch(&self, key: &Key, peers: &[PeerAddr]) -> Option<AddPeersReport> {
        let mut pending = self.inner.pending.write().expect("pending lock poisoned");
        let p = pending.get_mut(key)?;
        let refusals: Vec<Option<AddPeerOutcome>> = peers
            .iter()
            .map(|a| {
                if reaches(p.network, a) {
                    self.inner.session.blocked(&a.host()).map(refused)
                } else {
                    Some(AddPeerOutcome::OtherNetwork)
                }
            })
            .collect();
        let good: Vec<PeerAddr> = peers
            .iter()
            .zip(&refusals)
            .filter(|(_, r)| r.is_none())
            .map(|(a, _)| a.clone())
            .collect();
        let outcome = if p
            .announce
            .as_ref()
            .is_some_and(|f| f.add_peers(good.clone()))
        {
            AddPeerOutcome::Connecting
        } else {
            // For the next fetch.
            p.magnet.peers.extend(good.iter().map(ToString::to_string));
            AddPeerOutcome::NotRunning
        };
        let peers = peers
            .iter()
            .zip(refusals)
            .map(|(a, refusal)| AddedPeer {
                address: a.to_string(),
                outcome: refusal.unwrap_or(outcome),
                detail: None,
            })
            .collect();
        Some(AddPeersReport { peers })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const I2P: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.b32.i2p";

    fn list(peers: &[&str]) -> Vec<String> {
        peers.iter().map(|&p| p.to_owned()).collect()
    }

    #[test]
    fn addresses_of_both_kinds_each_once() {
        let got = addresses(&list(&[
            " 203.0.113.5:6881 ",
            "[2001:db8::1]:51413",
            "203.0.113.5:6881",
            "[::ffff:203.0.113.5]:6881",
            I2P,
        ]))
        .unwrap();
        assert_eq!(
            got,
            ["203.0.113.5:6881", "[2001:db8::1]:51413", I2P]
                .map(|a| a.parse::<PeerAddr>().unwrap())
        );
    }

    #[test]
    fn a_peer_is_only_for_torrents_on_its_network() {
        let (here, there) = (address("203.0.113.5:1").unwrap(), address(I2P).unwrap());
        let on = |n| (reaches(n, &here), reaches(n, &there));
        assert_eq!(on(TorrentNetwork::Internet), (true, false));
        assert_eq!(on(TorrentNetwork::I2p), (false, true));
        assert_eq!(on(TorrentNetwork::Both), (true, true));
    }

    #[test]
    fn bad_ones_are_named() {
        let e = addresses(&list(&[
            "203.0.113.5:6881",
            "203.0.113.5",
            "2001:db8::1:6881",
            "example.com:6881",
            "203.0.113.5:0",
            "203.0.113.5:65536",
            "0.0.0.0:6881",
            "255.255.255.255:6881",
            "[ff02::1]:6881",
            "",
        ]))
        .unwrap_err()
        .to_string();
        assert!(!e.contains("number 1 "), "{e}");
        for (n, text) in [(2, "203.0.113.5"), (3, "2001:db8::1:6881"), (10, "")] {
            assert!(e.contains(&format!("{n} (`{text}`)")), "{e}");
        }
        assert_eq!(e.matches("(`").count(), 9, "{e}");
        assert!(addresses(&[]).is_err());
        assert!(addresses(&vec!["203.0.113.5:1".to_owned(); MAX + 1]).is_err());
    }
}
