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
    /// The server allows this many.
    most: usize,
    open: Arc<AtomicUsize>,
    /// The most there were at once.
    peak: AtomicUsize,
    asked: Mutex<Vec<Range<u64>>>,
    carried: Arc<AtomicU64>,
    gone: Arc<AtomicBool>,
}

impl Way {
    fn new(each: impl Fn(usize) -> u64 + Send + Sync + 'static) -> Self {
        Self {
            each: Box::new(each),
            most: 100,
            open: Arc::default(),
            peak: AtomicUsize::new(0),
            asked: Mutex::default(),
            carried: Arc::default(),
            gone: Arc::default(),
        }
    }

    fn asked(&self) -> Vec<Range<u64>> {
        self.asked.lock().unwrap().clone()
    }
}

struct Coming {
    left: Range<u64>,
    each: u64,
    open: Arc<AtomicUsize>,
    carried: Arc<AtomicU64>,
    gone: Arc<AtomicBool>,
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
            open: self.open.clone(),
            carried: self.carried.clone(),
            gone: self.gone.clone(),
        })
    }
}

impl Part for Coming {
    async fn next(&mut self) -> Result<Option<Bytes>, Text> {
        if self.left.is_empty() {
            return Ok(None);
        }
        let n = PIECE.min(self.left.end - self.left.start);
        tokio::time::sleep(Duration::from_micros(n * 1_000_000 / self.each)).await;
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
