//! Transfers over a made-up way, in made-up time.

use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, LazyLock};

use super::*;

const MIB: u64 = 1 << 20;
/// What comes at once.
const PIECE: u64 = 64 * 1024;

/// What a file holds at `at`, up to a piece of it.
fn piece(at: u64, length: usize) -> Bytes {
    static ALL: LazyLock<Bytes> = LazyLock::new(|| {
        let all = 0..usize::try_from(PIECE).unwrap() + 251;
        all.map(|n| u8::try_from(n % 251).unwrap()).collect()
    });
    let from = usize::try_from(at % 251).unwrap();
    ALL.slice(from..from + length)
}

fn is_right(at: u64, bytes: &[u8]) -> bool {
    let mut pieces = bytes.chunks(usize::try_from(PIECE).unwrap()).zip(0..);
    pieces.all(|(b, n)| *b == piece(at + n * PIECE, b.len()))
}

/// A way to a server where the number of connections there are says how fast a new one is.
struct Way {
    /// Bytes a second of one connection.
    each: Box<dyn Fn(usize) -> u64 + Send + Sync>,
    /// All connections share what one brings, as over UDP.
    shared: bool,
    /// The server allows this many.
    most: usize,
    open: Arc<AtomicUsize>,
    /// The most there were at once.
    peak: AtomicUsize,
    asked: Mutex<Vec<Range<u64>>>,
    carried: Arc<AtomicU64>,
    gone: Arc<AtomicBool>,
    /// Nothing comes, not even an error.
    mute: Arc<AtomicBool>,
    /// It says that there is no such file.
    ignorant: Arc<AtomicBool>,
}

impl Way {
    fn new(each: impl Fn(usize) -> u64 + Send + Sync + 'static) -> Self {
        Self {
            each: Box::new(each),
            shared: false,
            most: 100,
            open: Arc::default(),
            peak: AtomicUsize::new(0),
            asked: Mutex::default(),
            carried: Arc::default(),
            gone: Arc::default(),
            mute: Arc::default(),
            ignorant: Arc::default(),
        }
    }

    fn carried(&self) -> u64 {
        self.carried.load(Ordering::Relaxed)
    }

    fn asked(&self) -> Vec<Range<u64>> {
        self.asked.lock().unwrap().clone()
    }
}

struct Coming {
    left: Range<u64>,
    each: u64,
    shared: bool,
    open: Arc<AtomicUsize>,
    carried: Arc<AtomicU64>,
    gone: Arc<AtomicBool>,
    mute: Arc<AtomicBool>,
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Source for Way {
    type Part = Coming;
    type End = &'static str;

    async fn open(&self, part: Range<u64>) -> Result<Coming, Trouble<&'static str>> {
        self.asked.lock().unwrap().push(part.clone());
        // There and back.
        tokio::time::sleep(Duration::from_millis(160)).await;
        if self.mute.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        if self.ignorant.load(Ordering::Relaxed) {
            return Err(Trouble::End("no such file"));
        }
        if self.gone.load(Ordering::Relaxed) {
            return Err(Trouble::Lost(Text::raw("no route")));
        }
        if self.open.load(Ordering::Relaxed) >= self.most {
            return Err(Trouble::Busy(Text::raw("too many")));
        }
        let n = self.open.fetch_add(1, Ordering::Relaxed);
        self.peak.fetch_max(n + 1, Ordering::Relaxed);
        Ok(Coming {
            left: part,
            each: (self.each)(n),
            shared: self.shared,
            open: self.open.clone(),
            carried: self.carried.clone(),
            gone: self.gone.clone(),
            mute: self.mute.clone(),
        })
    }
}

impl Part for Coming {
    async fn next(&mut self) -> Result<Option<Bytes>, Text> {
        if self.left.is_empty() {
            return Ok(None);
        }
        let n = PIECE.min(self.left.end - self.left.start);
        let sharing = if self.shared {
            self.open.load(Ordering::Relaxed) as u64
        } else {
            1
        };
        let takes = Duration::from_micros(n * 1_000_000 * sharing / self.each);
        tokio::time::sleep(takes).await;
        if self.mute.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        if self.gone.load(Ordering::Relaxed) {
            return Err(Text::raw("it broke off"));
        }
        self.carried.fetch_add(n, Ordering::Relaxed);
        let from = self.left.start;
        self.left.start += n;
        Ok(Some(piece(from, usize::try_from(n).unwrap())))
    }
}

