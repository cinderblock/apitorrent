//! Where everything goes in the MP4 of a film.

use bytes::Bytes;

use crate::boxes::Out;
use crate::codecs::{Codec, aspect, codec, needs_a_frame};
use crate::matroska::{Cue, Info, Kind, Track, cues, id, info, seek_head, sounds, tracks};
use crate::stream::Stream;
use crate::{Error, Source, Unfit};

/// The largest that each part of a film's description can be.
const LARGEST_PART: usize = 32 << 20;
/// How far into the film the first frames of its sound are looked for.
const LOOK_FOR_SOUND: u64 = 32 << 20;
/// More tracks than any film has.
const MOST_TRACKS: usize = 24;
/// The most slots that `sidx` can count, and a few less.
const MOST_SLOTS: usize = 60_000;
/// A slot is one fragment, so that each starts with a key frame: some players start at any fragment.
/// Only one with more in it than this has several, or it would take too much memory.
pub(crate) const FRAGMENT: u64 = 48 << 20;
/// In a fragment, sound comes at least this often between the video, or a player would need to have
/// all of the fragment before it can play the two together:
pub(crate) const RUN_NS: u64 = SECOND / 2;
/// or after this many bytes.
pub(crate) const RUN_BYTES: u64 = 1 << 20;
/// By how many frames everything is later than in the film: that many can be decoded before they
/// are shown.
const AHEAD: u32 = 4;
/// How much the tables of a fragment take, besides those of its tracks,
const FRAGMENT_TABLES: u64 = 32;
/// what those of a track take, besides its runs of frames,
pub(crate) const TRACK_TABLES: u64 = 48;
/// what one of those takes, besides its frames,
pub(crate) const RUN_TABLE: u64 = 20;
/// and what each frame takes.
pub(crate) const VIDEO_ENTRY: u64 = 16;
pub(crate) const SOUND_ENTRY: u64 = 8;
/// How much sound can be on the wrong side of a slot's end, and frames whose times are off.
const SLACK_NS: u64 = 3 * SECOND;
/// The same at the film's end, which can be later than it says.
const END_SLACK_NS: u64 = 30 * SECOND;
const SECOND: u64 = 1_000_000_000;
/// Ticks per second of the MP4 as a whole.
const MOVIE_RATE: u32 = 1000;

/// A track, as it is in the MP4.
#[derive(Debug)]
pub(crate) struct Lane {
    pub track: Track,
    pub codec: Codec,
    /// Nanoseconds by which everything is later than in the film.
    ahead: u64,
    /// Nanoseconds in the film's ticks.
    scale: u64,
}

impl Lane {
    pub fn is_video(&self) -> bool {
        matches!(self.track.kind, Kind::Video(_))
    }

    fn units(&self, ns: i128) -> i64 {
        let half = i128::from(SECOND / 2);
        let units = (ns * i128::from(self.codec.rate) + half).div_euclid(SECOND.into());
        // Far less than what overflows when a few are added.
        i64::try_from(units.max(0)).map_or(i64::MAX / 4, |n| n.min(i64::MAX / 4))
    }

    /// A time in the film's ticks, in this track's. Those of video are when it was meant to be
    /// shown, if the film says how long a frame is: Matroska's are rounded.
    pub fn time(&self, ticks: i64) -> i64 {
        let units = self.units(i128::from(ticks) * i128::from(self.scale));
        if !self.is_video() || self.track.frame.is_none() {
            return units;
        }
        let frame = i64::from(self.codec.frame);
        let exact = (units + frame / 2) / frame * frame;
        let off = self.rounding();
        if off < frame / 4 && exact.abs_diff(units) <= off.unsigned_abs() {
            exact
        } else {
            units
        }
    }

    /// By how much a time can be off, because the film's ticks are longer.
    pub fn rounding(&self) -> i64 {
        self.units(self.scale.into()) + 1
    }

    /// By how much everything is later.
    pub fn ahead(&self) -> i64 {
        self.units(self.ahead.into())
    }
}

