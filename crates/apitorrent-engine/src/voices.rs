//! Who announces a torrent where, when it may use several network interfaces.
//!
//! A tracker records one address per announce, so each uplink a torrent uses has an
//! [`Announcer`] of its own, with the uplink's peer id. Trackers that keep an account's upload
//! and download are the exception. They hear one voice, the *account's*, from one address at a
//! time: every tracker of a private torrent, and any whose URL carries a passkey. That voice
//! keeps its peer id when it moves to another interface, so the tracker sees one peer move.
//!
//! An overlay like I2P has trackers of its own. Those hear the overlay's voice, which reports what
//! went over the overlay, and nobody else does.
//!
//! When the set lets private torrents use every interface, theirs are announced like public
//! ones, each voice reporting the bytes that went over its uplink.

use apitorrent_text::Text;
use std::sync::Arc;
use std::time::Instant;

use apitorrent_i2p::is_i2p_url;
use apitorrent_metainfo::Sha1Hash;
use apitorrent_tracker::ws::is_websocket;

use crate::announce::{AnnounceNow, Announcer, Job, Totals, TrackerStatus, credits_accounts};
use crate::route::Route;
use crate::uplink::{Identity, Told, Uplink};
use crate::webrtc::Place;

/// Which voice something is about: an uplink's by its id, or the account's (`None`).
pub(crate) type VoiceId = Option<u32>;

/// What came of an announce; `None` when its network went away first.
pub(crate) type Heard = Option<Result<Told, Text>>;

/// An announce to send.
#[derive(Debug)]
pub(crate) struct Outgoing {
    pub(crate) voice: VoiceId,
    pub(crate) uplink: Arc<Uplink>,
    pub(crate) identity: Identity,
    pub(crate) job: Job,
}

#[derive(Debug)]
struct Voice {
    id: VoiceId,
    uplink: Arc<Uplink>,
    identity: Identity,
    /// The uplink's network when it last announced everywhere.
    generation: u64,
    announcer: Announcer,
}

impl Voice {
    fn outgoing(&self, job: Job) -> Outgoing {
        Outgoing {
            voice: self.id,
            uplink: self.uplink.clone(),
            identity: self.identity,
            job,
        }
    }
}

/// What a voice should be.
struct Planned {
    id: VoiceId,
    uplink: Arc<Uplink>,
    identity: Identity,
    tiers: Vec<Vec<String>>,
}

/// An entry's announcers.
#[derive(Debug)]
pub(crate) struct Voices {
    tiers: Vec<Vec<String>>,
    hashes: Vec<Sha1Hash>,
    private: bool,
    /// It is an SSL torrent, whose peers aren't met over WebRTC.
    ssl: bool,
    /// Whether it uses WebSocket trackers, the way there is to peers over WebRTC.
    webrtc: bool,
    list: Vec<Voice>,
    /// Whether the entry is on the ordinary network, and on the overlay, up or not.
    on: (bool, bool),
}

impl Voices {
    pub(crate) fn new(
        tiers: Vec<Vec<String>>,
        hashes: Vec<Sha1Hash>,
        private: bool,
        ssl: bool,
        route: &Route,
        now: Instant,
    ) -> Self {
        let mut out = Self {
            tiers,
            hashes,
            private,
            ssl,
            webrtc: route.webrtc && !ssl,
            list: Vec::new(),
            on: (false, false),
        };
        // Nobody spoke yet, so there are no goodbyes.
        out.fit(route, now, |_| Totals::default());
        out
    }

    pub(crate) fn heap_bytes(&self) -> u64 {
        use apitorrent_memory::heap;
        let tier = |t: &Vec<String>| heap::vec(t) + t.iter().map(heap::string).sum::<u64>();
        let voice = |v: &Voice| v.announcer.heap_bytes();
        heap::vec(&self.tiers)
            + self.tiers.iter().map(tier).sum::<u64>()
            + heap::vec(&self.hashes)
            + heap::vec(&self.list)
            + self.list.iter().map(voice).sum::<u64>()
    }

