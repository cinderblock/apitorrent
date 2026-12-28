//! How fast to send.
//!
//! The usual senders take a lost packet for a full line and slow down, so on a long way that
//! loses some packets anyway they hardly move. This one goes by what arrives. It sends a little
//! more now and then, and keeps that up if more arrives. It slows down when packets begin to
//! wait somewhere, or when more get lost because it sends more: then the line is full, and there
//! are others on it.
//!
//! What arrives says nothing about the line when less was sent than allowed. A system that is busy,
//! or has coarse timers, wakes the sender late, and the library doesn't let it catch up. Such a
//! round doesn't count, and the library is told a higher speed until the right one comes out.
//!
//! [`Pace`] knows no QUIC, so it can be tried on a made-up line. [`Paced`] is the same for `noq`.

use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use noq_proto::RttEstimator;
use noq_proto::congestion::{Controller, ControllerFactory, ControllerMetrics};

/// The shortest time that is looked at as a whole. Usually that is one way there and back.
const LEAST_ROUND: Duration = Duration::from_millis(10);
/// What arrived in this many rounds counts for the speed of the line.
const ROUNDS: usize = 10;
/// The shortest way there and back is looked for again after this long: the way may have
/// changed, or others may keep packets waiting that this one can do nothing about.
const LEAST_FOR: Duration = Duration::from_secs(10);
/// How many rounds go by at the line's speed until more is tried.
const CRUISE: u32 = 5;
/// More is lost than usual if it is this much more.
const MORE_LOST: f64 = 0.05;
/// At most this share of loss is made up for by sending more.
const MOST_LOSS: f64 = 0.25;
/// Less than this share of what is allowed was sent: the sender was held up.
const HELD_UP: f64 = 0.9;
/// The library is told at most this many times the speed.
const MOST_HURRY: f64 = 16.0;
/// What is sent before anything is known.
const FIRST: u64 = 32 * 1200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Twice as much each round, for as long as more arrives.
    Start { same: u32 },
    /// Send a little more.
    Try,
    /// See what came of it: that is known a round later.
    See,
    /// Send less, so that what waits gets through.
    Ease { rounds: u32 },
    /// Send what arrives.
    Cruise { left: u32 },
}

/// What a round brought.
#[derive(Debug, Clone, Copy)]
struct Round {
    /// Bytes a second that arrived.
    rate: f64,
    /// The share that was lost.
    loss: f64,
    /// There was too little to send, or the sender was held up, so the speed says nothing.
    idle: bool,
}

/// Decides how many bytes a second to send.
#[derive(Debug, Clone)]
pub struct Pace {
    phase: Phase,
    began: Instant,
    arrived: u64,
    lost: u64,
    idle: bool,
    sent: u64,
    /// As much was on its way as may be.
    full: bool,
    /// The sender was held up in the last round. What arrives was sent a round ago.
    held_up: bool,
    /// How many times the speed the library has to be told, so that it comes out.
    hurry: f64,
    /// What arrived in the last rounds.
    rates: VecDeque<f64>,
    /// The share that got lost in the last rounds.
    losses: VecDeque<f64>,
    /// The time there and back, now and at best.
    rtt: Duration,
    least: Duration,
    least_since: Instant,
    /// The best since then, for the next time it is looked for.
    next_least: Duration,
    /// The speed when it last grew at the start, or before more was tried.
    before: f64,
}

impl Pace {
    pub fn new(now: Instant) -> Self {
        Self {
            phase: Phase::Start { same: 0 },
            began: now,
            arrived: 0,
            lost: 0,
            idle: false,
            sent: 0,
            full: false,
            held_up: false,
            hurry: 1.0,
            rates: VecDeque::new(),
            losses: VecDeque::new(),
            rtt: Duration::from_millis(100),
            least: Duration::MAX,
            least_since: now,
            next_least: Duration::MAX,
            before: 0.0,
        }
    }

    /// The line's speed, as far as it is known.
    fn line(&self) -> f64 {
        self.rates.iter().copied().fold(0.0, f64::max)
    }

    /// The share that gets lost whatever is sent. What is lost only when more is sent isn't the
    /// line's doing, and no reason to send even more. Every few rounds less is sent, so the least
    /// of them says it.
    fn loss(&self) -> f64 {
        let least = self.losses.iter().copied().reduce(f64::min);
        least.unwrap_or_default()
    }

    fn best_rtt(&self) -> Duration {
        self.least.min(self.rtt)
    }

    /// Packets wait somewhere.
    fn waits(&self) -> bool {
        self.rtt > self.best_rtt().mul_f64(1.2) + Duration::from_millis(5)
    }