/// Where a slot starts in the film.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cut {
    /// Where its cluster is in the file.
    pub cluster: u64,
    /// Where its first block is in the cluster. Without one, the slot starts with the cluster.
    pub block: Option<u64>,
    /// In ticks.
    pub time: u64,
}

#[derive(Debug)]
pub(crate) struct Slot {
    /// Where it is in the MP4.
    pub at: u64,
    pub len: u64,
    pub cut: Cut,
    /// The number of its first fragment. They count up without gaps, except behind a slot that has
    /// room for more fragments than it has.
    pub number: u32,
}

/// How a film becomes an MP4. The same film always becomes the same one.
#[derive(Debug)]
pub struct Plan {
    /// The video first.
    pub(crate) lanes: Vec<Lane>,
    pub(crate) head: Bytes,
    pub(crate) slots: Vec<Slot>,
    pub(crate) tail: Bytes,
    /// Where the film's frames end in its file.
    pub(crate) end: u64,
    source: u64,
}

/// What is found by looking at the start of the film, and where that leads.
struct Parts {
    info: Info,
    tracks: Bytes,
    cues: Bytes,
    /// Where the places in the index are counted from.
    base: u64,
    first_cluster: u64,
    /// Where the frames end at the latest.
    end: u64,
    /// Where the other parts are.
    places: Vec<u64>,
}

impl Parts {
    async fn read<S: Source>(source: &mut S) -> Result<Self, Error<S::Error>> {
        let length = source.length();
        let mut s = Stream::new(0, length);
        let start = match s.head(source).await {
            Err(Error::Unfit(_)) => None,
            start => start?.filter(|h| h.id == id::EBML),
        };
        s.pass(start.ok_or(Unfit::NotMatroska)?)?;
        let segment = s.head(source).await?;
        let segment = segment.filter(|h| h.id == id::SEGMENT);
        let segment = segment.ok_or(Unfit::NotMatroska)?;
        s.enter(segment);
        let base = s.at();
        let end = segment.size.map_or(length, |n| n.saturating_add(base));
        let end = end.min(length);

        let mut found: Vec<(u32, Bytes)> = Vec::new();
        let mut elsewhere: Vec<(u32, u64)> = Vec::new();
        let mut places = Vec::new();
        let mut first_cluster = None;
        while let Some(head) = s.head(source).await? {
            match head.id {
                id::CLUSTER => {
                    first_cluster = Some(s.at());
                    break;
                }
                id::INFO | id::TRACKS | id::CUES | id::SEEK_HEAD => {
                    let content = s.content(source, head, LARGEST_PART).await?;
                    let content = content.ok_or(Unfit::Broken)?;
                    if head.id == id::SEEK_HEAD {
                        elsewhere.extend(seek_head(&content));
                    }
                    found.push((head.id, content));
                }
                _ => s.pass(head)?,
            }
        }
        let first_cluster = first_cluster.ok_or(Unfit::NoIndex)?;

        // What isn't at the start. One list of places can name another.
        let mut next = 0;
        while let Some(&(what, place)) = elsewhere.get(next) {
            next += 1;
            let at = base.saturating_add(place);
            places.push(at);
            let known = found.iter().any(|(id, _)| *id == what) && what != id::SEEK_HEAD;
            let wanted = matches!(what, id::INFO | id::TRACKS | id::CUES | id::SEEK_HEAD);
            if known || !wanted || at < first_cluster || at >= end || next > 32 {
                continue;
            }
            let mut s = Stream::new(at, end);
            let Some(head) = s.head(source).await?.filter(|h| h.id == what) else {
                continue;
            };
            let content = s.content(source, head, LARGEST_PART).await?;
            let Some(content) = content else {
                continue;
            };
            if what == id::SEEK_HEAD {
                elsewhere.extend(seek_head(&content));
            }
            found.push((what, content));
        }
        let mut part = |id| {
            let i = found.iter().position(|(i, _)| *i == id)?;
            Some(found.swap_remove(i).1)
        };
        Ok(Self {
            info: info(&part(id::INFO).unwrap_or_default()),
            tracks: part(id::TRACKS).ok_or(Unfit::Broken)?,
            cues: part(id::CUES).ok_or(Unfit::NoIndex)?,
            base,
            first_cluster,
            end,
            places,
        })
    }
}