    fn uses(&self, url: &str) -> bool {
        !is_websocket(url) || (self.webrtc && !is_i2p_url(url))
    }

    fn plan(&self, route: &Route) -> Vec<Planned> {
        // Each tier keeps its place, which is shown. Empty ones are left out later.
        let split = |tiers: &[Vec<String>], keep: &dyn Fn(&[String], &str) -> bool| {
            let kept = |t: &Vec<String>| t.iter().filter(|u| keep(t, u)).cloned().collect();
            tiers.iter().map(kept).collect::<Vec<Vec<String>>>()
        };
        let any = |tiers: &[Vec<String>]| tiers.iter().any(|t| !t.is_empty());
        let one_each = |tiers: &Vec<Vec<String>>, overlay: bool| -> Vec<Planned> {
            if !any(tiers) {
                return Vec::new();
            }
            route
                .using
                .iter()
                .filter(|u| u.is_overlay() == overlay)
                .map(|u| Planned {
                    id: Some(u.id),
                    uplink: u.clone(),
                    identity: u.identity,
                    tiers: tiers.clone(),
                })
                .collect()
        };
        let over_i2p = one_each(
            &split(&self.tiers, &|_, u| is_i2p_url(u) && self.uses(u)),
            true,
        );
        let ordinary = split(&self.tiers, &|_, u| !is_i2p_url(u) && self.uses(u));
        if self.private && route.private_on_all {
            let mut out = one_each(&ordinary, false);
            out.extend(over_i2p);
            return out;
        }
        let is_account = |t: &[String]| t.iter().any(|u| credits_accounts(u, self.private));
        let account = split(&ordinary, &|t, _| is_account(t));
        let mut out = Vec::new();
        if any(&account)
            && let Some(uplink) = route.single.clone()
        {
            out.push(Planned {
                id: None,
                uplink,
                identity: route.identity,
                tiers: account,
            });
        }
        out.extend(one_each(&split(&ordinary, &|t, _| !is_account(t)), false));
        out.extend(over_i2p);
        out
    }

    /// Follow the route: a voice for each of its uplinks, which announces again when its
    /// network is a new one. `totals`: what each voice reports. Returns the goodbyes to send.
    pub(crate) fn fit(
        &mut self,
        route: &Route,
        now: Instant,
        totals: impl Fn(VoiceId) -> Totals,
    ) -> Vec<Outgoing> {
        let webrtc = route.webrtc && !self.ssl;
        if webrtc != self.webrtc {
            // Other trackers are used now. This comes back here.
            return self.refit(route, now, &totals);
        }
        let mut out = Vec::new();
        self.on = (
            route.on_internet(),
            route.using.iter().any(|u| u.is_overlay()),
        );
        let mut old = std::mem::take(&mut self.list);
        for p in self.plan(route) {
            let generation = p.uplink.net.generation();
            let Some(at) = old.iter().position(|v| v.id == p.id) else {
                self.list.push(Voice {
                    announcer: Announcer::new(&p.tiers, &self.hashes, self.private, now),
                    id: p.id,
                    uplink: p.uplink,
                    identity: p.identity,
                    generation,
                });
                continue;
            };
            let mut v = old.remove(at);
            if v.identity != p.identity {
                // To the trackers, somebody else from here on.
                let jobs = v.announcer.stop(now, totals(v.id));
                out.extend(jobs.into_iter().map(|j| v.outgoing(j)));
                v.identity = p.identity;
            } else if v.uplink.id != p.uplink.id && v.uplink.net.is_up() {
                // A WebSocket tracker knows it by its connection, whose end would end what is
                // announced over the new one meanwhile. So it hears goodbye first.
                let jobs = v.announcer.stop_at(now, totals(v.id), is_websocket);
                out.extend(jobs.into_iter().map(|j| v.outgoing(j)));
            }
            let moved = v.uplink.id != p.uplink.id || v.generation != generation;
            v.uplink = p.uplink;
            if moved && v.uplink.net.is_up() {
                v.generation = generation;
                v.announcer.forgotten(|_| true);
                v.announcer
                    .announce_now(now, |_| true, &mut AnnounceNow::default());
            }
            self.list.push(v);
        }
        for mut v in old {
            let jobs = v.announcer.stop(now, totals(v.id));
            out.extend(jobs.into_iter().map(|j| v.outgoing(j)));
        }
        out.retain(|o| o.uplink.net.is_up());
        out
    }

