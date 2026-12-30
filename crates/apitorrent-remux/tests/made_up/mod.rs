//! A film made up for tests.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    reason = "the numbers are small"
)]

use std::pin::pin;
use std::task::{Context, Poll, Waker};

use apitorrent_remux::Source;
use bytes::Bytes;

/// It gives fewer bytes than asked for, as a connection does.
#[derive(Clone)]
pub struct Film(pub Bytes);

impl Source for Film {
    type Error = std::convert::Infallible;

    fn length(&self) -> u64 {
        self.0.len() as u64
    }

    fn read(
        &mut self,
        from: u64,
        len: usize,
    ) -> impl Future<Output = Result<Bytes, Self::Error>> + Send {
        let from = usize::try_from(from).unwrap().min(self.0.len());
        let len = len.min(70_001).min(self.0.len() - from);
        std::future::ready(Ok(self.0.slice(from..from + len)))
    }
}

pub fn now<T>(f: impl Future<Output = T>) -> T {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(t) => t,
        Poll::Pending => unreachable!("it is all here"),
    }
}

fn size(n: usize) -> [u8; 8] {
    (n as u64 | 1 << 56).to_be_bytes()
}

/// An element: its id, and its content.
fn el(id: u32, content: &[u8]) -> Vec<u8> {
    let id = id.to_be_bytes();
    let from = id.iter().position(|b| *b != 0).unwrap();
    [&id[from..], &size(content.len()), content].concat()
}

fn num(id: u32, n: u64) -> Vec<u8> {
    el(id, &n.to_be_bytes())
}

/// A frame that nobody mistakes for another.
fn frame(track: u8, n: usize, len: usize) -> Vec<u8> {
    let mut all = vec![track, 0xAB];
    all.extend(n.to_be_bytes());
    all.resize(len.max(all.len()), u8::try_from(n % 251).unwrap());
    all
}

fn block(track: u8, time: i16, flags: u8, data: &[u8]) -> Vec<u8> {
    let [high, low] = time.to_be_bytes();
    let head = [0x80 | track, high, low, flags];
    el(0xA3, &[&head[..], data].concat())
}

const AVCC: &[u8] = &[1, 0x64, 0, 0x28, 0xFF, 0xE0, 0];

#[derive(Clone, Copy, PartialEq)]
pub enum Index {
    /// It names clusters and blocks.
    Blocks,
    Clusters,
    /// It names blocks where they aren't.
    Wrong,
    None,
}

#[derive(Debug, Default, PartialEq)]
pub struct Expected {
    /// In milliseconds, and in the order in which they are in the film.
    pub video: Vec<(i64, bool, Vec<u8>)>,
    pub sound: Vec<Vec<u8>>,
}