/// A file of which all is wanted, and maybe someone who reads it.
struct Whole {
    size: u64,
    here: Mutex<Ranges>,
    reader: Mutex<Option<u64>>,
    wanted: Notify,
    yields: AtomicBool,
    full: bool,
}

impl Whole {
    fn new(size: u64) -> Self {
        Self {
            size,
            here: Mutex::default(),
            reader: Mutex::default(),
            wanted: Notify::new(),
            yields: AtomicBool::new(false),
            full: false,
        }
    }

    fn here(&self) -> Ranges {
        self.here.lock().unwrap().clone()
    }

    fn jump(&self, at: u64) {
        *self.reader.lock().unwrap() = Some(at);
        self.wanted.notify_one();
    }
}

impl Target<&'static str> for Whole {
    fn next(&self, coming: &Ranges) -> Option<Range<u64>> {
        let mut all = self.here();
        all.extend(coming);
        let at = self.reader.lock().unwrap().unwrap_or(0);
        all.gap_from(at, self.size)
            .or_else(|| all.gap_from(0, self.size))
    }

    #[allow(clippy::unused_async_trait_impl)]
    async fn take(&self, at: u64, bytes: Bytes) -> Result<(), &'static str> {
        if self.full {
            return Err("the disk is full");
        }
        let part = at..at + bytes.len() as u64;
        assert!(is_right(at, &bytes), "{part:?} isn't right");
        let mut here = self.here.lock().unwrap();
        let before = here.total();
        here.add(part.clone());
        assert_eq!(
            here.total() - before,
            part.end - part.start,
            "it came twice"
        );
        Ok(())
    }

    fn readers(&self) -> Vec<Reader> {
        let at = *self.reader.lock().unwrap();
        let one = at.map(|at| Reader {
            at,
            waits: self.here().len_from(at) == 0,
        });
        one.into_iter().collect()
    }

    fn wanted(&self) -> impl Future<Output = ()> + Send {
        self.wanted.notified()
    }

    fn yields(&self) -> bool {
        self.yields.load(Ordering::Relaxed)
    }
}

#[tokio::test(start_paused = true)]
async fn slow_connections_add_up() {
    let way = Way::new(|_| MIB);
    let file = Whole::new(200 * MIB);
    let start = Instant::now();
    run(&way, &file, &mut Lanes::default()).await.unwrap();
    assert_eq!(file.here().total(), file.size);
    // One alone would take 200 seconds.
    let took = start.elapsed();
    assert!(took < Duration::from_secs(32), "{took:?}");
    assert_eq!(way.peak.load(Ordering::Relaxed), MOST);
    // Next to nothing came for nothing.
    let carried = way.carried.load(Ordering::Relaxed);
    assert!(carried < file.size + 3 * MIB, "{carried}");
}

#[tokio::test(start_paused = true)]
async fn the_front_comes_first() {
    let way = Way::new(|_| MIB);
    let file = Whole::new(400 * MIB);
    let mut lanes = Lanes::default();
    let end = tokio::time::timeout(Duration::from_secs(20), run(&way, &file, &mut lanes));
    assert!(end.await.is_err(), "it takes longer");
    let (front, all) = (file.here().len_from(0), file.here().total());
    assert!(all > 80 * MIB, "{all}");
    assert!(all - front < 50 * MIB, "{front} of {all}");
    // What is left comes the next time.
    run(&way, &file, &mut lanes).await.unwrap();
    assert_eq!(file.here().total(), file.size);
}