    /// Change the tiers. Returns `stopped` announces for the trackers that are gone; nothing
    /// waits for their results.
    pub(crate) fn retarget(
        &mut self,
        tiers: Vec<Vec<String>>,
        route: &Route,
        now: Instant,
        totals: impl Fn(VoiceId) -> Totals,
    ) -> Vec<Outgoing> {
        self.tiers = tiers;
        self.refit(route, now, &totals)
    }

    /// Carry on `other`'s tracker sessions, a magnet link's, with this torrent's hashes,
    /// trackers, and privacy.
    pub(crate) fn carry_on(
        &mut self,
        other: Voices,
        route: &Route,
        now: Instant,
        totals: impl Fn(VoiceId) -> Totals,
    ) -> Vec<Outgoing> {
        self.list = other.list;
        self.refit(route, now, &totals)
    }

    /// Bring every voice up to the tiers, hashes, and privacy, then follow the route.
    fn refit(
        &mut self,
        route: &Route,
        now: Instant,
        totals: &dyn Fn(VoiceId) -> Totals,
    ) -> Vec<Outgoing> {
        self.webrtc = route.webrtc && !self.ssl;
        let plan = self.plan(route);
        // A torrent that turns out to be private: the account's voice carries on what the
        // uplink's said, when both are the same peer to the trackers.
        if let Some(account) = plan.iter().find(|p| p.id.is_none())
            && self.list.iter().all(|v| v.id.is_some())
        {
            let here = Some(account.uplink.id);
            if plan.iter().all(|p| p.id != here)
                && let Some(v) = self.list.iter_mut().find(|v| v.id == here)
                && v.identity == account.identity
            {
                v.id = None;
            }
        }
        let mut out = Vec::new();
        for v in &mut self.list {
            let Some(p) = plan.iter().find(|p| p.id == v.id) else {
                continue; // `fit` says goodbye
            };
            let jobs =
                v.announcer
                    .fit_lanes(&self.hashes, &p.tiers, self.private, now, totals(v.id));
            out.extend(jobs.into_iter().map(|j| v.outgoing(j)));
        }
        out.retain(|o| o.uplink.net.is_up());
        out.extend(self.fit(route, now, totals));
        out
    }

    /// The announces that are due now, on uplinks that are up, to trackers `allowed` accepts.
    pub(crate) fn due_where(
        &mut self,
        now: Instant,
        totals: impl Fn(VoiceId) -> Totals,
        allowed: impl Fn(&str, VoiceId) -> bool,
    ) -> Vec<Outgoing> {
        let mut out = Vec::new();
        for v in self.list.iter_mut().filter(|v| v.uplink.net.is_up()) {
            let id = v.id;
            let jobs = v
                .announcer
                .due_where(now, totals(id), |url| allowed(url, id));
            out.extend(jobs.into_iter().map(|j| v.outgoing(j)));
        }
        out
    }

    /// Every tracker URL, with each voice that can announce there now.
    pub(crate) fn urls(&self) -> impl Iterator<Item = (&str, VoiceId)> {
        self.list
            .iter()
            .filter(|v| v.uplink.net.is_up())
            .flat_map(|v| v.announcer.urls().map(|u| (u, v.id)))
    }

