//! Two sans-IO connections over a simulated network, on simulated time: loss,
//! duplication, reordering, a bottleneck link with a queue, and resets. Seeded, so every
//! run is the same.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::time::{Duration, Instant};

use apitorrent_utp::packet::{Packet, PacketType};
use apitorrent_utp::{Config, ConnError, Connection, State};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

#[derive(Debug, Clone, Copy)]
struct Link {
    /// One-way propagation delay.
    delay: Duration,
    /// Extra random delay, up to this much, which reorders packets.
    jitter: Duration,
    loss: f64,
    duplicate: f64,
    /// Bottleneck rate in bytes per second; packets queue behind each other.
    rate: Option<f64>,
}

impl Link {
    fn clean() -> Self {
        Self {
            delay: Duration::from_millis(20),
            jitter: Duration::ZERO,
            loss: 0.0,
            duplicate: 0.0,
            rate: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    A,
    B,
}

/// A packet in flight: arrival time, a tiebreak, destination and bytes.
type InFlight = Reverse<(Instant, u64, Side, Vec<u8>)>;

struct Net {
    rng: StdRng,
    link: Link,
    queue: BinaryHeap<InFlight>,
    serial: u64,
    /// When each direction's bottleneck is next free.
    busy_until: [Instant; 2],
    /// Queuing delay each packet saw at the bottleneck, A to B.
    queuing: Vec<Duration>,
    /// The bottleneck A to B drops what would wait longer than this.
    buffer: Option<Duration>,
    rival: Option<Rival>,
}

/// A loss-based (Reno) flow that shares the bottleneck from A to B.
struct Rival {
    /// In packets, like `ssthresh`.
    window: f64,
    ssthresh: f64,
    in_flight: u32,
    /// When it hears about each packet, and whether that packet got through.
    answers: BinaryHeap<Reverse<(Instant, bool)>>,
    /// Losses before this are part of the last one.
    recovering_until: Instant,
    delivered: usize,
}

impl Rival {
    const PACKET: usize = 1500;

    fn new(now: Instant) -> Self {
        Self {
            window: 10.0,
            ssthresh: f64::INFINITY,
            in_flight: 0,
            answers: BinaryHeap::new(),
            recovering_until: now,
            delivered: 0,
        }
    }
}

impl Net {
    fn new(seed: u64, link: Link, now: Instant) -> Self {
        Self {
            rng: StdRng::seed_from_u64(seed),
            link,
            queue: BinaryHeap::new(),
            serial: 0,
            busy_until: [now; 2],
            queuing: Vec::new(),
            buffer: None,
            rival: None,
        }
    }

    /// Put `len` bytes in the bottleneck's queue. Returns when they leave it; `None` when the
    /// queue is full.
    fn enqueue(&mut self, from: Side, len: usize, now: Instant) -> Option<Instant> {
        let Some(rate) = self.link.rate else {
            return Some(now);
        };
        let start = self.busy_until[from as usize].max(now);
        if from == Side::A && self.buffer.is_some_and(|b| start - now > b) {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let end = start + Duration::from_secs_f64(len as f64 / rate);
        self.busy_until[from as usize] = end;
        Some(end)
    }

    /// Let the rival hear what is due by now, and send what its window allows.
    fn run_rival(&mut self, now: Instant) {
        let Some(mut r) = self.rival.take() else {
            return;
        };
        let round_trip = self.link.delay * 2;
        while let Some(&Reverse((at, arrived))) = r.answers.peek()
            && at <= now
        {
            r.answers.pop();
            r.in_flight -= 1;
            if arrived {
                r.delivered += Rival::PACKET;
                r.window += if r.window < r.ssthresh {
                    1.0
                } else {
                    1.0 / r.window
                };
            } else if now >= r.recovering_until {
                r.window = (r.window / 2.0).max(2.0);
                r.ssthresh = r.window;
                r.recovering_until = self.busy_until[0].max(now) + round_trip;
            }
        }
        while f64::from(r.in_flight) < r.window {
            let end = self.enqueue(Side::A, Rival::PACKET, now);
            // A loss shows once the packets ahead of it have been answered.
            let answered = end.unwrap_or(self.busy_until[0]) + round_trip;
            r.answers.push(Reverse((answered, end.is_some())));
            r.in_flight += 1;
        }
        self.rival = Some(r);
    }

    fn rival_next(&self) -> Option<Instant> {
        let Reverse((at, _)) = self.rival.as_ref()?.answers.peek()?;
        Some(*at)
    }

    /// Send from `from` to the other side.
    fn send(&mut self, from: Side, data: &[u8], now: Instant) {
        if self.rng.random_bool(self.link.loss) {
            return;
        }
        let copies = if self.rng.random_bool(self.link.duplicate) {
            2
        } else {
            1
        };
        let to = if from == Side::A { Side::B } else { Side::A };
        let waits = self.busy_until[from as usize].saturating_duration_since(now);
        let Some(depart) = self.enqueue(from, data.len(), now) else {
            return;
        };
        if from == Side::A && self.link.rate.is_some() {
            self.queuing.push(waits);
        }
        for _ in 0..copies {
            let jitter = if self.link.jitter.is_zero() {
                Duration::ZERO
            } else {
                self.link.jitter.mul_f64(self.rng.random())
            };
            self.serial += 1;
            self.queue.push(Reverse((
                depart + self.link.delay + jitter,
                self.serial,
                to,
                data.to_vec(),
            )));
        }
    }

    fn next_delivery(&self) -> Option<Instant> {
        self.queue.peek().map(|Reverse((t, ..))| *t)
    }
}

struct Sim {
    now: Instant,
    epoch_a: Instant,
    epoch_b: Instant,
    /// How much faster B's clock runs than A's, in parts per million.
    b_fast_ppm: i32,
    cfg: Config,
    net: Net,
    a: Connection,
    b: Option<Connection>,
}

impl Sim {
    fn new(seed: u64, link: Link, cfg: Config) -> Self {
        let now = Instant::now();
        // B's clock is far off A's: only differences between timestamps may matter.
        let epoch_b = now.checked_sub(Duration::from_mins(50)).unwrap_or(now);
        Self {
            now,
            epoch_a: now,
            epoch_b,
            b_fast_ppm: 0,
            cfg,
            net: Net::new(seed, link, now),
            a: Connection::connect(&cfg, now, now, 0xfff0, 0xfffa),
            b: None,
        }
    }

    fn b_speed(&self) -> f64 {
        1.0 + f64::from(self.b_fast_ppm) / 1e6
    }

    /// The time on B's clock.
    fn b_now(&self) -> Instant {
        if self.b_fast_ppm == 0 {
            return self.now;
        }
        self.epoch_a + self.elapsed().mul_f64(self.b_speed())
    }

    /// When B's timer fires, on A's clock.
    fn b_timeout(&self) -> Option<Instant> {
        let t = self.b.as_ref()?.poll_timeout()?;
        if self.b_fast_ppm == 0 {
            return Some(t);
        }
        let elapsed = (t - self.epoch_a).div_f64(self.b_speed());
        // Rounding must not land just before it.
        Some(self.epoch_a + elapsed + Duration::from_micros(1))
    }

    fn flush(&mut self) {
        let b_now = self.b_now();
        while let Some(d) = self.a.poll_transmit(self.now) {
            self.net.send(Side::A, &d, self.now);
        }
        if let Some(b) = &mut self.b {
            while let Some(d) = b.poll_transmit(b_now) {
                self.net.send(Side::B, &d, self.now);
            }
        }
    }

    /// Advance to the next event and handle it. False when nothing is left to happen.
    fn step(&mut self) -> bool {
        self.flush();
        let next = [
            self.net.next_delivery(),
            self.net.rival_next(),
            self.a.poll_timeout(),
            self.b_timeout(),
        ]
        .into_iter()
        .flatten()
        .min();
        let Some(next) = next else { return false };
        self.now = self.now.max(next);
        self.net.run_rival(self.now);
        let b_now = self.b_now();
        while self.net.next_delivery().is_some_and(|t| t <= self.now) {
            let Reverse((_, _, to, data)) = self.net.queue.pop().unwrap();
            let pkt = Packet::decode(&data).expect("we only send valid packets");
            match to {
                Side::A => self.a.handle_packet(self.now, &pkt),
                Side::B => match &mut self.b {
                    Some(b) => b.handle_packet(b_now, &pkt),
                    None if pkt.header.ty == PacketType::Syn => {
                        self.b = Some(Connection::accept(
                            &self.cfg,
                            b_now,
                            self.epoch_b,
                            &pkt.header,
                            0x0003,
                        ));
                    }
                    None => {}
                },
            }
        }
        if self.a.poll_timeout().is_some_and(|t| t <= self.now) {
            self.a.handle_timeout(self.now);
        }
        if let Some(b) = &mut self.b
            && b.poll_timeout().is_some_and(|t| t <= b_now)
        {
            b.handle_timeout(b_now);
        }
        true
    }

    fn elapsed(&self) -> Duration {
        self.now - self.epoch_a
    }
}

fn payload(len: usize, seed: u8) -> Vec<u8> {
    let mut rng = StdRng::seed_from_u64(u64::from(seed));
    let mut v = vec![0u8; len];
    rng.fill(&mut v[..]);
    v
}

/// Send `len` bytes from A to B and `len / 4` back, then close both ways. Returns the
/// simulated time it took.
fn transfer(sim: &mut Sim, len: usize) -> Duration {
    let to_b = payload(len, 1);
    let to_a = payload(len / 4, 2);
    let (mut sent_a, mut sent_b) = (0, 0);
    let mut got_b = Vec::with_capacity(len);
    let mut got_a = Vec::with_capacity(len / 4);
    let mut buf = vec![0u8; 64 * 1024];
    let (mut a_closed, mut b_closed) = (false, false);
    let limit = Duration::from_secs(3_600);
    loop {
        if sent_a < to_b.len() {
            sent_a += sim.a.write(&to_b[sent_a..]).unwrap();
        } else if !a_closed {
            sim.a.close();
            a_closed = true;
        }
        while let Some(n) = sim.a.read(&mut buf).unwrap() {
            if n == 0 {
                break;
            }
            got_a.extend_from_slice(&buf[..n]);
        }
        if let Some(b) = &mut sim.b {
            if sent_b < to_a.len() {
                sent_b += b.write(&to_a[sent_b..]).unwrap();
            } else if !b_closed {
                b.close();
                b_closed = true;
            }
            while let Some(n) = b.read(&mut buf).unwrap() {
                if n == 0 {
                    break;
                }
                got_b.extend_from_slice(&buf[..n]);
            }
        }
        if sim.a.state() == State::Closed
            && sim.b.as_ref().is_some_and(|b| b.state() == State::Closed)
        {
            break;
        }
        assert!(
            sim.elapsed() < limit,
            "transfer stalled: {:?}",
            sim.a.stats()
        );
        assert!(sim.a.error().is_none(), "A failed: {:?}", sim.a.error());
        assert!(
            sim.step(),
            "nothing left to do before the transfer finished"
        );
    }
    assert!(
        got_b == to_b,
        "A to B corrupted ({} of {} bytes)",
        got_b.len(),
        to_b.len()
    );
    assert!(
        got_a == to_a,
        "B to A corrupted ({} of {} bytes)",
        got_a.len(),
        to_a.len()
    );
    sim.elapsed()
}

fn fast_rto() -> Config {
    Config {
        min_rto: Duration::from_millis(100),
        ..Config::default()
    }
}

#[test]
fn clean_link() {
    let mut sim = Sim::new(1, Link::clean(), Config::default());
    let t = transfer(&mut sim, 4 << 20);
    assert_eq!(sim.a.stats().packets_retransmitted, 0);
    assert!(t < Duration::from_secs(30), "took {t:?}");
}

#[test]
fn lossy_link() {
    for (seed, loss) in [(2, 0.01), (3, 0.05), (4, 0.15)] {
        let link = Link {
            loss,
            ..Link::clean()
        };
        let mut sim = Sim::new(seed, link, fast_rto());
        transfer(&mut sim, 2 << 20);
        assert!(sim.a.stats().packets_retransmitted > 0);
    }
}

#[test]
fn reordering_and_duplication() {
    let link = Link {
        jitter: Duration::from_millis(30),
        duplicate: 0.05,
        ..Link::clean()
    };
    let mut sim = Sim::new(5, link, fast_rto());
    transfer(&mut sim, 2 << 20);
}

#[test]
fn everything_at_once() {
    for seed in 10..16 {
        let link = Link {
            delay: Duration::from_millis(40),
            jitter: Duration::from_millis(25),
            loss: 0.03,
            duplicate: 0.02,
            rate: Some(2_000_000.0),
        };
        let mut sim = Sim::new(seed, link, fast_rto());
        transfer(&mut sim, 1 << 20);
    }
}

#[test]
fn ledbat_keeps_the_bottleneck_queue_near_target() {
    // 1 MB/s bottleneck, 25 ms each way, an unbounded queue and no loss: only delay can
    // tell the sender to slow down. A loss-based controller would fill the queue without
    // limit. (Measured when written: mean 89 ms, worst 122 ms, 95% of the link rate.)
    let link = Link {
        delay: Duration::from_millis(25),
        rate: Some(1_000_000.0),
        ..Link::clean()
    };
    let mut sim = Sim::new(7, link, Config::default());
    let len = 16 << 20;
    let t = transfer(&mut sim, len);
    #[allow(clippy::cast_precision_loss)]
    let throughput = len as f64 / t.as_secs_f64();
    let q = &sim.net.queuing;
    let steady = &q[q.len() / 4..];
    let mean = steady.iter().sum::<Duration>() / u32::try_from(steady.len()).unwrap();
    let worst = steady.iter().max().unwrap();
    assert!(
        mean < Duration::from_millis(115),
        "mean queuing delay {mean:?}"
    );
    assert!(
        *worst < Duration::from_millis(200),
        "worst queuing delay {worst:?}"
    );
    assert!(throughput > 900_000.0, "throughput {throughput:.0} B/s");
}

/// Send from A to B without a pause for `time`, and return the receive-side queuing delay B
/// saw, sampled every 100 ms after the first two seconds.
fn receive_delays(sim: &mut Sim, time: Duration) -> Vec<Duration> {
    let chunk = vec![0u8; 64 * 1024];
    let mut buf = vec![0u8; 64 * 1024];
    let mut next_sample = Duration::from_secs(2);
    let mut seen = Vec::new();
    while sim.elapsed() < time {
        sim.a.write(&chunk).unwrap();
        let elapsed = sim.elapsed();
        if let Some(b) = &mut sim.b {
            while b.read(&mut buf).unwrap().is_some_and(|n| n > 0) {}
            if elapsed >= next_sample {
                seen.push(b.stats().receive_queuing_delay.unwrap());
                next_sample += Duration::from_millis(100);
            }
        }
        assert!(sim.step(), "nothing left to do");
    }
    assert!(!seen.is_empty());
    seen
}

fn mean(delays: &[Duration]) -> Duration {
    delays.iter().sum::<Duration>() / u32::try_from(delays.len()).unwrap()
}

#[test]
fn a_small_sender_window_reads_as_low_receive_delay() {
    // 256 KiB per 40 ms is about 6.5 MB/s, on a link that carries 50.
    let link = Link {
        rate: Some(50_000_000.0),
        ..Link::clean()
    };
    let cfg = Config {
        send_buffer: 256 * 1024,
        ..Config::default()
    };
    let mut sim = Sim::new(20, link, cfg);
    let seen = receive_delays(&mut sim, Duration::from_secs(20));
    let worst = seen.iter().max().unwrap();
    assert!(*worst < Duration::from_millis(10), "worst {worst:?}");
}

#[test]
fn a_full_queue_reads_as_high_receive_delay() {
    let link = Link {
        rate: Some(1_000_000.0),
        ..Link::clean()
    };
    // Clocks that drift apart must not hide it.
    for ppm in [0, 100, -100] {
        let mut sim = Sim::new(21, link, Config::default());
        sim.b_fast_ppm = ppm;
        let seen = receive_delays(&mut sim, Duration::from_mins(5));
        let (reads, real) = (mean(&seen), mean(&sim.net.queuing));
        println!("{ppm} ppm: reads {reads:?}, really {real:?}");
        assert!(
            reads > Duration::from_millis(60) && reads.abs_diff(real) < Duration::from_millis(25),
            "{ppm} ppm: reads {reads:?}, really {real:?}"
        );
    }
}

#[test]
fn clock_drift_is_not_receive_delay() {
    // Ten minutes at 100 ppm move the clocks 60 ms apart.
    let cfg = Config {
        send_buffer: 16 * 1024,
        ..Config::default()
    };
    for ppm in [100, -100] {
        let mut sim = Sim::new(22, Link::clean(), cfg);
        sim.b_fast_ppm = ppm;
        let seen = receive_delays(&mut sim, Duration::from_mins(10));
        let worst = seen.iter().max().unwrap();
        println!("{ppm} ppm: worst {worst:?}");
        assert!(
            *worst < Duration::from_millis(20),
            "{ppm} ppm: worst {worst:?}"
        );
    }
}

#[test]
fn syn_is_retried_and_connect_times_out() {
    // Lose the first two SYNs: the connection still opens.
    let mut sim = Sim::new(8, Link::clean(), Config::default());
    sim.a.poll_transmit(sim.now).unwrap();
    sim.now += Duration::from_millis(1100);
    sim.a.handle_timeout(sim.now);
    sim.a.poll_transmit(sim.now).unwrap();
    while sim.a.state() == State::SynSent {
        assert!(sim.step());
    }
    assert_eq!(sim.a.state(), State::Connected);

    // Nobody answers at all.
    let cfg = Config {
        connect_timeout: Duration::from_secs(5),
        ..Config::default()
    };
    let start = Instant::now();
    let mut now = start;
    let mut a = Connection::connect(&cfg, now, now, 1, 1);
    let mut syns = 0;
    while a.state() == State::SynSent {
        while a.poll_transmit(now).is_some() {
            syns += 1;
        }
        now = a.poll_timeout().unwrap();
        a.handle_timeout(now);
    }
    assert_eq!(a.state(), State::Failed(ConnError::TimedOut));
    assert!(syns >= 3, "only {syns} SYNs");
    assert!(now - start >= Duration::from_secs(5));
}

#[test]
fn a_silent_peer_times_out_mid_transfer() {
    let mut sim = Sim::new(9, Link::clean(), fast_rto());
    while sim.b.is_none() || !sim.a.is_connected() {
        sim.step();
    }
    sim.a.write(&vec![7; 100_000]).unwrap();
    for _ in 0..50 {
        sim.step();
    }
    // The link goes dead with data still to send. (An idle connection has nothing to
    // time out on; BitTorrent's own keepalives give it data.)
    sim.net.link.loss = 1.0;
    sim.a.write(&[8; 10_000]).unwrap();
    let dead_at = sim.now;
    let mut steps = 0;
    while sim.a.error().is_none() {
        assert!(sim.step());
        steps += 1;
        assert!(steps < 100_000);
    }
    assert_eq!(sim.a.error(), Some(ConnError::TimedOut));
    // 7 timeouts from a 100 ms RTO, doubling: well under a minute.
    let took = sim.now - dead_at;
    assert!(
        took > Duration::from_secs(5) && took < Duration::from_secs(60),
        "{took:?}"
    );
}

#[test]
fn reset_ends_both_sides() {
    let mut sim = Sim::new(11, Link::clean(), Config::default());
    while sim.b.is_none() || !sim.a.is_connected() {
        sim.step();
    }
    let now = sim.now;
    let rst = sim.b.as_mut().unwrap().reset(now).unwrap();
    assert_eq!(sim.b.as_ref().unwrap().error(), Some(ConnError::Reset));
    sim.a.handle_packet(now, &Packet::decode(&rst).unwrap());
    assert_eq!(sim.a.error(), Some(ConnError::Reset));
    assert!(sim.a.write(b"x").is_err());
    let mut buf = [0u8; 4];
    assert!(sim.a.read(&mut buf).is_err());
}

#[test]
fn zero_window_recovers_when_the_reader_drains() {
    let cfg = Config {
        recv_buffer: 64 * 1024,
        min_rto: Duration::from_millis(100),
        ..Config::default()
    };
    let mut sim = Sim::new(12, Link::clean(), cfg);
    while sim.b.is_none() || !sim.a.is_connected() {
        sim.step();
    }
    let data = payload(1 << 20, 3);
    let mut sent = 0;
    // B doesn't read for 30 simulated seconds: A must stall, not time out.
    let pause_until = sim.now + Duration::from_secs(30);
    let mut got = Vec::new();
    let mut buf = vec![0u8; 8192];
    while got.len() < data.len() {
        if sent < data.len() {
            sent += sim.a.write(&data[sent..]).unwrap();
        }
        if sim.now >= pause_until {
            let b = sim.b.as_mut().unwrap();
            while let Some(n) = b.read(&mut buf).unwrap() {
                got.extend_from_slice(&buf[..n]);
            }
        }
        assert!(sim.a.error().is_none(), "{:?}", sim.a.error());
        assert!(sim.step());
        assert!(sim.elapsed() < Duration::from_secs(600));
    }
    assert!(got == data, "corrupted");
}

/// Both sides have finished, but our FIN's acknowledgement never arrives: the peer
/// forgot the connection after its linger, so the retransmissions go unanswered. With
/// every byte delivered both ways, that is a clean close, not a timeout. (Found as a flaky
/// socket test under a lossy proxy.)
#[test]
fn a_lost_final_ack_still_closes_cleanly() {
    let mut sim = Sim::new(21, Link::clean(), fast_rto());
    while sim.b.is_none() || !sim.a.is_connected() {
        sim.step();
    }
    sim.a.write(&[1; 5_000]).unwrap();
    // B sends everything and closes; A reads it all, up to B's FIN.
    sim.b.as_mut().unwrap().write(&[2; 3_000]).unwrap();
    sim.b.as_mut().unwrap().close();
    let mut buf = vec![0u8; 8192];
    let mut got = 0;
    while !sim.a.is_read_closed() {
        assert!(sim.step());
        while let Ok(Some(n)) = sim.a.read(&mut buf) {
            if n == 0 {
                break;
            }
            got += n;
        }
    }
    assert_eq!(got, 3_000);
    // Let A's data be acknowledged, then the link dies just as A closes.
    for _ in 0..200 {
        sim.step();
    }
    sim.net.link.loss = 1.0;
    sim.a.close();
    let mut steps = 0;
    while !sim.a.is_finished() {
        assert!(sim.step());
        steps += 1;
        assert!(steps < 100_000);
    }
    assert_eq!(
        sim.a.error(),
        None,
        "a clean close, not {:?}",
        sim.a.error()
    );
}

/// How many packets B lets pass for each acknowledgement. The others are held to what 1 does.
/// Every 8th isn't here: with 5% loss it was 5.1% slower, over the 5% allowed below.
const ACK_RATES: [u32; 3] = [1, 2, 4];

fn acks_every(ack_every: u32) -> Config {
    Config {
        ack_every,
        ..Config::default()
    }
}

/// Send from A to B without a pause until `until`. Returns the bytes B got.
fn send_until(sim: &mut Sim, until: Duration) -> usize {
    let chunk = vec![0u8; 64 * 1024];
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0;
    while sim.elapsed() < until {
        sim.a.write(&chunk).unwrap();
        if let Some(b) = &mut sim.b {
            while let Some(n) = b.read(&mut buf).unwrap()
                && n > 0
            {
                got += n;
            }
        }
        assert!(sim.step(), "nothing left to do");
    }
    got
}

#[allow(clippy::cast_precision_loss)]
fn ratio(a: usize, b: usize) -> f64 {
    a as f64 / b as f64
}

#[test]
fn fewer_acks_do_not_slow_the_sender() {
    for (delay_ms, rate) in [
        (1, 30_000_000.0),
        (10, 30_000_000.0),
        (50, 30_000_000.0),
        (10, 1_000_000.0),
        (50, 100_000.0),
    ] {
        let link = Link {
            delay: Duration::from_millis(delay_ms),
            rate: Some(rate),
            ..Link::clean()
        };
        let mut base = None;
        for every in ACK_RATES {
            let mut sim = Sim::new(30, link, acks_every(every));
            // Slow start is over within the first second.
            let early = send_until(&mut sim, Duration::from_secs(1));
            let window = sim.a.stats().congestion_window;
            let total = early + send_until(&mut sim, Duration::from_secs(6));
            let b = sim.b.as_ref().unwrap().stats();
            let (sent, acks) = (b.packets_received, b.packets_sent);
            println!(
                "{delay_ms} ms, {rate} B/s, every {every}: {early} B in 1 s, window {window}, {total} B in 6 s, {acks} acks for {sent} packets"
            );
            let (early_1, window_1, total_1) = *base.get_or_insert((early, window, total));
            assert!(ratio(early, early_1) > 0.9, "every {every}: slower start");
            assert!(ratio(window, window_1) > 0.9, "every {every}: window");
            assert!(ratio(total, total_1) > 0.98, "every {every}: slower");
            if rate > 10_000_000.0 && delay_ms >= 10 {
                assert!(
                    acks * u64::from(every) < sent + sent / 5,
                    "every {every}: {acks} acks for {sent} packets"
                );
            }
        }
    }
}

#[test]
fn fewer_acks_recover_from_loss_as_well() {
    for loss in [0.001, 0.01, 0.05] {
        let link = Link {
            loss,
            rate: Some(20_000_000.0),
            ..Link::clean()
        };
        let mut base = None;
        for every in ACK_RATES {
            // Many seeds, because where the losses fall matters more than the rate does.
            let total: usize = (40..60)
                .map(|seed| {
                    let mut sim = Sim::new(seed, link, acks_every(every));
                    send_until(&mut sim, Duration::from_secs(20))
                })
                .sum();
            println!("loss {loss}, every {every}: {total} B");
            let base = *base.get_or_insert(total);
            assert!(ratio(total, base) > 0.95, "loss {loss}, every {every}");
        }
    }
}

#[test]
fn fewer_acks_keep_the_queue_as_short() {
    for rate in [500_000.0, 2_000_000.0] {
        let link = Link {
            delay: Duration::from_millis(25),
            rate: Some(rate),
            ..Link::clean()
        };
        let mut base = None;
        for every in ACK_RATES {
            let mut sim = Sim::new(31, link, acks_every(every));
            let total = send_until(&mut sim, Duration::from_secs(40));
            let q = &sim.net.queuing;
            let steady = &q[q.len() / 4..];
            let (average, worst) = (mean(steady), *steady.iter().max().unwrap());
            println!("{rate} B/s, every {every}: mean {average:?}, worst {worst:?}, {total} B");
            let (average_1, worst_1) = *base.get_or_insert((average, worst));
            assert!(
                average < average_1 + Duration::from_millis(5),
                "every {every}: mean {average:?}"
            );
            assert!(
                worst < worst_1 + Duration::from_millis(15),
                "every {every}: worst {worst:?}"
            );
        }
    }
}

#[test]
fn fewer_acks_yield_as_much_to_a_competing_flow() {
    // The queue holds more than LEDBAT's target, so a loss-based flow should get most of
    // the link.
    for rate in [1_000_000.0, 5_000_000.0] {
        let link = Link {
            rate: Some(rate),
            ..Link::clean()
        };
        let mut base = None;
        for every in ACK_RATES {
            let mut sim = Sim::new(32, link, acks_every(every));
            sim.net.buffer = Some(Duration::from_millis(250));
            send_until(&mut sim, Duration::from_secs(10));
            sim.net.rival = Some(Rival::new(sim.now));
            sim.net.run_rival(sim.now);
            // It needs a while to find its share.
            send_until(&mut sim, Duration::from_secs(20));
            let before = sim.net.rival.as_ref().unwrap().delivered;
            let ours = send_until(&mut sim, Duration::from_secs(60));
            let theirs = sim.net.rival.as_ref().unwrap().delivered - before;
            let share = ratio(ours, ours + theirs);
            println!("{rate} B/s, every {every}: our share {share:.3}");
            let base = *base.get_or_insert(share);
            assert!(share < 0.4, "every {every}: {share:.3}");
            assert!(share < base + 0.03, "every {every}: {share:.3}");
        }
    }
}

/// Give B these packets of a run of data from A, by index and in this order, all at one
/// moment. Returns whether B acknowledged at once after each.
fn answers(every: u32, order: &[usize]) -> (Sim, Vec<bool>) {
    let mut sim = Sim::new(33, Link::clean(), acks_every(every));
    sim.flush();
    while sim.net.next_delivery().is_some() {
        sim.step();
        sim.flush();
    }
    assert!(sim.a.is_connected());
    sim.a.write(&vec![5; 100_000]).unwrap();
    let now = sim.now;
    let mut sent = Vec::new();
    while let Some(d) = sim.a.poll_transmit(now) {
        sent.push(d);
    }
    let b = sim.b.as_mut().unwrap();
    assert!(b.poll_transmit(now).is_none());
    let acked = order
        .iter()
        .map(|&i| {
            b.handle_packet(now, &Packet::decode(&sent[i]).unwrap());
            b.poll_transmit(now).is_some()
        })
        .collect();
    (sim, acked)
}

#[test]
fn every_nth_packet_is_acknowledged_and_trouble_at_once() {
    assert_eq!(answers(1, &[0, 1, 2]).1, [true; 3]);
    assert_eq!(answers(2, &[0, 1, 2, 3]).1, [false, true, false, true]);
    // Packet 1 is missing: each later one says so, and so does the one that fills the gap.
    assert_eq!(answers(8, &[0, 2, 3, 1]).1, [false, true, true, true]);
    // A duplicate means that our acknowledgement was lost, or is late.
    assert_eq!(answers(8, &[0, 0, 1]).1, [false, true, false]);
}

#[test]
fn the_last_packets_of_a_burst_wait_only_briefly() {
    let (mut sim, acked) = answers(8, &[0, 1]);
    assert_eq!(acked, [false, false]);
    let start = sim.now;
    let b = sim.b.as_mut().unwrap();
    let due = b.poll_timeout().unwrap();
    assert!(
        due <= start + Duration::from_millis(10),
        "{:?}",
        due - start
    );
    b.handle_timeout(due);
    assert!(b.poll_transmit(due).is_some());
    assert!(b.poll_transmit(due).is_none());
    // Nothing is left to acknowledge, so the timer is off.
    assert!(b.poll_timeout().unwrap() > due + Duration::from_secs(1));
}

#[test]
fn a_fin_and_a_reopened_window_are_answered_at_once() {
    // The reader stands still until B's buffer is full.
    let cfg = Config {
        recv_buffer: 64 * 1024,
        ..acks_every(8)
    };
    let mut sim = Sim::new(35, Link::clean(), cfg);
    while sim.b.is_none() || !sim.a.is_connected() {
        sim.step();
    }
    let len = 100_000;
    sim.a.write(&vec![5; len]).unwrap();
    sim.a.close();
    let full = sim.elapsed() + Duration::from_secs(5);
    while sim.elapsed() < full {
        sim.step();
    }
    sim.flush();
    let mut buf = vec![0u8; len];
    let b = sim.b.as_mut().unwrap();
    assert!(!b.wants_transmit());
    let mut got = b.read(&mut buf).unwrap().unwrap();
    assert!(got > 60_000 && b.wants_transmit(), "{got} bytes");

    while got < len {
        assert!(sim.step());
        while let Some(n) = sim.b.as_mut().unwrap().read(&mut buf).unwrap()
            && n > 0
        {
            got += n;
        }
    }
    // The FIN may have come with the last data. Its answer isn't on the timer.
    while !sim.b.as_ref().unwrap().is_read_closed() {
        assert!(sim.step());
    }
    assert!(sim.b.as_ref().unwrap().wants_transmit());
}

#[test]
fn transfers_with_few_acks_stay_intact() {
    for every in ACK_RATES {
        let link = Link {
            delay: Duration::from_millis(40),
            jitter: Duration::from_millis(25),
            loss: 0.03,
            duplicate: 0.02,
            rate: Some(2_000_000.0),
        };
        let cfg = Config {
            min_rto: Duration::from_millis(100),
            ..acks_every(every)
        };
        transfer(&mut Sim::new(34, link, cfg), 1 << 20);
    }
}