    fn gain(&self) -> f64 {
        match self.phase {
            Phase::Start { .. } => 2.0,
            Phase::Try => 1.25,
            Phase::Ease { .. } => 0.75,
            Phase::See | Phase::Cruise { .. } => 1.0,
        }
    }

    /// Bytes a second to send.
    #[expect(clippy::cast_precision_loss, reason = "a speed needn't be exact")]
    pub fn rate(&self) -> f64 {
        let least = FIRST as f64 / self.best_rtt().max(LEAST_ROUND).as_secs_f64();
        let line = self.line();
        if line == 0.0 {
            return least;
        }
        (line * self.gain() / (1.0 - self.loss().min(MOST_LOSS))).max(least / 8.0)
    }

    /// Bytes a second to tell the library.
    pub fn to_send(&self) -> f64 {
        self.rate() * self.hurry
    }

    pub fn sent(&mut self, bytes: u64) {
        self.sent += bytes;
    }

    /// There was more to send, but too much is on its way.
    pub fn window_full(&mut self) {
        self.full = true;
    }

    /// The most bytes that may be on their way.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is a positive number far below the limit"
    )]
    pub fn window(&self) -> u64 {
        // What arrives is known a little later than it does, and what was lost later still.
        let time = self.best_rtt() * 2 + Duration::from_millis(30);
        (self.rate() * time.as_secs_f64()) as u64 + FIRST
    }

    pub fn arrived(&mut self, now: Instant, bytes: u64, rtt: Duration, idle: bool) {
        self.arrived += bytes;
        self.idle |= idle;
        self.rtt = rtt;
        self.least = self.least.min(rtt);
        self.next_least = self.next_least.min(rtt);
        if now.saturating_duration_since(self.least_since) > LEAST_FOR {
            self.least = self.next_least;
            self.next_least = rtt;
            self.least_since = now;
        }
        let took = now.saturating_duration_since(self.began);
        if took >= self.rtt.max(LEAST_ROUND) {
            self.round(took);
            self.began = now;
        }
    }

    pub fn lost(&mut self, bytes: u64) {
        self.lost += bytes;
    }

    #[expect(clippy::cast_precision_loss, reason = "a speed needn't be exact")]
    fn round(&mut self, took: Duration) {
        let all = self.arrived + self.lost;
        let loss = self.lost as f64 / all.max(1) as f64;
        // All of what is allowed is 1.
        let sent = self.sent as f64 / (self.rate() * took.as_secs_f64());
        let free = !self.idle && !self.full;
        if free && (sent < HELD_UP || self.hurry > 1.0) {
            self.hurry = (self.hurry / sent.clamp(0.5, 2.0)).clamp(1.0, MOST_HURRY);
        }
        let held_up = free && sent < HELD_UP && !self.waits() && loss - self.loss() <= MORE_LOST;
        let round = Round {
            rate: self.arrived as f64 / took.as_secs_f64(),
            loss,
            idle: self.idle || held_up || self.held_up,
        };
        self.held_up = held_up;
        (self.arrived, self.lost, self.sent) = (0, 0, 0);
        (self.idle, self.full) = (false, false);
        if !round.idle || round.rate > self.line() {
            self.rates.push_back(round.rate);
            if self.rates.len() > ROUNDS {
                self.rates.pop_front();
            }
        }
        self.phase = self.after(round);
        self.losses.push_back(round.loss);
        if self.losses.len() > ROUNDS {
            self.losses.pop_front();
        }
    }

    fn after(&mut self, round: Round) -> Phase {
        let more_lost = round.loss - self.loss();
        match self.phase {
            // There is nothing to learn from it.
            phase if round.idle => phase,
            Phase::Start { same } => {
                let grows = round.rate > self.before * 1.25;
                if grows {
                    self.before = round.rate;
                }
                match same {
                    _ if grows && !self.waits() => Phase::Start { same: 0 },
                    0..=2 if !self.waits() => Phase::Start { same: same + 1 },
                    _ => Phase::Ease { rounds: 0 },
                }
            }
            Phase::Try => Phase::See,
            Phase::See => {
                if self.waits() || more_lost > MORE_LOST {
                    Phase::Ease { rounds: 0 }
                } else if round.rate > self.before * 1.1 {
                    // There was room: try more at once.
                    self.before = round.rate;
                    Phase::Try
                } else {
                    Phase::Cruise { left: CRUISE }
                }
            }
            Phase::Ease { rounds } => {
                if rounds < 2 && self.waits() {
                    Phase::Ease { rounds: rounds + 1 }
                } else {
                    Phase::Cruise { left: CRUISE }
                }
            }
            Phase::Cruise { left } => {
                if more_lost > 2.0 * MORE_LOST {
                    // The line brings less than it did: forget how fast it was.
                    let keep = self.rates.len().min(2);
                    self.rates.drain(..self.rates.len() - keep);
                }
                if left > 0 {
                    return Phase::Cruise { left: left - 1 };
                }
                if self.waits() {
                    return Phase::Ease { rounds: 0 };
                }
                self.before = self.line();
                Phase::Try
            }
        }
    }
}