    /// Whether a voice announces there, a WebSocket tracker.
    pub(crate) fn are_at(&self, (uplink, peer_id, url, hash): &Place) -> bool {
        self.list.iter().any(|v| {
            v.uplink.id == *uplink
                && v.identity.peer_id == *peer_id
                && v.announcer.is_at(url, *hash)
        })
    }

    /// WebSocket trackers at these URLs have forgotten us: announce there at once.
    pub(crate) fn come_back(&mut self, urls: &[String], now: Instant) {
        let there = |url: &str| urls.iter().any(|u| u == url);
        for v in &mut self.list {
            v.announcer.forgotten(there);
            v.announcer
                .announce_now(now, there, &mut AnnounceNow::default());
        }
    }

    /// `stopped` announces for everything that had started (see [`Announcer::stop`]).
    pub(crate) fn stop(
        &mut self,
        now: Instant,
        totals: impl Fn(VoiceId) -> Totals,
    ) -> Vec<Outgoing> {
        let mut out = Vec::new();
        for v in &mut self.list {
            let jobs = v.announcer.stop(now, totals(v.id));
            out.extend(jobs.into_iter().map(|j| v.outgoing(j)));
        }
        out
    }

    fn voice(&mut self, id: VoiceId) -> Option<&mut Announcer> {
        let voice = self.list.iter_mut().find(|v| v.id == id)?;
        Some(&mut voice.announcer)
    }

    pub(crate) fn on_success(&mut self, voice: VoiceId, job: &Job, told: &Told, now: Instant) {
        if let Some(a) = self.voice(voice) {
            a.on_success(job, &told.response, told.peer_count(), now);
        }
    }

    pub(crate) fn on_failure(&mut self, voice: VoiceId, job: &Job, error: &Text, now: Instant) {
        if let Some(a) = self.voice(voice) {
            a.on_failure(job, error, now);
        }
    }

    /// See [`Announcer::on_cut_off`].
    pub(crate) fn on_cut_off(&mut self, voice: VoiceId, job: &Job, now: Instant) {
        if let Some(a) = self.voice(voice) {
            a.on_cut_off(job, now);
        }
    }

    pub(crate) fn completed(&mut self, now: Instant) {
        for v in &mut self.list {
            v.announcer.completed(now);
        }
    }

    /// See [`Announcer::announce_now`].
    pub(crate) fn announce_now(
        &mut self,
        now: Instant,
        wanted: impl Fn(&str) -> bool,
        out: &mut AnnounceNow,
    ) {
        // With nothing up, all are asked, and go when their network is back.
        let any_up = self.list.iter().any(|v| v.uplink.net.is_up());
        for v in &mut self.list {
            if !any_up || v.uplink.net.is_up() {
                v.announcer.announce_now(now, &wanted, out);
            }
        }
    }

