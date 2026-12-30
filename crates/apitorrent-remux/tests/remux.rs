//! A film made up here, and its MP4 read back: the same frames, at the same times, wherever one
//! starts to read.
#![expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    reason = "the numbers are small"
)]

mod made_up;

use std::collections::BTreeMap;
use std::sync::Arc;

use apitorrent_remux::{Error, Plan, Reader, Source, Unfit};
use bytes::Bytes;

use made_up::{Film, Index, film, now};

fn read(plan: &Arc<Plan>, film: &Film, from: u64, len: usize, at_once: usize) -> Vec<u8> {
    let mut reader = Reader::new(plan.clone(), film.clone());
    let mut all = Vec::new();
    while all.len() < len {
        let more = now(reader.read(from + all.len() as u64, at_once.min(len - all.len())));
        let more = more.unwrap();
        if more.is_empty() {
            break;
        }
        all.extend(more);
    }
    all
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

/// The boxes in another, each with its name, its place, and its content.
fn boxes(b: &[u8]) -> Vec<(&str, usize, &[u8])> {
    let mut at = 0;
    let mut all = Vec::new();
    while at < b.len() {
        let size = u32_at(b, at) as usize;
        let name = std::str::from_utf8(&b[at + 4..at + 8]).unwrap();
        all.push((name, at, &b[at + 8..at + size]));
        at += size;
    }
    assert_eq!(at, b.len());
    all
}

fn inside<'a>(b: &'a [u8], name: &str) -> &'a [u8] {
    let all = boxes(b);
    all.iter().find(|(n, ..)| *n == name).unwrap().2
}

/// When it is decoded, when it is shown, whether it is a key frame, and what is in it.
type Sample = (u64, i64, bool, Vec<u8>);

/// All samples of each track, as a player finds them.
fn samples(mp4: &[u8]) -> BTreeMap<u32, Vec<Sample>> {
    let mut found: BTreeMap<u32, Vec<Sample>> = BTreeMap::new();
    let mut before = 0;
    for (name, at, content) in boxes(mp4) {
        if name != "moof" {
            continue;
        }
        let number = u32_at(inside(content, "mfhd"), 4);
        assert!(number > before);
        before = number;
        for (_, _, traf) in boxes(content).into_iter().filter(|b| b.0 == "traf") {
            let track = u32_at(inside(traf, "tfhd"), 4);
            let mut time = u64_at(inside(traf, "tfdt"), 4);
            for (_, _, trun) in boxes(traf).into_iter().filter(|b| b.0 == "trun") {
                let video = trun[2] == 0xF;
                let mut data = at + u32_at(trun, 8) as usize;
                let entry = if video { 16 } else { 8 };
                assert_eq!(trun.len() - 12, u32_at(trun, 4) as usize * entry);
                for e in trun[12..].chunks(entry) {
                    let len = u32_at(e, 4) as usize;
                    let (key, later) = if video {
                        (u32_at(e, 8) == 0x0200_0000, u32_at(e, 12).cast_signed())
                    } else {
                        (true, 0)
                    };
                    let shown = time.cast_signed() + i64::from(later);
                    let sample = (time, shown, key, mp4[data..data + len].to_vec());
                    found.entry(track).or_default().push(sample);
                    data += len;
                    time += u64::from(u32_at(e, 0));
                }
            }
        }
    }
    found
}