impl Plan {
    /// Look at a film: at its start, and at its index, which is mostly at the end.
    pub async fn new<S: Source>(source: &mut S) -> Result<Self, Error<S::Error>> {
        let parts = Parts::read(source).await?;
        let lanes = lanes(&parts, source).await?;
        let first = first_time(&parts, source).await?;
        let cues = cues(&parts.cues, lanes[0].track.number);
        let cuts = cuts(&parts, cues, first).ok_or(Unfit::NoIndex)?;
        let last = cuts.last().expect("there is one");
        // The index and what else is known to be behind the frames.
        let behind = parts.places.iter().filter(|p| **p > last.cluster);
        let end = behind.copied().fold(parts.end, u64::min);
        let plan = Self::lay_out(lanes, &cuts, &parts.info, end, source.length());
        Ok(plan.ok_or(Unfit::Broken)?)
    }

    /// How long the MP4 is.
    pub fn length(&self) -> u64 {
        self.slots.last().map_or(0, |s| s.at + s.len) + self.tail.len() as u64
    }

    /// How long the film was that this is for.
    pub fn source_length(&self) -> u64 {
        self.source
    }

    fn lay_out(lanes: Vec<Lane>, cuts: &[Cut], info: &Info, end: u64, source: u64) -> Option<Self> {
        let last = cuts.last()?.time;
        // Without a length it is as long as to the last entry of the index, and a little more.
        let usual = 10 * SECOND / info.scale + 1;
        let duration = whole(info.duration).unwrap_or(0).max(last + 1);
        let duration = if info.duration.is_some() {
            duration
        } else {
            last.checked_add(usual)?
        };
        let mut sizes = Vec::with_capacity(cuts.len());
        for (i, cut) in cuts.iter().enumerate() {
            let from = cut.cluster + cut.block.unwrap_or(0);
            let next = cuts.get(i + 1);
            let to = match next {
                // Its cluster's head is as long as twelve bytes.
                Some(n) => n.cluster + n.block.unwrap_or(0) + 12,
                None => end,
            };
            let time = next.map_or(duration, |n| n.time) - cut.time;
            let slack = if next.is_some() {
                SLACK_NS
            } else {
                END_SLACK_NS
            };
            let time = time.checked_mul(info.scale)?.checked_add(slack)?;
            sizes.push(room(&lanes, to.checked_sub(from)?, time)?);
        }
        let times: Vec<u64> = cuts.iter().map(|c| c.time).chain([duration]).collect();
        let head = head(&lanes, &sizes, &times, info.scale)?;
        let mut at = head.len() as u64;
        let mut number = 1;
        let slots: Vec<Slot> = cuts
            .iter()
            .zip(sizes)
            .map(|(cut, len)| {
                let slot = Slot {
                    at,
                    len,
                    cut: *cut,
                    number,
                };
                at += len;
                number += 1 + u32::try_from(len / FRAGMENT).expect("few");
                slot
            })
            .collect();
        let tail = tail(&lanes[0], &slots);
        Some(Self {
            lanes,
            head: head.into(),
            slots,
            tail: tail.into(),
            end,
            source,
        })
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a number out of range ends at the limit"
)]
fn whole(n: Option<f64>) -> Option<u64> {
    n.map(|n| n.ceil() as u64)
        .filter(|n| *n < u64::from(u32::MAX) * 1_000_000)
}