/// [`Pace`] for a QUIC connection.
#[derive(Debug, Clone)]
pub struct Paced {
    pace: Pace,
    mtu: u64,
}

#[derive(Debug, Default)]
pub struct PacedConfig;

impl ControllerFactory for PacedConfig {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        Box::new(Paced {
            pace: Pace::new(now),
            mtu: mtu.into(),
        })
    }
}

impl Controller for Paced {
    fn on_sent(&mut self, _: Instant, bytes: u64, _: u64) {
        self.pace.sent(bytes);
    }

    fn on_cwnd_limited(&mut self) {
        self.pace.window_full();
    }

    fn on_ack(
        &mut self,
        now: Instant,
        _sent: Instant,
        bytes: u64,
        _pn: u64,
        app_limited: bool,
        rtt: &RttEstimator,
    ) {
        self.pace.arrived(now, bytes, rtt.get(), app_limited);
    }

    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: bool, lost: u64, _: u64) {
        self.pace.lost(lost);
    }

    fn on_mtu_update(&mut self, mtu: u16) {
        self.mtu = mtu.into();
    }

    fn window(&self) -> u64 {
        self.pace.window().max(16 * self.mtu)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is a positive number far below the limit"
    )]
    fn metrics(&self) -> ControllerMetrics {
        let rate = self.pace.to_send() as u64;
        let mut m = ControllerMetrics::default();
        m.congestion_window = self.window();
        m.pacing_rate = Some(rate);
        // A millisecond's worth at once.
        m.send_quantum = Some((rate / 1000).clamp(2 * self.mtu, 64 * 1024));
        m
    }

    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }

    fn initial_window(&self) -> u64 {
        FIRST
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[cfg(test)]
#[expect(
    clippy::cast_precision_loss,
    reason = "what a made-up line does needn't be exact"
)]
mod tests {
    use super::*;

    const PACKET: u64 = 1200;

    /// A made-up line: this fast, this long, with room for packets to wait, and some that get
    /// lost.
    #[derive(Debug, Clone, Copy)]
    struct Line {
        /// Bytes a second.
        speed: f64,
        /// There and back.
        rtt: Duration,
        /// How long packets may wait.
        room: Duration,
        loss: f64,
        /// The sender is woken this often, and not always on time.
        wakes: Duration,
    }

    const LINE: Line = Line {
        speed: 25e6,
        rtt: Duration::from_millis(165),
        room: Duration::from_millis(80),
        loss: 0.0,
        wakes: Duration::from_millis(1),
    };

    #[derive(Debug, Default)]
    struct Went {
        /// Of the line's speed.
        share: f64,
        /// Of what was sent.
        dropped: f64,
        /// How long packets waited on average.
        wait: Duration,
    }