/// 24 pictures a second, with a key frame each two seconds that isn't at the start of a cluster, and
/// three pictures between others that are shown before the one ahead of them. The sound has several
/// frames in a block, whose first bytes aren't there.
pub fn film(seconds: usize, len: usize, index: Index) -> (Film, Expected) {
    let mut expected = Expected::default();
    let mut clusters: Vec<u8> = Vec::new();
    let mut cues: Vec<u8> = Vec::new();
    let info = el(
        0x1549_A966,
        &[
            num(0x2A_D7B1, 1_000_000),
            el(0x4489, &(seconds as f64 * 1000.0).to_be_bytes()),
        ]
        .concat(),
    );
    let video = [
        num(0xD7, 1),
        num(0x83, 1),
        el(0x86, b"V_MPEG4/ISO/AVC"),
        el(0x63A2, AVCC),
        num(0x23_E383, 41_708_333),
        el(0xE0, &[num(0xB0, 1920), num(0xBA, 1080)].concat()),
    ]
    .concat();
    let stripped = el(0x5034, &[num(0x4254, 3), el(0x4255, b"\x21\x10")].concat());
    let sound = [
        num(0xD7, 2),
        num(0x83, 2),
        el(0x86, b"A_AAC"),
        el(0x63A2, &[0x11, 0x90]),
        el(0x22_B59C, b"ger"),
        el(0xE1, &num(0x9F, 2)),
        el(0x6D80, &el(0x6240, &stripped)),
    ]
    .concat();
    // Subtitles that aren't text.
    let pictures = [num(0xD7, 3), num(0x83, 17), el(0x86, b"S_HDMV/PGS")].concat();
    let tracks = [el(0xAE, &video), el(0xAE, &sound), el(0xAE, &pictures)].concat();
    let tracks = el(0x1654_AE6B, &tracks);

    // The place of the index is only known at the end, but how long that number is isn't.
    let seek = |place: usize| {
        let one = [
            el(0x53AB, &[0x1C, 0x53, 0xBB, 0x6B]),
            num(0x53AC, place as u64),
        ]
        .concat();
        el(0x114D_9B74, &el(0x4DBB, &one))
    };
    let before = seek(0).len() + info.len() + tracks.len();

    let ms = |n: usize| (n as f64 * 1001.0 / 24.0).round() as i64;
    let pictures = seconds * 24;
    let mut open: Vec<u8> = Vec::new();
    let (mut start, mut heard, mut begun) = (0, 0, 0);
    let close = |open: &mut Vec<u8>, clusters: &mut Vec<u8>| {
        if !open.is_empty() {
            clusters.extend(el(0x1F43_B675, open));
            open.clear();
        }
    };
    // The order in which they are decoded: every fourth, and then the ones before it.
    let order = (0..pictures).map(|i| match (i % 48, i % 4) {
        (0, _) => i,
        // The last of a group of 48 aren't followed by another.
        (45.., _) => i,
        (_, 1) => i + 3,
        (_, _) => i - 1,
    });
    for (i, n) in order.enumerate() {
        // A cluster begins ten pictures before each second key frame.
        if i % 24 == 14 || i == 0 {
            close(&mut open, &mut clusters);
            start = ms(n).max(1) - 1;
            open.extend(num(0xE7, start.unsigned_abs()));
            begun = clusters.len();
        }
        let key = i % 48 == 0;
        if key && index != Index::None {
            let mut place = open.len() as u64;
            if index == Index::Wrong {
                place += 5;
            }
            let mut at = [num(0xF7, 1), num(0xF1, (before + begun) as u64)].concat();
            if index != Index::Clusters {
                at.extend(num(0xF0, place));
            }
            cues.extend(el(
                0xBB,
                &[num(0xB3, ms(n).unsigned_abs()), el(0xB7, &at)].concat(),
            ));
        }
        let data = frame(1, n, if key { len * 4 } else { len });
        let time = i16::try_from(ms(n) - start).unwrap();
        if i % 5 == 1 {
            // Another way to write it.
            let head = [0x81, time.to_be_bytes()[0], time.to_be_bytes()[1], 0];
            let mut group = el(0xA1, &[&head[..], &data].concat());
            if !key {
                group.extend(num(0xFB, 1));
            }
            open.extend(el(0xA0, &group));
        } else {
            open.extend(block(1, time, if key { 0x80 } else { 0 }, &data));
        }
        expected.video.push((ms(n), key, data));

        // Sound for as long as the picture, in blocks of four.
        while heard * 1024 * 24 < (i + 1) * 48_000 {
            let time = (heard as f64 * 1024.0 / 48.0).round() as i64;
            let frames: Vec<Vec<u8>> = (heard..heard + 4).map(|n| frame(2, n, 40)).collect();
            let laced = [&[3][..], &frames.concat()].concat();
            open.extend(block(2, i16::try_from(time - start).unwrap(), 0x84, &laced));
            expected
                .sound
                .extend(frames.iter().map(|f| [b"\x21\x10", &f[..]].concat()));
            heard += 4;
        }
        if i % 30 == 0 {
            open.extend(block(3, 0, 0x80, &[7; 500]));
        }
    }
    close(&mut open, &mut clusters);
    let seek = seek(before + clusters.len());
    let cues = if index == Index::None {
        Vec::new()
    } else {
        el(0x1C53_BB6B, &cues)
    };
    let segment = [seek, info, tracks, clusters, cues].concat();
    let ebml = el(0x1A45_DFA3, &el(0x4282, b"matroska"));
    let all = [ebml, el(0x1853_8067, &segment)].concat();
    (Film(all.into()), expected)
}