/// How much a slot needs at most, with this much of the film in it, that lasts `ns`.
fn room(lanes: &[Lane], bytes: u64, ns: u64) -> Option<u64> {
    let runs = bytes / RUN_BYTES + ns / RUN_NS + 2;
    let tracks = lanes.len() as u64;
    let mut tables = 64
        + (bytes / FRAGMENT + 2) * (FRAGMENT_TABLES + (TRACK_TABLES + RUN_TABLE) * tracks)
        + runs.checked_mul(RUN_TABLE * tracks)?;
    for l in lanes {
        let frames = u128::from(ns) * u128::from(l.codec.rate)
            / u128::from(SECOND)
            / u128::from(l.codec.least.max(1));
        let frames = u64::try_from(frames).ok()?.checked_mul(3)? / 2 + 64;
        let entry = if l.is_video() {
            VIDEO_ENTRY
        } else {
            SOUND_ENTRY
        };
        tables = frames
            .checked_mul(entry + l.track.prefix.len() as u64)?
            .checked_add(tables)?;
    }
    // What `sidx` has 31 bits for.
    bytes.checked_add(tables).filter(|n| *n < 1 << 31)
}

/// The tracks that can be in the MP4: the video, and then the sound, that of the default language
/// first.
async fn lanes<S: Source>(parts: &Parts, source: &mut S) -> Result<Vec<Lane>, Error<S::Error>> {
    let mut all = tracks(&parts.tracks);
    let video = all
        .iter()
        .position(|t| matches!(t.kind, Kind::Video(_)) && codec(t, None).is_some());
    let video = all.remove(video.ok_or(Unfit::Video)?);
    all.retain(|t| matches!(t.kind, Kind::Audio(_)));
    let usual = all.iter().find(|t| t.default).or(all.first());
    if let Some(language) = usual.map(|t| t.language.clone()) {
        all.sort_by_key(|t| (t.language != language, !t.default));
    }

    let mut first: Vec<Option<Bytes>> = vec![None; all.len()];
    let missing = |first: &[Option<Bytes>]| {
        let mut both = all.iter().zip(first);
        both.any(|(t, f)| f.is_none() && needs_a_frame(t))
    };
    let mut s = Stream::new(parts.first_cluster, parts.end);
    while missing(&first) && s.at() - parts.first_cluster < LOOK_FOR_SOUND {
        let Some(found) = s.next(source).await? else {
            break;
        };
        let i = all.iter().position(|t| t.number == found.block.track);
        if let Some(i) = i
            && first[i].is_none()
            && let Some(frame) = found.block.frames.first()
        {
            first[i] = Some([&all[i].prefix[..], frame].concat().into());
        }
    }

    let video_codec = codec(&video, None).ok_or(Unfit::Video)?;
    let ahead = u64::from(AHEAD * video_codec.frame) * SECOND / u64::from(video_codec.rate);
    let lane = |track, codec| Lane {
        track,
        codec,
        ahead,
        scale: parts.info.scale,
    };
    let mut lanes = vec![lane(video, video_codec)];
    for (t, first) in all.into_iter().zip(&first) {
        if let Some(c) = codec(&t, first.as_deref()) {
            lanes.push(lane(t, c));
        }
    }
    lanes.truncate(MOST_TRACKS);
    if lanes.len() == 1 && sounds(&parts.tracks) > 0 {
        return Err(Unfit::Sound.into());
    }
    Ok(lanes)
}

/// The time of the first block there is.
async fn first_time<S: Source>(parts: &Parts, source: &mut S) -> Result<u64, Error<S::Error>> {
    let mut s = Stream::new(parts.first_cluster, parts.end);
    let found = s.next(source).await?.ok_or(Unfit::NoIndex)?;
    Ok(found.time.max(0).unsigned_abs())
}

