//! What a Matroska file says about itself: its tracks, its index, and where they are.

use bytes::Bytes;

use crate::ebml::{Elements, float, text, unsigned};

pub(crate) mod id {
    pub const EBML: u32 = 0x1A45_DFA3;
    pub const SEGMENT: u32 = 0x1853_8067;
    pub const SEEK_HEAD: u32 = 0x114D_9B74;
    pub const INFO: u32 = 0x1549_A966;
    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const CUES: u32 = 0x1C53_BB6B;
    pub const CLUSTER: u32 = 0x1F43_B675;
    pub const TAGS: u32 = 0x1254_C367;
    pub const ATTACHMENTS: u32 = 0x1941_A469;
    pub const CHAPTERS: u32 = 0x1043_A770;
    pub const CLUSTER_TIME: u32 = 0xE7;
    pub const SIMPLE_BLOCK: u32 = 0xA3;
    pub const BLOCK_GROUP: u32 = 0xA0;
    pub const BLOCK: u32 = 0xA1;
    pub const REFERENCE: u32 = 0xFB;

    /// Whether it is directly in the segment, so that a cluster ends there.
    pub fn is_top(id: u32) -> bool {
        matches!(
            id,
            SEEK_HEAD | INFO | TRACKS | CUES | CLUSTER | TAGS | ATTACHMENTS | CHAPTERS
        )
    }
}

fn find(all: &[u8], wanted: u32) -> Option<&[u8]> {
    let mut all = Elements(all);
    all.find(|(id, _)| *id == wanted).map(|(_, b)| b)
}

fn number(all: &[u8], wanted: u32) -> Option<u64> {
    find(all, wanted).and_then(unsigned)
}

fn small<T: TryFrom<u64>>(all: &[u8], wanted: u32) -> Option<T> {
    number(all, wanted).and_then(|n| n.try_into().ok())
}