fn check(seconds: usize, len: usize, index: Index, parts: usize) {
    let (mut film, expected) = film(seconds, len, index);
    let plan = Arc::new(now(Plan::new(&mut film)).unwrap());
    let all = read(&plan, &film, 0, usize::MAX, 1 << 20);
    assert_eq!(all.len() as u64, plan.length());
    // Not much more than the film.
    assert!(all.len() < film.0.len() + film.0.len() / 10 + 100_000 * seconds);

    let found = samples(&all);
    let (video, sound) = (&found[&1], &found[&2]);
    assert_eq!(video.len(), expected.video.len());
    for (i, ((decoded, shown, key, data), (ms, was_key, was))) in
        video.iter().zip(&expected.video).enumerate()
    {
        assert!(data == was && key == was_key, "picture {i}");
        // Exactly when it was meant to be, four frames later.
        let n = (*ms as f64 * 24.0 / 1001.0).round() as i64;
        assert_eq!(*shown, (n + 4) * 1001, "picture {i}");
        assert!(*shown >= decoded.cast_signed(), "picture {i}");
        assert!(i == 0 || video[i - 1].0 < *decoded, "picture {i}");
    }
    assert_eq!(sound.len(), expected.sound.len());
    for (i, ((_, heard, _, data), was)) in sound.iter().zip(&expected.sound).enumerate() {
        assert!(data == was, "sound {i}");
        let ideal = i as i64 * 1024 + 4 * 1001 * 2;
        // Up to a millisecond off, where a slot starts.
        assert!(
            (heard - ideal).abs() <= 49,
            "sound {i}: {heard}, not {ideal}"
        );
    }

    // The two tables of where one can start are right.
    let sidx = boxes(&all).into_iter().find(|b| b.0 == "sidx").unwrap();
    let mut at = sidx.1 + 8 + sidx.2.len();
    let entries = sidx.2[32..].chunks(12);
    let starts: Vec<u64> = entries
        .map(|e| {
            let here = at as u64;
            assert_eq!(&all[at + 4..at + 8], b"moof");
            at += u32_at(e, 0) as usize;
            here
        })
        .collect();
    assert_eq!(&all[at + 4..at + 8], b"mfra");
    assert_eq!(u32_at(&all, all.len() - 4) as usize, all.len() - at);
    let tfra = inside(inside(&all[at..], "mfra"), "tfra");
    let named: Vec<u64> = tfra[16..].chunks(19).map(|e| u64_at(e, 8)).collect();
    assert_eq!(starts, named);
    let fragments: Vec<&[u8]> = boxes(&all)
        .iter()
        .filter(|b| b.0 == "moof")
        .map(|b| b.2)
        .collect();
    assert_eq!(fragments.len() > starts.len(), len > 1_000_000);
    for (f, number) in fragments.iter().zip(1..) {
        // Some players want them without gaps.
        assert_eq!(u32_at(inside(f, "mfhd"), 4), number);
        // One or two seconds, with the sound of each half next to its video.
        let mut places: Vec<(u32, usize)> = Vec::new();
        for (track, traf) in boxes(f).into_iter().filter(|b| b.0 == "traf").enumerate() {
            let runs = boxes(traf.2).into_iter().filter(|b| b.0 == "trun");
            places.extend(runs.map(|r| (u32_at(r.2, 8), track)));
        }
        places.sort_unstable();
        assert!(places.len() >= 6 || len > 1_000_000, "{places:?}");
        let next_to_each_other = places.windows(2).all(|p| p[0].1 != p[1].1);
        assert!(next_to_each_other || len > 1_000_000, "{places:?}");
    }
    assert_eq!(starts.len(), seconds.div_ceil(2));

    // Any part is the same as when all of it is read.
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |most: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % most as u64).unwrap()
    };
    for _ in 0..parts {
        let from = next(all.len());
        let len = 1 + next(300_000);
        let part = read(&plan, &film, from as u64, len, 1 + next(100_000));
        assert!(
            part == all[from..all.len().min(from + len)],
            "{from}, {len}"
        );
    }
    let mut one = Reader::new(plan, film);
    for _ in 0..parts {
        let from = next(all.len());
        let part = now(one.read(from as u64, 5000)).unwrap();
        assert!(!part.is_empty() && all[from..].starts_with(&part), "{from}");
    }
}

#[test]
fn the_same_frames_at_the_same_times() {
    check(21, 9_000, Index::Blocks, 40);
}

#[test]
fn an_index_that_names_the_wrong_blocks() {
    check(9, 2_000, Index::Wrong, 40);
}

#[test]
fn a_slot_that_is_too_large_for_one_fragment() {
    check(3, 1_100_000, Index::Blocks, 3);
}