/// Where the slots start: at the start of the film, and at the entries of its index.
fn cuts(parts: &Parts, mut cues: Vec<Cue>, first: u64) -> Option<Vec<Cut>> {
    cues.sort_unstable();
    let mut all = Vec::with_capacity(cues.len() + 1);
    let mut cues = cues.into_iter().filter_map(|c| {
        let cluster = parts.base.checked_add(c.cluster)?;
        let start = cluster.checked_add(c.block.unwrap_or(0))?;
        let inside = cluster >= parts.first_cluster && start < parts.end;
        inside.then_some(Cut {
            cluster,
            block: c.block,
            time: c.time,
        })
    });
    let one = cues.next()?;
    let start = Cut {
        cluster: parts.first_cluster,
        block: None,
        time: first,
    };
    // Sound can come before the first picture.
    if one.cluster == start.cluster {
        all.push(Cut { block: None, ..one });
    } else {
        all.push(start);
        if one.time > first {
            all.push(one);
        }
    }
    // One a second is enough.
    let mut apart = SECOND / parts.info.scale;
    let cues: Vec<Cut> = cues.collect();
    loop {
        let begun = all.len();
        for c in &cues {
            let last = all.last()?;
            let later = c.time >= last.time.saturating_add(apart.max(1));
            let behind = c.cluster > last.cluster
                || (c.cluster == last.cluster && c.block.is_some() && c.block > last.block);
            if later && behind {
                all.push(*c);
            }
        }
        if all.len() <= MOST_SLOTS {
            return Some(all);
        }
        all.truncate(begun);
        apart = apart.checked_mul(2)?.max(1);
    }
}

/// What the MP4 starts with: what is in it, and where. `times` are those of the slots, and the end.
fn head(lanes: &[Lane], sizes: &[u64], times: &[u64], scale: u64) -> Option<Vec<u8>> {
    let video = lanes.first()?;
    let ns = u128::from(*times.last()?) * u128::from(scale) + u128::from(video.ahead);
    let duration = u64::try_from(ns * u128::from(MOVIE_RATE) / u128::from(SECOND)).ok()?;
    let mut o = Out::default();
    o.named(*b"ftyp", |o| {
        o.bytes(b"iso6\0\0\x02\0iso5iso6isommp41mp42");
    });
    o.named(*b"moov", |o| {
        o.full(*b"mvhd", 0, 0, |o| {
            o.zeros(8);
            o.u32(MOVIE_RATE);
            // There is nothing in it but fragments, whose length `mehd` says.
            o.u32(0);
            o.u32(0x1_0000);
            o.u16(0x100);
            o.zeros(10);
            o.upright();
            o.zeros(24);
            o.u32(u32::try_from(lanes.len() + 1).expect("few"));
        });
        for (i, lane) in (1..).zip(lanes) {
            // Players take the first sound that is on.
            o.named(*b"trak", |o| track(o, lane, i, i <= 2));
        }
        o.named(*b"mvex", |o| {
            o.full(*b"mehd", 1, 0, |o| o.u64(duration));
            for (i, _) in (1..).zip(lanes) {
                o.full(*b"trex", 0, 0, |o| {
                    o.u32(i);
                    o.u32(1);
                    o.zeros(12);
                });
            }
        });
    });
    let shown = |t: u64| {
        let t = video.time(i64::try_from(t).unwrap_or(i64::MAX));
        t.unsigned_abs()
    };
    o.full(*b"sidx", 1, 0, |o| {
        o.u32(1);
        o.u32(video.codec.rate);
        o.u64(shown(times[0]) + video.ahead().unsigned_abs());
        o.u64(0);
        o.u16(0);
        o.u16(u16::try_from(sizes.len()).expect("not more than MOST_SLOTS"));
        for (size, time) in sizes.iter().zip(times.windows(2)) {
            o.u32(u32::try_from(*size).expect("room() has seen to it"));
            let lasts = shown(time[1]).saturating_sub(shown(time[0]));
            o.u32(u32::try_from(lasts).unwrap_or(u32::MAX));
            // It starts with a key frame.
            o.u32(0x9000_0000);
        }
    });
    Some(o.0)
}