#[tokio::test(start_paused = true)]
async fn a_jump_doesnt_wait() {
    let way = Way::new(|_| MIB);
    let file = Whole::new(400 * MIB);
    let mut lanes = Lanes::default();
    let watch = async {
        tokio::time::sleep(Duration::from_secs(10)).await;
        file.jump(300 * MIB);
        tokio::time::sleep(Duration::from_secs(1)).await;
        file.here().len_from(300 * MIB)
    };
    let mut transfer = std::pin::pin!(run(&way, &file, &mut lanes));
    let there = tokio::select! {
        _ = &mut transfer => panic!("too fast"),
        n = watch => n,
    };
    assert!(there > MIB / 2, "{there}");
    transfer.await.unwrap();
    assert_eq!(file.here().total(), file.size);
}

#[tokio::test(start_paused = true)]
async fn one_slow_connection_doesnt_hold_up_the_end() {
    // The first is a hundred times slower.
    let way = Way::new(|n| if n == 0 { MIB / 100 } else { MIB });
    let file = Whole::new(60 * MIB);
    let start = Instant::now();
    run(&way, &file, &mut Lanes::default()).await.unwrap();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(40), "{took:?}");
}

#[tokio::test(start_paused = true)]
async fn as_many_as_the_server_allows() {
    let way = Way {
        most: 3,
        ..Way::new(|_| MIB)
    };
    let file = Whole::new(60 * MIB);
    run(&way, &file, &mut Lanes::default()).await.unwrap();
    assert_eq!(file.here().total(), file.size);
    // It isn't asked for more all the time.
    let asked = way.asked().len();
    assert!(asked < 40, "{asked}");

    let none = Way {
        most: 0,
        ..Way::new(|_| MIB)
    };
    let file = Whole::new(MIB);
    let end = run(&none, &file, &mut Lanes::default()).await;
    assert_eq!(end, Err(Stopped::Lost(Text::raw("too many"))));
}

#[tokio::test(start_paused = true)]
async fn it_goes_on_after_the_way_was_gone() {
    let way = Way::new(|_| MIB);
    let file = Whole::new(60 * MIB);
    let mut lanes = Lanes::default();
    let cut = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        way.gone.store(true, Ordering::Relaxed);
    };
    let (end, ()) = tokio::join!(run(&way, &file, &mut lanes), cut);
    assert!(matches!(end, Err(Stopped::Lost(_))), "{end:?}");
    let here = file.here().total();
    assert!(here > 15 * MIB, "{here}");
    let end = run(&way, &file, &mut lanes).await;
    assert_eq!(end, Err(Stopped::Lost(Text::raw("no route"))));
    way.gone.store(false, Ordering::Relaxed);
    run(&way, &file, &mut lanes).await.unwrap();
    assert_eq!(file.here().total(), file.size);
}

#[tokio::test(start_paused = true)]
async fn it_gives_way() {
    let way = Way::new(|_| MIB);
    let file = Whole::new(60 * MIB);
    let mut lanes = Lanes::default();
    let start = Instant::now();
    let other = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        file.yields.store(true, Ordering::Relaxed);
    };
    let (end, ()) = tokio::join!(run(&way, &file, &mut lanes), other);
    end.unwrap();
    assert!(start.elapsed() < Duration::from_secs(6));
    // Nothing that came was lost.
    let (here, carried) = (file.here().total(), way.carried.load(Ordering::Relaxed));
    assert!(
        here > 15 * MIB && carried - here <= 4 * PIECE,
        "{here} of {carried}"
    );
}