#[test]
fn an_index_that_names_no_blocks() {
    let (mut film, expected) = film(12, 3_000, Index::Clusters);
    let plan = Arc::new(now(Plan::new(&mut film)).unwrap());
    let found = samples(&read(&plan, &film, 0, usize::MAX, 1 << 20));
    let same = |(found, was): (&Sample, &(i64, bool, Vec<u8>))| found.3 == was.2;
    assert_eq!(found[&1].len(), expected.video.len());
    assert!(found[&1].iter().zip(&expected.video).all(same));
    assert_eq!(found[&2].len(), expected.sound.len());
}

#[test]
fn what_cannot_be_one() {
    let why = |film: &mut Film| match now(Plan::new(film)) {
        Err(Error::Unfit(why)) => why,
        other => panic!("{other:?}"),
    };
    assert_eq!(why(&mut Film(Bytes::new())), Unfit::NotMatroska);
    assert_eq!(
        why(&mut Film(Bytes::from_static(b"RIFF    AVI LIST"))),
        Unfit::NotMatroska
    );
    let (mut without, _) = film(4, 100, Index::None);
    assert_eq!(why(&mut without), Unfit::NoIndex);
    let (good, _) = film(4, 100, Index::Blocks);
    let renamed = |from: &[u8], to: &[u8]| {
        let mut b = good.0.to_vec();
        let at = b.windows(from.len()).position(|w| w == from).unwrap();
        b[at..at + to.len()].copy_from_slice(to);
        Film(b.into())
    };
    assert_eq!(
        why(&mut renamed(b"V_MPEG4/ISO/AVC", b"V_REAL/RV40\0\0\0\0")),
        Unfit::Video
    );
    assert_eq!(why(&mut renamed(b"A_AAC", b"A_XYZ")), Unfit::Sound);
}

#[test]
fn a_damaged_film_ends_and_never_panics() {
    let (good, _) = film(6, 300, Index::Blocks);
    let mut x = 88_172_645_463_325_252_u64;
    for _ in 0..3000 {
        let mut b = good.0.to_vec();
        for _ in 0..3 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let at = usize::try_from(x % b.len() as u64).unwrap();
            // Mostly at the start, where all the numbers are.
            let at = if x & 1 << 40 == 0 { at } else { at % 700 };
            b[at] = x.to_be_bytes()[0];
        }
        let mut film = Film(b.into());
        let Ok(plan) = now(Plan::new(&mut film)) else {
            continue;
        };
        // It can say that it is far longer than it is.
        let length = plan.length();
        let mut reader = Reader::new(Arc::new(plan), film);
        let mut at = 0;
        while at < length.min(4 << 20) {
            match now(reader.read(at, 1 << 20)) {
                Ok(b) if !b.is_empty() => at += b.len() as u64,
                Ok(_) => panic!("it ends early"),
                Err(_) => break,
            }
        }
    }
}

/// The film's place that was read last, and how often another than the next was.
struct Followed(Film, u64, u32);

impl Source for Followed {
    type Error = std::convert::Infallible;

    fn length(&self) -> u64 {
        self.0.length()
    }

    async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, Self::Error> {
        self.2 += u32::from(from != self.1);
        let bytes = self.0.read(from, len).await?;
        self.1 = from + bytes.len() as u64;
        Ok(bytes)
    }
}

/// Each jump is another request to a server.
#[test]
fn from_front_to_back_without_jumps() {
    let (mut film, _) = film(21, 9_000, Index::Blocks);
    let plan = Arc::new(now(Plan::new(&mut film)).unwrap());
    let mut jumps = 0;
    let mut reader = Reader::new(plan, Followed(film, 0, 0));
    let mut at = 0;
    while at < reader.length() {
        at += now(reader.read(at, 1 << 20)).unwrap().len() as u64;
        jumps = reader.source().2;
    }
    // To the first frame, and past what the index has there.
    assert!(jumps <= 2, "{jumps}");
}