fn track(o: &mut Out, lane: &Lane, number: u32, on: bool) {
    let shape = match &lane.track.kind {
        Kind::Video(v) => {
            let (across, down) = aspect(v);
            let width = u64::from(v.width) * u64::from(across) / u64::from(down);
            Some((u16::try_from(width).unwrap_or(u16::MAX), v.height))
        }
        Kind::Audio(_) => None,
    };
    o.full(*b"tkhd", 0, if on { 3 } else { 2 }, |o| {
        o.zeros(8);
        o.u32(number);
        o.zeros(4);
        o.u32(0);
        o.zeros(8);
        o.u16(0);
        // Only one of the sounds is played.
        o.u16(u16::from(shape.is_none()));
        o.u16(if shape.is_none() { 0x100 } else { 0 });
        o.u16(0);
        o.upright();
        let (width, height) = shape.unwrap_or_default();
        o.u32(u32::from(width) << 16);
        o.u32(u32::from(height) << 16);
    });
    o.named(*b"mdia", |o| {
        o.full(*b"mdhd", 0, 0, |o| {
            o.zeros(8);
            o.u32(lane.codec.rate);
            o.u32(0);
            o.u16(language(&lane.track.language));
            o.u16(0);
        });
        o.full(*b"hdlr", 0, 0, |o| {
            o.zeros(4);
            o.bytes(if shape.is_some() { b"vide" } else { b"soun" });
            o.zeros(12);
            o.bytes(lane.track.name.as_bytes());
            o.u8(0);
        });
        o.named(*b"minf", |o| {
            if shape.is_some() {
                o.full(*b"vmhd", 0, 1, |o| o.zeros(8));
            } else {
                o.full(*b"smhd", 0, 0, |o| o.zeros(4));
            }
            o.named(*b"dinf", |o| {
                o.full(*b"dref", 0, 0, |o| {
                    o.u32(1);
                    // In this file.
                    o.full(*b"url ", 0, 1, |_| {});
                });
            });
            o.named(*b"stbl", |o| {
                o.full(*b"stsd", 0, 0, |o| {
                    o.u32(1);
                    o.bytes(&lane.codec.entry);
                });
                for name in [*b"stts", *b"stsc", *b"stco"] {
                    o.full(name, 0, 0, |o| o.u32(0));
                }
                o.full(*b"stsz", 0, 0, |o| o.zeros(8));
            });
        });
    });
}

/// The languages whose two codes differ: Matroska has the first, and MP4 the second.
const LANGUAGES: [(&str, &str); 20] = [
    ("alb", "sqi"),
    ("arm", "hye"),
    ("baq", "eus"),
    ("bur", "mya"),
    ("chi", "zho"),
    ("cze", "ces"),
    ("dut", "nld"),
    ("fre", "fra"),
    ("geo", "kat"),
    ("ger", "deu"),
    ("gre", "ell"),
    ("ice", "isl"),
    ("mac", "mkd"),
    ("mao", "mri"),
    ("may", "msa"),
    ("per", "fas"),
    ("rum", "ron"),
    ("slo", "slk"),
    ("tib", "bod"),
    ("wel", "cym"),
];

/// A language's code, five bits for each letter.
fn language(code: &str) -> u16 {
    let other = LANGUAGES.iter().find(|(a, _)| *a == code);
    let code = other.map_or(code, |(_, b)| b).as_bytes();
    let right = code.len() == 3 && code.iter().all(u8::is_ascii_lowercase);
    let code = if right { code } else { b"und" };
    code.iter()
        .fold(0, |all, c| all << 5 | u16::from(c - b'a' + 1))
}

/// What the MP4 ends with: where the slots start, for players that look there.
fn tail(video: &Lane, slots: &[Slot]) -> Vec<u8> {
    let mut o = Out::default();
    o.named(*b"mfra", |o| {
        o.full(*b"tfra", 1, 0, |o| {
            o.u32(1);
            o.u32(0);
            o.u32(u32::try_from(slots.len()).expect("not more than MOST_SLOTS"));
            for s in slots {
                let time = video.time(i64::try_from(s.cut.time).unwrap_or(i64::MAX));
                o.u64((time + video.ahead()).unsigned_abs());
                o.u64(s.at);
                o.bytes(&[1, 1, 1]);
            }
        });
        o.full(*b"mfro", 0, 0, |o| o.u32(0));
    });
    let size = u32::try_from(o.0.len()).expect("a table");
    let at = o.0.len() - 4;
    o.0[at..].copy_from_slice(&size.to_be_bytes());
    o.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        assert_eq!(language("eng"), 0x15C7);
        assert_eq!(language("ger"), language("deu"));
        assert_eq!(language("en-US"), language("und"));
    }
}