/// Where the segment's parts are: their id, and their place in it.
pub(crate) fn seek_head(content: &[u8]) -> Vec<(u32, u64)> {
    let seeks = Elements(content).filter(|(id, _)| *id == 0x4DBB);
    seeks
        .filter_map(|(_, seek)| {
            let id = unsigned(find(seek, 0x53AB)?)?;
            Some((id.try_into().ok()?, number(seek, 0x53AC)?))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Info {
    /// Nanoseconds in a tick.
    pub scale: u64,
    /// In ticks.
    pub duration: Option<f64>,
}

pub(crate) fn info(content: &[u8]) -> Info {
    Info {
        scale: number(content, 0x2A_D7B1)
            .filter(|n| (1..=1_000_000_000).contains(n))
            .unwrap_or(1_000_000),
        duration: find(content, 0x4489).and_then(float).filter(|d| *d > 0.0),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    Video(Video),
    Audio(Audio),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Video {
    pub width: u16,
    pub height: u16,
    /// Its shape as shown, in any unit.
    pub display: Option<(u32, u32)>,
    pub colour: Option<Colour>,
    /// Dolby Vision's configuration.
    pub dolby_vision: Option<Bytes>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Colour {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full_range: bool,
    pub mastering: Option<Mastering>,
    /// The brightest pixel, and the brightest picture on average.
    pub light: Option<(u16, u16)>,
}

/// The screen a film was mastered on: red, green, blue, and white, then its brightness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mastering {
    pub points: [f64; 8],
    pub brightest: f64,
    pub darkest: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Audio {
    pub channels: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Track {
    pub number: u64,
    pub kind: Kind,
    pub codec: String,
    pub private: Bytes,
    pub default: bool,
    /// Nanoseconds each frame lasts.
    pub frame: Option<u64>,
    pub language: String,
    pub name: String,
    /// What every frame starts with, and isn't written in front of each.
    pub prefix: Bytes,
}

/// The tracks with video or sound that can be read.
pub(crate) fn tracks(content: &[u8]) -> Vec<Track> {
    let all = Elements(content).filter(|(id, _)| *id == 0xAE);
    all.filter_map(|(_, t)| track(t)).collect()
}

/// How many tracks are sound, of any kind.
pub(crate) fn sounds(content: &[u8]) -> usize {
    let all = Elements(content).filter(|(id, _)| *id == 0xAE);
    all.filter(|(_, t)| number(t, 0x83) == Some(2)).count()
}

fn track(t: &[u8]) -> Option<Track> {
    if number(t, 0xB9) == Some(0) {
        return None;
    }
    let kind = match number(t, 0x83)? {
        1 => Kind::Video(video(t)?),
        2 => {
            let a = find(t, 0xE1).unwrap_or_default();
            let channels = small(a, 0x9F).filter(|n| *n > 0).unwrap_or(1);
            Kind::Audio(Audio { channels })
        }
        _ => return None,
    };
    Some(Track {
        number: number(t, 0xD7)?,
        kind,
        codec: text(find(t, 0x86)?),
        private: Bytes::copy_from_slice(find(t, 0x63A2).unwrap_or_default()),
        default: number(t, 0x88) != Some(0),
        frame: number(t, 0x23_E383).filter(|n| *n > 0),
        language: find(t, 0x22_B59C).map_or_else(|| "eng".to_owned(), text),
        name: find(t, 0x536E).map(text).unwrap_or_default(),
        prefix: prefix(find(t, 0x6D80).unwrap_or_default())?,
    })
}

/// What was taken off the start of each frame; `None` when they are packed in a way that can't be
/// passed on.
fn prefix(encodings: &[u8]) -> Option<Bytes> {
    let mut all = Elements(encodings).filter(|(id, _)| *id == 0x6240);
    let Some((_, one)) = all.next() else {
        return Some(Bytes::new());
    };
    let compression = find(one, 0x5034)?;
    let stripped = number(one, 0x5033).unwrap_or(0) == 0
        && number(one, 0x5032).unwrap_or(1) == 1
        && number(compression, 0x4254) == Some(3);
    let only = all.next().is_none();
    let bytes = find(compression, 0x4255).unwrap_or_default();
    (stripped && only && bytes.len() <= 256).then(|| Bytes::copy_from_slice(bytes))
}

fn video(t: &[u8]) -> Option<Video> {
    let v = find(t, 0xE0)?;
    let mut mappings = Elements(t).filter(|(id, _)| *id == 0x41E4);
    let dolby_vision = mappings.find_map(|(_, m)| {
        // `dvcC`, `dvvC`
        let is = matches!(number(m, 0x41E7), Some(0x6476_6343 | 0x6476_7643));
        find(m, 0x41ED).filter(|c| is && (5..=64).contains(&c.len()))
    });
    let display = (small(v, 0x54B0), small(v, 0x54BA));
    Some(Video {
        width: small(v, 0xB0).filter(|n| *n > 0)?,
        height: small(v, 0xBA).filter(|n| *n > 0)?,
        display: match display {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w, h)),
            _ => None,
        },
        colour: find(v, 0x55B0).map(colour),
        dolby_vision: dolby_vision.map(Bytes::copy_from_slice),
    })
}

fn colour(c: &[u8]) -> Colour {
    // 2 is "not said".
    let said = |id| small(c, id).unwrap_or(2);
    let mastering = find(c, 0x55D0).and_then(|m| {
        let mut points = [0.0; 8];
        for (id, p) in (0x55D1..).zip(&mut points) {
            *p = float(find(m, id)?)?;
        }
        Some(Mastering {
            points,
            brightest: float(find(m, 0x55D9)?)?,
            darkest: float(find(m, 0x55DA)?)?,
        })
    });
    Colour {
        primaries: said(0x55BB),
        transfer: said(0x55BA),
        matrix: said(0x55B1),
        full_range: number(c, 0x55B9) == Some(2),
        mastering,
        light: small(c, 0x55BC).map(|most| (most, small(c, 0x55BD).unwrap_or(0))),
    }
}

/// An entry of the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Cue {
    /// The place of its cluster in the segment.
    pub cluster: u64,
    /// The place of its block in the cluster's content.
    pub block: Option<u64>,
    /// In ticks.
    pub time: u64,
}

/// The index entries for one track.
pub(crate) fn cues(content: &[u8], track: u64) -> Vec<Cue> {
    let mut found = Vec::new();
    for (_, point) in Elements(content).filter(|(id, _)| *id == 0xBB) {
        let Some(time) = number(point, 0xB3) else {
            continue;
        };
        let mut places = Elements(point).filter(|(id, _)| *id == 0xB7);
        let place = places.find(|(_, p)| number(p, 0xF7) == Some(track));
        if let Some((_, p)) = place
            && let Some(cluster) = number(p, 0xF1)
        {
            found.push(Cue {
                cluster,
                block: number(p, 0xF0),
                time,
            });
        }
    }
    found
}

/// The frames in a block, and how it is described.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub track: u64,
    /// In ticks, from its cluster's time.
    pub time: i16,
    pub key: bool,
    pub frames: Vec<Bytes>,
}

/// Read the content of a block. Of one in a group, the group says whether it is a key frame.
pub(crate) fn block(content: &Bytes, in_group: Option<bool>) -> Option<Block> {
    let (track, n) = crate::ebml::number(content)?;
    let &[high, low, flags] = content.get(n..n + 3)? else {
        return None;
    };
    let rest = content.slice(n + 3..);
    Some(Block {
        track,
        time: i16::from_be_bytes([high, low]),
        key: in_group.unwrap_or(flags & 0x80 != 0),
        frames: frames(rest, flags >> 1 & 3)?,
    })
}

/// Take a block apart that has several frames ("lacing").
fn frames(mut b: Bytes, lacing: u8) -> Option<Vec<Bytes>> {
    if lacing == 0 {
        return Some(vec![b]);
    }
    let count = usize::from(*b.first()?) + 1;
    let mut at = 1;
    let mut sizes = Vec::with_capacity(count);
    match lacing {
        1 => {
            for _ in 1..count {
                let mut size = 0;
                loop {
                    let n = *b.get(at)?;
                    at += 1;
                    size += usize::from(n);
                    if n < 255 {
                        break;
                    }
                }
                sizes.push(size);
            }
        }
        3 => {
            let mut size = 0i64;
            for i in 1..count {
                let (n, len) = crate::ebml::number(b.get(at..)?)?;
                at += len;
                let n = i64::try_from(n).ok()?;
                // All but the first say how much larger they are than the one before.
                size = if i == 1 {
                    n
                } else {
                    size.checked_add(n - ((1 << (7 * len - 1)) - 1))?
                };
                sizes.push(usize::try_from(size).ok()?);
            }
        }
        _ => sizes = vec![(b.len() - 1) / count; count - 1],
    }
    let mut left = b.split_off(at.min(b.len()));
    let mut frames = Vec::with_capacity(count);
    for size in sizes {
        if size > left.len() {
            return None;
        }
        frames.push(left.split_to(size));
    }
    frames.push(left);
    Some(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_in_a_block() {
        let of = |b: &'static [u8]| {
            let b = block(&Bytes::from_static(b), None)?;
            Some((b.track, b.time, b.key, b.frames))
        };
        let frames = |all: &[&'static [u8]]| -> Vec<Bytes> {
            all.iter().map(|f| Bytes::from_static(f)).collect()
        };
        assert_eq!(
            of(b"\x81\xFF\xFE\x80abc"),
            Some((1, -2, true, frames(&[b"abc"])))
        );
        // Xiph's lacing, EBML's, and frames of one size.
        let three = Some((2, 1, false, frames(&[b"a", b"bcd", b"ef"])));
        assert_eq!(of(b"\x82\0\x01\x02\x02\x01\x03abcdef"), three);
        assert_eq!(of(b"\x82\0\x01\x06\x02\x81\xC1abcdef"), three);
        assert_eq!(
            of(b"\x82\0\x01\x04\x02abcdef"),
            Some((2, 1, false, frames(&[b"ab", b"cd", b"ef"])))
        );
        assert_eq!(of(b"\x82\0\x01\x02\x02\x09\x03abcdef"), None);
        assert_eq!(of(b"\x82\0"), None);
    }

    #[test]
    fn what_was_packed() {
        assert_eq!(prefix(&[]), Some(Bytes::new()));
        let stripped = b"\x62\x40\x8E\x50\x34\x8B\x42\x54\x81\x03\x42\x55\x82\x0B\x77\xEC\x80";
        assert_eq!(prefix(stripped), Some(Bytes::from_static(b"\x0B\x77")));
        // zlib
        assert_eq!(prefix(b"\x62\x40\x87\x50\x34\x84\x42\x54\x81\x00"), None);
    }
}