    /// When the next announce falls due, of those that can go.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.list
            .iter()
            .filter(|v| v.uplink.net.is_up())
            .filter_map(|v| v.announcer.next_due())
            .min()
    }

    /// Each tracker's status, once: what the first uplink that is up heard. One that no uplink can
    /// speak to is there too: nothing is up to reach it, or it isn't used.
    pub(crate) fn status(&self) -> Vec<TrackerStatus> {
        let mut out: Vec<TrackerStatus> = Vec::new();
        let (up, down): (Vec<&Voice>, Vec<&Voice>) =
            self.list.iter().partition(|v| v.uplink.net.is_up());
        for s in up
            .into_iter()
            .chain(down)
            .flat_map(|v| v.announcer.status())
        {
            if out.iter().all(|o| o.url != s.url) {
                out.push(s);
            }
        }
        for (tier, url) in
            (self.tiers.iter().enumerate()).flat_map(|(n, t)| t.iter().map(move |u| (n, u)))
        {
            if out.iter().all(|o| o.url != *url) {
                let (ordinary, overlay) = self.on;
                let there = if is_i2p_url(url) { overlay } else { ordinary };
                let used = there && self.uses(url);
                out.push(TrackerStatus::idle(url, tier, !used));
            }
        }
        out.sort_by_key(|s| s.tier);
        out
    }

    /// Highest swarm seeder and leecher counts reported by any tracker.
    pub(crate) fn swarm_counts(&self) -> (Option<u32>, Option<u32>) {
        self.list
            .iter()
            .map(|v| v.announcer.swarm_counts())
            .fold((None, None), |a, b| (a.0.max(b.0), a.1.max(b.1)))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use apitorrent_netif::Net;
    use apitorrent_tracker::{AnnounceEvent, AnnounceResponse};

    use super::*;

    const PUBLIC: &str = "http://open.example/announce";
    const PASSKEY: &str = "http://club.example/0123456789abcdef0123456789abcdef/announce";

    fn route(using: &[Arc<Uplink>], single: usize, private_on_all: bool) -> Route {
        Route {
            using: using.to_vec(),
            single: using.get(single).cloned(),
            one: using.get(single).cloned().into_iter().collect(),
            backups: Vec::new(),
            private_on_all,
            identity: Identity {
                peer_id: apitorrent_wire::PeerId([7; 20]),
                key: 7,
            },
            net: Net::unbound(),
            webrtc: true,
            generations: using.iter().map(|u| u.net.generation()).collect(),
        }
    }

    fn voices(urls: &[&str], private: bool, route: &Route, now: Instant) -> Voices {
        let tiers = urls.iter().map(|u| vec![(*u).to_owned()]).collect();
        Voices::new(tiers, vec![Sha1Hash([1; 20])], private, false, route, now)
    }

    /// A different amount for each voice, so it shows whose was reported.
    fn totals(voice: VoiceId) -> Totals {
        Totals {
            uploaded: voice.map_or(1000, u64::from),
            downloaded: 0,
        }
    }

    /// Everything due, answered.
    fn announce(v: &mut Voices, now: Instant) -> Vec<Outgoing> {
        let out = v.due_where(now, totals, |_, _| true);
        for o in &out {
            let resp = AnnounceResponse {
                interval: Duration::from_mins(30),
                min_interval: None,
                peers: Vec::new(),
                seeders: Some(1),
                leechers: Some(2),
                tracker_id: None,
                warning: None,
                external_ip: None,
                quirks: Vec::new(),
            };
            v.on_success(o.voice, &o.job, &resp.into(), now);
        }
        out
    }

    fn who(out: &[Outgoing]) -> Vec<(VoiceId, u32, AnnounceEvent)> {
        out.iter()
            .map(|o| (o.voice, o.uplink.id, o.job.event))
            .collect()
    }

    #[test]
    fn public_trackers_hear_each_uplink_as_a_peer_of_its_own() {
        let up = [Uplink::for_test(0), Uplink::for_test(1)];
        let now = Instant::now();
        let mut v = voices(&[PUBLIC], false, &route(&up, 0, false), now);
        let out = announce(&mut v, now);
        assert_eq!(
            who(&out),
            [
                (Some(0), 0, AnnounceEvent::Started),
                (Some(1), 1, AnnounceEvent::Started)
            ]
        );
        assert_eq!(out[0].identity, up[0].identity);
        assert_eq!(out[1].identity, up[1].identity);
        assert_ne!(out[0].identity, out[1].identity);
        assert_eq!(v.status().len(), 1, "shown as one tracker");
    }

    #[test]
    fn accounts_are_reported_once_and_from_one_address() {
        let up = [Uplink::for_test(0), Uplink::for_test(1)];
        let now = Instant::now();
        // A public torrent with a tracker of each kind.
        let r = route(&up, 0, false);
        let mut v = voices(&[PUBLIC, PASSKEY], false, &r, now);
        let out = announce(&mut v, now);
        let to = |url: &str| -> Vec<VoiceId> {
            let there = out.iter().filter(|o| o.job.url == url);
            there.map(|o| o.voice).collect()
        };
        assert_eq!(to(PASSKEY), [None]);
        assert_eq!(to(PUBLIC), [Some(0), Some(1)]);
        // Every tracker of a private one.
        let mut v = voices(&[PUBLIC], true, &r, now);
        let out = announce(&mut v, now);
        assert_eq!(who(&out), [(None, 0, AnnounceEvent::Started)]);
        assert_eq!(out[0].identity, r.identity);
    }

    #[test]
    fn a_private_torrent_moves_as_the_same_peer() {
        let up = [Uplink::for_test(0), Uplink::for_test(1)];
        let now = Instant::now();
        let mut v = voices(&[PUBLIC], true, &route(&up, 0, false), now);
        announce(&mut v, now);
        assert!(announce(&mut v, now).is_empty());

        let goodbyes = v.fit(&route(&up, 1, false), now, totals);
        assert!(goodbyes.is_empty(), "it is still here, elsewhere");
        // As soon as the tracker allows, long before the next regular one.
        assert!(announce(&mut v, now).is_empty());
        let soon = now + Duration::from_secs(600);
        let out = announce(&mut v, soon);
        assert_eq!(who(&out), [(None, 1, AnnounceEvent::None)]);
        assert_eq!(out[0].identity.key, 7);
    }

    #[test]
    fn with_the_switch_each_uplink_reports_its_own_bytes() {
        let up = [Uplink::for_test(3), Uplink::for_test(4)];
        let now = Instant::now();
        let mut v = voices(&[PASSKEY], true, &route(&up, 0, false), now);
        announce(&mut v, now);

        // Turned on while running: the account's voice says goodbye, and both speak.
        let goodbyes = v.fit(&route(&up, 0, true), now, totals);
        assert_eq!(who(&goodbyes), [(None, 3, AnnounceEvent::Stopped)]);
        let out = announce(&mut v, now);
        assert_eq!(
            who(&out),
            [
                (Some(3), 3, AnnounceEvent::Started),
                (Some(4), 4, AnnounceEvent::Started)
            ]
        );
        let goodbyes = v.fit(&route(&up, 0, false), now, |voice| Totals {
            uploaded: totals(voice).uploaded + 50,
            downloaded: 0,
        });
        // Since each began: the bytes there, not the entry's.
        assert!(goodbyes.iter().all(|o| o.job.report.uploaded == 50));
        assert_eq!(goodbyes.len(), 2);
    }

    #[test]
    fn an_uplink_that_is_dropped_says_goodbye_and_one_that_is_down_waits() {
        let up = [Uplink::for_test(0), Uplink::for_test(1)];
        let now = Instant::now();
        up[1].net.set_in_use(false);
        let mut v = voices(&[PUBLIC], false, &route(&up, 0, false), now);
        assert_eq!(who(&announce(&mut v, now)).len(), 1);
        assert_ne!(v.next_due(), Some(now), "the one that is down isn't due");
        up[1].net.set_in_use(true);
        v.fit(&route(&up, 0, false), now, totals);
        let out = announce(&mut v, now);
        assert_eq!(who(&out), [(Some(1), 1, AnnounceEvent::Started)]);

        let goodbyes = v.fit(&route(&up[..1], 0, false), now, totals);
        assert_eq!(who(&goodbyes), [(Some(1), 1, AnnounceEvent::Stopped)]);
        // One cut off by its network is sent again there, and is not the tracker's failure.
        let later = now + Duration::from_mins(30);
        let sent = v.due_where(later, totals, |_, _| true);
        v.on_cut_off(sent[0].voice, &sent[0].job, later);
        assert_eq!(v.due_where(later, totals, |_, _| true).len(), 1);
        assert_eq!(v.status()[0].error, None);
        // Over a network that is gone, nothing can be said.
        up[0].net.set_in_use(false);
        assert!(v.stop(now, totals).iter().all(|o| !o.uplink.net.is_up()));
    }

    #[test]
    fn websocket_trackers_are_heard_only_while_webrtc_is_on() {
        const WS: &str = "wss://tracker.example";
        let up = [Uplink::for_test(0)];
        let now = Instant::now();
        let on = route(&up, 0, false);
        let off = Route {
            webrtc: false,
            ..route(&up, 0, false)
        };
        let unused = |v: &Voices| -> Vec<bool> { v.status().iter().map(|s| s.unused).collect() };
        for private in [false, true] {
            let mut v = voices(&[PUBLIC, WS], private, &off, now);
            assert_eq!(unused(&v), [false, true]);
            assert_eq!(announce(&mut v, now).len(), 1);
            // Turned on while running, and off again.
            assert!(v.fit(&on, now, totals).is_empty());
            assert_eq!(unused(&v), [false, false]);
            let out = announce(&mut v, now);
            assert_eq!((out.len(), out[0].job.url.as_str()), (1, WS));
            let goodbyes = v.fit(&off, now, totals);
            assert_eq!((goodbyes.len(), goodbyes[0].job.url.as_str()), (1, WS));
            assert_eq!(unused(&v), [false, true]);
            assert!(announce(&mut v, now).is_empty());
        }
        // Never for an SSL torrent.
        let tiers = vec![vec![WS.to_owned()]];
        let mut v = Voices::new(tiers, vec![Sha1Hash([1; 20])], false, true, &on, now);
        assert!(announce(&mut v, now).is_empty());
        assert!(v.fit(&on, now, totals).is_empty());
        assert_eq!(unused(&v), [true]);
    }

    /// Their connection went with the old network, and they knew us by it.
    #[test]
    fn a_websocket_tracker_hears_at_once_of_a_new_network() {
        const WS: &str = "wss://tracker.example";
        let up = [Uplink::for_test(0)];
        let now = Instant::now();
        let mut v = voices(&[PUBLIC, WS], false, &route(&up, 0, false), now);
        assert_eq!(announce(&mut v, now).len(), 2);
        up[0].net.renew();
        v.fit(&route(&up, 0, false), now, totals);
        let out = announce(&mut v, now);
        assert_eq!((out.len(), out[0].job.url.as_str()), (1, WS));
    }

    /// Whatever is under way when a private torrent moves, its WebSocket tracker is announced
    /// to from the new place.
    #[test]
    fn a_websocket_tracker_follows_a_private_torrent() {
        const WS: &str = "wss://tracker.example";
        // Not answered, unlike `announce`.
        let sent = |v: &mut Voices, now: Instant| v.due_where(now, totals, |_, _| true);
        for old_is_up in [true, false] {
            let up = [Uplink::for_test(0), Uplink::for_test(1)];
            let now = Instant::now();
            let mut v = voices(&[WS], true, &route(&up, 0, false), now);
            let first = sent(&mut v, now).remove(0);
            up[0].net.set_in_use(old_is_up);
            let goodbyes = v.fit(&route(&up, 1, false), now, totals);
            assert!(sent(&mut v, now).is_empty(), "one at a time");
            if old_is_up {
                assert_eq!(who(&goodbyes), [(None, 0, AnnounceEvent::Stopped)]);
                v.on_failure(None, &goodbyes[0].job, &Text::raw("whatever it says"), now);
            } else {
                assert!(goodbyes.is_empty(), "nobody can hear it");
                v.on_cut_off(None, &first.job, now);
            }
            let out = sent(&mut v, now);
            assert_eq!(who(&out), [(None, 1, AnnounceEvent::Started)]);
            v.on_cut_off(None, &first.job, now);
            assert!(sent(&mut v, now).is_empty(), "that one is over");
        }
    }

    /// WebRTC is IP, straight to the peer, and a WebSocket tracker is only good for that.
    #[test]
    fn websocket_trackers_are_not_for_i2p() {
        const WS: &str = "wss://tracker.example";
        const I2P_WS: &str = "ws://tracker.i2p";
        let up = [Uplink::for_test(0)];
        let overlay = Uplink::overlay_for_test();
        let ordinary = route(&up, 0, false);
        let now = Instant::now();
        for private in [false, true] {
            for (r, used) in [
                (Route::only(&overlay), false),
                (ordinary.with(&overlay), true),
            ] {
                let mut v = voices(&[WS, I2P_WS], private, &r, now);
                let unused: Vec<bool> = v.status().iter().map(|s| s.unused).collect();
                assert_eq!(unused, [!used, true]);
                let out = announce(&mut v, now);
                assert_eq!(out.len(), usize::from(used));
                assert!(out.iter().all(|o| o.job.url == WS && o.uplink.id == 0));
            }
        }
    }

    #[test]
    fn trackers_hear_from_us_on_their_own_network_only() {
        const I2P: &str = "http://tracker2.postman.i2p/announce.php";
        let up = [Uplink::for_test(0)];
        let overlay = Uplink::overlay_for_test();
        let ordinary = route(&up, 0, false);
        let now = Instant::now();
        let heard = |private: bool, r: &Route| -> Vec<(String, u32)> {
            let mut v = voices(&[PUBLIC, I2P, PASSKEY], private, r, now);
            assert_eq!(v.status().len(), 3, "all are shown");
            let used = v.status().iter().filter(|s| !s.unused).count();
            let out = announce(&mut v, now);
            assert_eq!(used, out.len());
            assert!(out.iter().all(|o| o.job.report == Totals::default()));
            let mut who: Vec<_> = out
                .iter()
                .map(|o| (o.job.url.clone(), o.uplink.id))
                .collect();
            who.sort();
            who
        };
        for private in [false, true] {
            let there = |url: &str| (url.to_owned(), overlay.id);
            let here = |url: &str| (url.to_owned(), 0);
            assert_eq!(heard(private, &Route::only(&overlay)), [there(I2P)]);
            assert_eq!(heard(private, &ordinary), [here(PASSKEY), here(PUBLIC)]);
            let both = heard(private, &ordinary.with(&overlay));
            assert_eq!(both, [here(PASSKEY), here(PUBLIC), there(I2P)]);
        }
        // With nothing but backups, and all of them down, its trackers wait: they aren't unused.
        let waiting = Route {
            backups: up.to_vec(),
            ..route(&[], 0, false)
        };
        let unused = |r: &Route| -> Vec<bool> {
            let v = voices(&[PUBLIC, I2P], false, r, now);
            v.status().iter().map(|s| s.unused).collect()
        };
        assert_eq!(unused(&waiting), [false, true]);
        assert_eq!(unused(&waiting.with(&overlay)), [false, false]);
        assert_eq!(unused(&Route::only(&overlay)), [true, false]);
        // To each network, somebody else.
        let mut v = voices(&[PUBLIC, I2P], true, &ordinary.with(&overlay), now);
        let out = announce(&mut v, now);
        assert_ne!(out[0].identity, out[1].identity);
        assert_eq!(out[1].identity, overlay.identity);
    }

    #[test]
    fn a_magnet_links_session_carries_on_as_the_account() {
        let up = [Uplink::for_test(0), Uplink::for_test(1)];
        let now = Instant::now();
        let mut r = route(&up, 0, false);
        r.identity = up[0].identity;
        let mut before = voices(&[PUBLIC], false, &r, now);
        announce(&mut before, now);

        // It turns out to be private.
        let mut v = voices(&[PUBLIC], true, &r, now);
        let goodbyes = v.carry_on(before, &r, now, totals);
        assert_eq!(who(&goodbyes), [(Some(1), 1, AnnounceEvent::Stopped)]);
        let left = who(&announce(&mut v, now));
        assert!(
            left.iter().all(|(_, _, e)| *e != AnnounceEvent::Started),
            "the tracker already knows it: {left:?}"
        );
    }
}