    /// Always the same numbers, so that a test does the same each time.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
            self.0 = next.wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 40) as f64 / f64::from(1 << 24)
        }
    }

    /// Send over the lines, one after the other, each for as long as it says, and tell how the
    /// last went. The first `skip` of it doesn't count.
    fn send(lines: &[(Line, Duration)], skip: Duration) -> Went {
        let step = Duration::from_millis(1);
        let mut dice = Dice(7);
        let mut now = Instant::now();
        let mut pace = Pace::new(now);
        let (mut free, mut tokens, mut flying) = (now, 0.0, 0);
        let (mut wakes, mut woke) = (now, now);
        // When it is known what became of a packet: it took this long, or got lost.
        let mut news: VecDeque<(Instant, Option<Duration>)> = VecDeque::new();
        let mut srtt = None::<Duration>;
        let mut went = Went::default();
        for (line, time) in lines {
            let counts = now + skip.min(*time);
            let end = now + *time;
            let (mut sent, mut full, mut came, mut waited) = (0, 0, 0, Duration::ZERO);
            while now < end {
                now += step;
                while news.front().is_some_and(|(at, _)| *at <= now) {
                    let (_, took) = news.pop_front().unwrap();
                    flying -= PACKET;
                    if let Some(took) = took {
                        let s = srtt.map_or(took, |s| (s * 7 + took) / 8);
                        srtt = Some(s);
                        pace.arrived(now, PACKET, s, false);
                        came += u64::from(now > counts);
                    } else {
                        pace.lost(PACKET);
                    }
                }
                if now < wakes {
                    continue;
                }
                wakes = now + line.wakes.mul_f64(0.5 + dice.roll());
                // As the library does it: 2 ms worth at once, or ten packets if that is more.
                let most = (pace.to_send() * 0.002).clamp(10.0 * 1200.0, 256.0 * 1200.0);
                let most = most.min(pace.to_send() * 0.01).max(1200.0);
                tokens = (tokens + pace.to_send() * (now - woke).as_secs_f64()).min(most);
                woke = now;
                while tokens >= PACKET as f64 && flying + PACKET <= pace.window() {
                    tokens -= PACKET as f64;
                    flying += PACKET;
                    pace.sent(PACKET);
                    free = free.max(now);
                    let wait = free - now;
                    let known = now + wait + line.rtt;
                    sent += u64::from(now > counts);
                    if wait > line.room {
                        full += u64::from(now > counts);
                        news.push_back((known, None));
                        continue;
                    }
                    if now > counts {
                        waited += wait;
                    }
                    free += Duration::from_secs_f64(PACKET as f64 / line.speed);
                    let lost = dice.roll() < line.loss;
                    news.push_back((known, (!lost).then_some(wait + line.rtt)));
                }
                if tokens >= PACKET as f64 {
                    pace.window_full();
                }
            }
            let seconds = time.saturating_sub(skip).as_secs_f64().max(0.001);
            went = Went {
                share: (came * PACKET) as f64 / seconds / line.speed,
                dropped: full as f64 / sent.max(1) as f64,
                wait: waited / u32::try_from(sent.max(1)).unwrap(),
            };
        }
        went
    }

    const SOON: Duration = Duration::from_secs(5);

    fn over(line: Line) -> Went {
        send(&[(line, Duration::from_secs(30))], SOON)
    }

    #[test]
    fn it_fills_the_line_and_leaves_room() {
        for speed in [1e6, 25e6, 110e6] {
            let went = over(Line { speed, ..LINE });
            assert!(went.share > 0.85, "{speed}: {went:?}");
            assert!(went.dropped < 0.01, "{speed}: {went:?}");
            assert!(went.wait < Duration::from_millis(30), "{speed}: {went:?}");
        }
    }

    #[test]
    fn lost_packets_dont_slow_it_down() {
        for loss in [0.01, 0.08, 0.2] {
            let went = over(Line { loss, ..LINE });
            // What gets lost can't arrive.
            let most = 1.0 - loss;
            assert!(went.share > most * 0.8, "{loss}: {went:?}");
            assert!(went.dropped < 0.02, "{loss}: {went:?}");
        }
    }

    #[test]
    fn hardly_any_room_to_wait() {
        let room = Duration::from_millis(2);
        let went = over(Line { room, ..LINE });
        assert!(went.share > 0.75, "{went:?}");
        assert!(went.dropped < 0.06, "{went:?}");
    }

    #[test]
    fn being_woken_late_isnt_a_slow_line() {
        let near = Line {
            rtt: Duration::from_millis(1),
            ..LINE
        };
        for (line, late) in [(LINE, 4), (LINE, 16), (near, 4), (near, 16)] {
            let went = over(Line {
                speed: 10e6,
                wakes: Duration::from_millis(late),
                ..line
            });
            assert!(went.share > 0.75, "{line:?}, {late}: {went:?}");
            assert!(went.dropped < 0.04, "{line:?}, {late}: {went:?}");
        }
    }

    #[test]
    fn it_follows_the_line() {
        let slow = Line { speed: 5e6, ..LINE };
        let time = Duration::from_secs(15);
        for (name, lines) in [
            ("slower", [(LINE, time), (slow, time)]),
            ("faster", [(slow, time), (LINE, time)]),
        ] {
            let went = send(&lines, SOON);
            assert!(went.share > 0.8 && went.dropped < 0.05, "{name}: {went:?}");
        }
    }

    #[test]
    fn a_longer_way_isnt_a_full_line() {
        let longer = Line {
            rtt: Duration::from_millis(260),
            ..LINE
        };
        let time = Duration::from_secs(15);
        let went = send(&[(LINE, time), (longer, time * 2)], time);
        assert!(went.share > 0.8, "{went:?}");
    }
}