#[tokio::test(start_paused = true)]
async fn what_cant_be_kept_ends_it() {
    let way = Way::new(|_| MIB);
    let file = Whole {
        full: true,
        ..Whole::new(60 * MIB)
    };
    let end = run(&way, &file, &mut Lanes::default()).await;
    assert_eq!(end, Err(Stopped::End("the disk is full")));
    assert_eq!(way.open.load(Ordering::Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn a_small_file_takes_one_connection() {
    let way = Way::new(|_| MIB);
    let file = Whole::new(MIB);
    run(&way, &file, &mut Lanes::default()).await.unwrap();
    assert_eq!(way.asked(), vec![0..MIB; 1]);
    let nothing = Whole::new(0);
    run(&way, &nothing, &mut Lanes::default()).await.unwrap();
    assert_eq!(way.asked().len(), 1);
}

/// The server's own address, and a relay.
fn two(own: Way, relay: Way) -> Routes<Way> {
    Routes {
        ways: Arc::new(Ways::new([0, 0])),
        sources: vec![own, relay],
    }
}

/// How many of a hundred bytes of a file came through the relay.
async fn through_the_relay(ways: &Routes<Way>, size: u64) -> u64 {
    let before: Vec<_> = ways.sources.iter().map(Way::carried).collect();
    let file = Whole::new(size);
    run(ways, &file, &mut Lanes::default()).await.unwrap();
    assert_eq!(file.here().total(), file.size);
    let now: Vec<_> = ways.sources.iter().map(Way::carried).collect();
    (now[1] - before[1]) * 100 / (now[0] - before[0] + now[1] - before[1])
}

#[tokio::test(start_paused = true)]
async fn the_faster_way_is_found() {
    let ways = two(Way::new(|_| MIB), Way::new(|_| 3 * MIB));
    let part = through_the_relay(&ways, 1200 * MIB).await;
    assert!(part > 80, "{part}%");
    assert_eq!(ways.ways.fastest(), Some(1));
    // The next film begins with what is known.
    let part = through_the_relay(&ways, 600 * MIB).await;
    assert!(part > 90, "{part}%");
}

#[tokio::test(start_paused = true)]
async fn a_relay_that_is_no_faster_is_hardly_used() {
    let ways = two(Way::new(|_| MIB), Way::new(|_| MIB + MIB / 10));
    let part = through_the_relay(&ways, 3000 * MIB).await;
    assert!(part < 20, "{part}%");
    assert_eq!(ways.ways.fastest(), Some(0));
}

#[tokio::test(start_paused = true)]
async fn what_counts_is_what_all_bring_together() {
    // Over UDP one connection brings as much as many. It is faster than one over TCP both times.
    let udp = |all: u64| Way {
        shared: true,
        ..Way::new(move |_| all * MIB)
    };
    let ways = two(Way::new(|_| MIB), udp(30));
    let part = through_the_relay(&ways, 2000 * MIB).await;
    assert!(part > 80, "{part}%");
    // With the few connections of the start it looks faster here too, but not for long.
    let ways = two(Way::new(|_| MIB), udp(6));
    let part = through_the_relay(&ways, 2000 * MIB).await;
    assert!(part < 35, "{part}%");
    let part = through_the_relay(&ways, 2000 * MIB).await;
    assert!(part < 10, "{part}%");
    assert_eq!(ways.ways.fastest(), Some(0));
}

#[tokio::test(start_paused = true)]
async fn each_way_has_its_own_number_of_connections() {
    // One connection is enough for the second, and the first is faster with many.
    let udp = Way {
        shared: true,
        ..Way::new(|_| 8 * MIB)
    };
    let ways = two(Way::new(|_| MIB), udp);
    through_the_relay(&ways, 4000 * MIB).await;
    assert_eq!(ways.ways.fastest(), Some(0));
    // It is the other way around, and it is noticed at the start.
    let ways = two(Way::new(|_| MIB / 5), Way::new(|_| MIB));
    let start = Instant::now();
    let part = through_the_relay(&ways, 60 * MIB).await;
    let took = start.elapsed();
    assert!(
        part > 60 && took < Duration::from_secs(40),
        "{part}%, {took:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_uneven_line_doesnt_send_it_back_and_forth() {
    // Both share the last stretch home, and what that brings changes every few seconds. How often
    // it changes depends on luck: 1 to 9 times in 11 minutes, and 4 on average. If it went by one
    // comparison each time, it would be 8.
    let mut changes = 0;
    for _ in 0..10 {
        let start = Instant::now();
        let line = move |_| {
            let now = start.elapsed().as_secs() / 5;
            let tenths = [9, 5, 2, 7, 10, 3, 4, 8, 2, 6, 10][usize::try_from(now % 11).unwrap()];
            MIB * tenths / 5
        };
        let ways = two(Way::new(line), Way::new(line));
        through_the_relay(&ways, 6000 * MIB).await;
        changes += ways.ways.changes();
    }
    assert!(changes <= 60, "{changes}");
}

#[tokio::test(start_paused = true)]
async fn it_changes_with_the_hour() {
    let speed = Arc::new(AtomicU64::new(MIB));
    let own = {
        let speed = speed.clone();
        Way::new(move |_| speed.load(Ordering::Relaxed))
    };
    let ways = two(own, Way::new(|_| MIB));
    through_the_relay(&ways, 1000 * MIB).await;
    assert_eq!(ways.ways.fastest(), Some(0));
    speed.store(MIB / 5, Ordering::Relaxed);
    let part = through_the_relay(&ways, 1000 * MIB).await;
    assert!(part > 80, "{part}%");
    speed.store(MIB, Ordering::Relaxed);
    let part = through_the_relay(&ways, 3000 * MIB).await;
    assert!(part < 50, "{part}%");
    assert_eq!(ways.ways.fastest(), Some(0));
}

#[tokio::test(start_paused = true)]
async fn a_way_that_ends_is_no_end() {
    for mute in [false, true] {
        let ways = two(Way::new(|_| MIB), Way::new(|_| MIB));
        let file = Whole::new(400 * MIB);
        let own = &ways.sources[0];
        let cut = async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let what = if mute { &own.mute } else { &own.gone };
            what.store(true, Ordering::Relaxed);
        };
        let start = Instant::now();
        let mut lanes = Lanes::default();
        let (end, ()) = tokio::join!(run(&ways, &file, &mut lanes), cut);
        if end.is_err() {
            // All broke off at the same moment.
            run(&ways, &file, &mut lanes).await.unwrap();
        }
        assert_eq!(file.here().total(), file.size);
        let took = start.elapsed();
        assert!(took < Duration::from_secs(90), "mute {mute}: {took:?}");
        assert_eq!(ways.ways.usual(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_relay_that_doesnt_work_costs_little() {
    let relay = || Way::new(|_| MIB);
    let gone = relay();
    gone.gone.store(true, Ordering::Relaxed);
    let mute = relay();
    mute.mute.store(true, Ordering::Relaxed);
    // It isn't believed that there is no such file.
    let ignorant = Way {
        ignorant: Arc::new(AtomicBool::new(true)),
        ..relay()
    };
    for relay in [gone, mute, ignorant] {
        let ways = two(Way::new(|_| MIB), relay);
        let start = Instant::now();
        assert_eq!(through_the_relay(&ways, 600 * MIB).await, 0);
        let took = start.elapsed();
        assert!(took < Duration::from_secs(80), "{took:?}");
        let asked = ways.sources[1].asked().len();
        assert!((1..6).contains(&asked), "{asked}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_preferred_relay_is_used_while_it_works() {
    let ranked = |own: Way, relay: Way| Routes {
        ways: Arc::new(Ways::new([1, 0])),
        sources: vec![own, relay],
    };
    // Even if it is much slower.
    let ways = ranked(Way::new(|_| 5 * MIB), Way::new(|_| MIB));
    assert_eq!(ways.ways.usual(), 1);
    assert_eq!(through_the_relay(&ways, 1200 * MIB).await, 100);

    // Without it, the server's own address does.
    let relay = &ways.sources[1];
    relay.gone.store(true, Ordering::Relaxed);
    assert_eq!(through_the_relay(&ways, 600 * MIB).await, 0);
    assert_eq!(ways.ways.usual(), 0);
    // It is asked now and then, and takes over again.
    relay.gone.store(false, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_mins(6)).await;
    assert_eq!(ways.ways.usual(), 1);
    assert_eq!(through_the_relay(&ways, 600 * MIB).await, 100);

    // Also when that happens in the middle of a file.
    relay.gone.store(true, Ordering::Relaxed);
    let back = async {
        tokio::time::sleep(Duration::from_secs(10)).await;
        relay.gone.store(false, Ordering::Relaxed);
    };
    let (part, ()) = tokio::join!(through_the_relay(&ways, 6000 * MIB), back);
    assert!((50..100).contains(&part), "{part}%");
}

#[tokio::test(start_paused = true)]
async fn of_several_preferred_ways_the_fastest_is_used() {
    // Two addresses, each over TCP and over UDP. The second is preferred.
    let ways = Routes {
        ways: Arc::new(Ways::new([1, 1, 0, 0])),
        sources: [9, 9, 1, 3].map(|n| Way::new(move |_| n * MIB)).into(),
    };
    let file = Whole::new(2000 * MIB);
    run(&ways, &file, &mut Lanes::default()).await.unwrap();
    assert_eq!(ways.ways.fastest(), Some(3));
    assert_eq!(
        (ways.sources[0].carried(), ways.sources[1].carried()),
        (0, 0)
    );
    // With neither of them, the others are compared as always.
    for n in [2, 3] {
        ways.sources[n].gone.store(true, Ordering::Relaxed);
    }
    let file = Whole::new(2000 * MIB);
    run(&ways, &file, &mut Lanes::default()).await.unwrap();
    assert!(ways.sources[0].carried() > 1000 * MIB);
}

#[tokio::test(start_paused = true)]
async fn each_rank_is_for_when_those_before_it_fail() {
    let ways = Routes {
        ways: Arc::new(Ways::new([u32::MAX, 2, 1])),
        sources: [9, 3, 1].map(|n| Way::new(move |_| n * MIB)).into(),
    };
    for (used, n) in [(2, 0), (1, 1), (0, 2)] {
        assert_eq!(ways.ways.usual(), used);
        let before = ways.sources[used].carried();
        let file = Whole::new(600 * MIB);
        run(&ways, &file, &mut Lanes::default()).await.unwrap();
        assert!(ways.sources[used].carried() - before >= 600 * MIB, "{n}");
        ways.sources[used].gone.store(true, Ordering::Relaxed);
        let file = Whole::new(MIB);
        let _ = run(&ways, &file, &mut Lanes::default()).await;
    }
    // The second is back before the first.
    ways.sources[1].gone.store(false, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_mins(6)).await;
    let file = Whole::new(MIB);
    run(&ways, &file, &mut Lanes::default()).await.unwrap();
    assert_eq!(ways.ways.usual(), 1);
}

/// Whether there is such a file says only who is the server for sure.
#[tokio::test(start_paused = true)]
async fn who_is_believed_that_there_is_no_file() {
    let way = |ignorant: bool| Way {
        ignorant: Arc::new(AtomicBool::new(ignorant)),
        ..Way::new(|_| MIB)
    };
    let one = async |ways: &Routes<Way>| {
        let file = Whole::new(MIB);
        run(ways, &file, &mut Lanes::default()).await
    };
    let set = |what: &AtomicBool| what.store(true, Ordering::Relaxed);
    let (no_file, no_route) = (
        Err(Stopped::End("no such file")),
        Err(Stopped::Lost(Text::raw("no route"))),
    );
    // All say so.
    assert_eq!(one(&two(way(true), way(true))).await, no_file);
    // Any of them may be a relay that knows nothing.
    for ways in [two(way(true), way(false)), two(way(false), way(true))] {
        assert_eq!(one(&ways).await, Ok(()));
        for w in &ways.sources {
            set(&w.gone);
        }
        assert_eq!(one(&ways).await, no_route);
    }
    // One that brought something before is believed, whatever the other one does.
    for other in ["gone", "mute"] {
        let ways = two(way(false), way(false));
        assert_eq!(one(&ways).await, Ok(()));
        set(&ways.sources[0].ignorant);
        set(if other == "gone" {
            &ways.sources[1].gone
        } else {
            &ways.sources[1].mute
        });
        let start = Instant::now();
        assert_eq!(one(&ways).await, no_file, "{other}");
        assert!(start.elapsed() < Duration::from_secs(5));
    }
    // Unless the other one brings it.
    let ways = two(way(false), way(false));
    assert_eq!(one(&ways).await, Ok(()));
    set(&ways.sources[0].ignorant);
    assert_eq!(one(&ways).await, Ok(()));
    assert_eq!(ways.ways.usual(), 1);
}
