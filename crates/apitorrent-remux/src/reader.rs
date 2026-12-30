//! Any part of the MP4, made from the part of the film it comes from.

use std::collections::VecDeque;
use std::sync::Arc;

use bytes::{Buf as _, Bytes};

use crate::boxes::Out;
use crate::codecs::samples;
use crate::plan::{
    Cut, FRAGMENT, Lane, Plan, RUN_BYTES, RUN_NS, RUN_TABLE, SOUND_ENTRY, Slot, TRACK_TABLES,
    VIDEO_ENTRY,
};
use crate::stream::{Found, Stream};
use crate::{Error, Source, Unfit};

/// A fragment ends here, whatever comes next.
const LARGEST_FRAGMENT: u64 = 64 << 20;
/// What empty space is sent in.
static NOTHING: [u8; 64 * 1024] = [0; 64 * 1024];

/// The flags of a frame that others need, and of one that needs others.
const KEY: u32 = 0x0200_0000;
const NOT_KEY: u32 = 0x0101_0000;

/// The MP4 of a film, for someone who reads it mostly from the front to the back.
pub struct Reader<S> {
    plan: Arc<Plan>,
    source: S,
    open: Option<Open>,
}

impl<S> std::fmt::Debug for Reader<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader").finish_non_exhaustive()
    }
}

impl<S: Source> Reader<S> {
    /// `source` has to be the film that `plan` was made for.
    pub fn new(plan: Arc<Plan>, source: S) -> Self {
        Self {
            plan,
            source,
            open: None,
        }
    }

    pub fn length(&self) -> u64 {
        self.plan.length()
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    /// Up to `len` bytes from `from` on: at least one, unless the MP4 ends there.
    pub async fn read(&mut self, from: u64, len: usize) -> Result<Bytes, Error<S::Error>> {
        let plan = &self.plan;
        if let Some(bytes) = part(&plan.head, from, len) {
            return Ok(bytes);
        }
        let i = plan.slots.partition_point(|s| s.at + s.len <= from);
        let Some(slot) = plan.slots.get(i) else {
            let tail = from - (plan.length() - plan.tail.len() as u64);
            return Ok(part(&plan.tail, tail, len).unwrap_or_default());
        };
        let place = from - slot.at;
        let mut open = match self.open.take() {
            Some(o) if o.slot == i && o.sent <= place => o,
            // Going on is without a jump back to where the slot starts.
            Some(Open {
                slot,
                next: Some((stream, first)),
                ..
            }) if slot + 1 == i => Open::at(plan, i, stream, Some(first)),
            _ => Open::new(plan, i, &mut self.source).await?,
        };
        loop {
            while open.out.is_empty() {
                open.go_on(plan, &mut self.source).await?;
            }
            let first = open.out.front_mut().expect("it isn't empty");
            let skip = usize::try_from(place - open.sent).unwrap_or(usize::MAX);
            let skip = skip.min(first.len());
            first.advance(skip);
            open.sent += skip as u64;
            if first.is_empty() {
                open.out.pop_front();
                continue;
            }
            let bytes = first.split_to(len.min(first.len()));
            open.sent += bytes.len() as u64;
            if first.is_empty() {
                open.out.pop_front();
            }
            self.open = Some(open);
            return Ok(bytes);
        }
    }
}

fn part(all: &Bytes, from: u64, len: usize) -> Option<Bytes> {
    let from = usize::try_from(from).ok().filter(|n| *n < all.len())?;
    Some(all.slice(from..all.len().min(from.saturating_add(len))))
}

/// A slot that is being made.
struct Open {
    slot: usize,
    stream: Stream,
    /// Where the next slot starts.
    until: Option<Cut>,
    /// The first block, when it had to be looked at before.
    held: Option<Found>,
    /// Once all of it is made: the first block of the next slot, and what comes behind that.
    next: Option<(Stream, Found)>,
    lanes: Vec<Going>,
    /// How many runs of frames there were (see [`RUN_NS`]): where the last one started, by the time
    /// of its first picture, and how many bytes it has.
    runs: u32,
    run_from: Option<i64>,
    run_bytes: u64,
    fragments: u32,
    /// How much of the slot was made, and how much of that was taken.
    made: u64,
    sent: u64,
    out: VecDeque<Bytes>,
}

/// A track in a slot that is being made.
#[derive(Default)]
struct Going {
    /// The frames of the next fragment.
    frames: Vec<Frame>,
    bytes: u64,
    /// When the last frame that was sent off ends, and of sound, the last there is.
    until: Option<i64>,
}

struct Frame {
    /// The frames of a run are together, track by track.
    run: u32,
    /// In the track's ticks: when it is shown, or heard.
    time: i64,
    lasts: u32,
    key: bool,
    data: Bytes,
}

impl Open {
    fn at(plan: &Plan, i: usize, stream: Stream, held: Option<Found>) -> Self {
        Self {
            slot: i,
            stream,
            until: plan.slots.get(i + 1).map(|s| s.cut),
            held,
            next: None,
            lanes: plan.lanes.iter().map(|_| Going::default()).collect(),
            runs: 0,
            run_from: None,
            run_bytes: 0,
            fragments: 0,
            made: 0,
            sent: 0,
            out: VecDeque::new(),
        }
    }

    async fn new<S: Source>(
        plan: &Plan,
        i: usize,
        source: &mut S,
    ) -> Result<Self, Error<S::Error>> {
        let cut = plan.slots[i].cut;
        let mut open = Self::at(plan, i, Stream::new(cut.cluster, plan.end), None);
        let Some(place) = cut.block else {
            return Ok(open);
        };
        let is_it = |f: &Found| starts(&plan.lanes[0], cut, f);
        // Where the index says, or else wherever it is in the cluster.
        open.stream.jump(source, place).await?;
        if let Ok(Some(f)) = open.stream.next(source).await
            && is_it(&f)
        {
            open.held = Some(f);
            return Ok(open);
        }
        open.stream = Stream::new(cut.cluster, plan.end);
        while let Some(f) = open.stream.next(source).await? {
            if is_it(&f) {
                open.held = Some(f);
                break;
            }
            if f.cluster != cut.cluster {
                break;
            }
        }
        if open.held.is_some() {
            Ok(open)
        } else {
            Err(Unfit::Broken.into())
        }
    }

    /// Make the next piece of the slot.
    async fn go_on<S: Source>(
        &mut self,
        plan: &Plan,
        source: &mut S,
    ) -> Result<(), Error<S::Error>> {
        let slot = &plan.slots[self.slot];
        if self.made == slot.len {
            // Nobody asks for more than there is.
            return Err(Unfit::Broken.into());
        }
        loop {
            let found = match self.held.take() {
                Some(f) => Some(f),
                None => self.stream.next(source).await?,
            };
            let first_of_next = |f: &Found, cut: Cut| {
                f.cluster == cut.cluster && (cut.block.is_none() || starts(&plan.lanes[0], cut, f))
            };
            let f = match (found, self.until) {
                (Some(f), Some(cut)) if first_of_next(&f, cut) => {
                    let end = Stream::new(plan.end, plan.end);
                    self.next = Some((std::mem::replace(&mut self.stream, end), f));
                    None
                }
                (Some(f), Some(cut)) if f.cluster > cut.cluster => None,
                (f, _) => f,
            };
            let Some(f) = f else {
                self.send(plan, slot)?;
                return Ok(self.fill_up(slot)?);
            };
            let lane = plan
                .lanes
                .iter()
                .position(|l| l.track.number == f.block.track);
            let Some(i) = lane else {
                continue;
            };
            let lane = &plan.lanes[i];
            let bytes: u64 = self.lanes.iter().map(|g| g.bytes).sum();
            let time = lane.time(f.time);
            // Frames that are shown before this one can still come, but none that are shown
            // before the ones that are here.
            let later = |g: &Going| g.frames.iter().all(|f| f.time < time);
            let sent =
                bytes >= LARGEST_FRAGMENT || (bytes >= FRAGMENT && i == 0 && later(&self.lanes[0]));
            if sent {
                self.send(plan, slot)?;
            }
            self.run(lane, time);
            let before = self.lanes[i].bytes;
            self.lanes[i].add(lane, time, f, self.runs);
            self.run_bytes += self.lanes[i].bytes - before;
            if sent {
                return Ok(());
            }
        }
    }

    /// Start another run of frames, if it is time for that.
    fn run(&mut self, lane: &Lane, time: i64) {
        let long =
            i64::from(lane.codec.rate) * i64::try_from(RUN_NS).expect("small") / 1_000_000_000;
        let is_long = lane.is_video() && self.run_from.is_none_or(|from| time - from >= long);
        if is_long {
            self.run_from = Some(time);
        }
        if is_long || self.run_bytes >= RUN_BYTES {
            self.runs += 1;
            self.run_bytes = 0;
        }
    }

    /// Send off a fragment with the frames that are here.
    fn send(&mut self, plan: &Plan, slot: &Slot) -> Result<(), Unfit> {
        let bytes: u64 = self.lanes.iter().map(|g| g.bytes).sum();
        if bytes == 0 {
            return Ok(());
        }
        let number = slot.number + self.fragments;
        self.fragments += 1;
        let some = || {
            let all = (1u32..).zip(&plan.lanes).zip(&self.lanes);
            all.filter(|(_, g)| !g.frames.is_empty())
        };
        let entry = |l: &Lane| {
            if l.is_video() {
                VIDEO_ENTRY
            } else {
                SOUND_ENTRY
            }
        };
        let of_track = |l: &Lane, g: &Going| {
            let runs = g.runs().count() as u64;
            TRACK_TABLES + RUN_TABLE * runs + entry(l) * g.frames.len() as u64
        };
        let tables: u64 = some().map(|((_, l), g)| of_track(l, g)).sum();
        // `moof`, with `mfhd`, and the start of `mdat`.
        let mut data = 8 + 16 + tables + 8;
        // Run by run, and in each track by track.
        let runs = self.lanes.iter().enumerate();
        let runs = runs.flat_map(|(i, g)| g.runs().map(move |r| (r[0].run, i, r)));
        let mut runs: Vec<(u32, usize, &[Frame])> = runs.collect();
        runs.sort_by_key(|(run, lane, _)| (*run, *lane));
        let mut places = vec![Vec::new(); self.lanes.len()];
        for (_, i, frames) in &runs {
            places[*i].push(data);
            let prefix = plan.lanes[*i].track.prefix.len();
            data += frames
                .iter()
                .map(|f| (prefix + f.data.len()) as u64)
                .sum::<u64>();
        }
        let mut pieces = Vec::new();
        for (_, i, frames) in &runs {
            for f in *frames {
                pieces.push(plan.lanes[*i].track.prefix.clone());
                pieces.push(f.data.clone());
            }
        }
        let mut o = Out::default();
        let mut ends = Vec::new();
        o.named(*b"moof", |o| {
            o.full(*b"mfhd", 0, 0, |o| o.u32(number));
            for ((id, lane), g) in some() {
                let end = o.track_fragment(id, lane, g, &places[id as usize - 1]);
                ends.push((id, end));
            }
        });
        debug_assert_eq!(o.0.len() as u64, 24 + tables);
        o.u32(u32::try_from(bytes + 8).map_err(|_| Unfit::Broken)?);
        o.bytes(b"mdat");
        self.push(o.0.into());
        for (id, end) in ends {
            self.lanes[id as usize - 1].until = Some(end);
        }
        for g in &mut self.lanes {
            g.bytes = 0;
            g.frames.clear();
        }
        for p in pieces {
            self.push(p);
        }
        // It has room for all, unless the film's index is wrong.
        if self.made > slot.len {
            return Err(Unfit::Broken);
        }
        Ok(())
    }

    fn push(&mut self, bytes: Bytes) {
        if !bytes.is_empty() {
            self.made += bytes.len() as u64;
            self.out.push_back(bytes);
        }
    }

    /// Fill the rest of the slot.
    fn fill_up(&mut self, slot: &Slot) -> Result<(), Unfit> {
        let left = slot.len - self.made;
        if left < 8 {
            return if left == 0 {
                Ok(())
            } else {
                Err(Unfit::Broken)
            };
        }
        let mut o = Out::default();
        o.u32(u32::try_from(left).expect("smaller than a slot"));
        o.bytes(b"free");
        self.push(o.0.into());
        while self.made < slot.len {
            let len = usize::try_from(slot.len - self.made).unwrap_or(usize::MAX);
            self.push(Bytes::from_static(&NOTHING[..len.min(NOTHING.len())]));
        }
        Ok(())
    }
}

/// Whether a slot starts with this block.
fn starts(video: &Lane, cut: Cut, f: &Found) -> bool {
    f.cluster == cut.cluster
        && f.block.track == video.track.number
        && u64::try_from(f.time) == Ok(cut.time)
}

impl Going {
    /// The frames of the next fragment, run by run.
    fn runs(&self) -> impl Iterator<Item = &[Frame]> {
        self.frames.chunk_by(|a, b| a.run == b.run)
    }

    fn add(&mut self, lane: &Lane, time: i64, f: Found, run: u32) {
        let mut time = time;
        for data in f.block.frames {
            // An empty one says nothing.
            if data.is_empty() {
                continue;
            }
            let lasts = samples(&lane.track, &data).unwrap_or(lane.codec.frame);
            if !lane.is_video() {
                // Sound goes on without gaps where only the film's times are rounded.
                time = match self.until {
                    Some(t) if time <= t.saturating_add(2 * lane.rounding()) => t,
                    _ => time,
                };
                self.until = Some(time + i64::from(lasts));
            }
            self.bytes += (lane.track.prefix.len() + data.len()) as u64;
            self.frames.push(Frame {
                run,
                time,
                lasts,
                key: f.block.key,
                data,
            });
            time += i64::from(lasts);
        }
    }

    /// When each frame is decoded. Video has its frames in the order in which they are decoded, and
    /// that is at the times at which they are shown, in order.
    fn decoded(&self, video: bool) -> Vec<i64> {
        let mut times: Vec<i64> = self.frames.iter().map(|f| f.time).collect();
        if video {
            times.sort_unstable();
            let mut earliest = self.until.unwrap_or(0);
            for t in &mut times {
                *t = (*t).max(earliest);
                earliest = *t + 1;
            }
        }
        times
    }
}

impl Out {
    /// A track's table in a fragment. `places` is how far from the fragment's start each of its runs
    /// is. It returns when the next frame can be decoded at the earliest.
    fn track_fragment(&mut self, id: u32, lane: &Lane, g: &Going, places: &[u64]) -> i64 {
        let video = lane.is_video();
        let ahead = lane.ahead();
        let decoded = g.decoded(video);
        let last = *decoded.last().expect("it has frames");
        let end = if video {
            last + 1
        } else {
            g.until.unwrap_or(last)
        };
        // Only the video is decoded ahead of time.
        let first = decoded[0] + if video { 0 } else { ahead };
        let shown = |f: &Frame, decoded: i64| f.time + ahead - decoded;
        let both = || g.frames.iter().zip(&decoded);
        let negative = video && both().any(|(f, d)| shown(f, *d) < 0);
        self.named(*b"traf", |o| {
            // Places are counted from the start of the fragment.
            o.full(*b"tfhd", 0, 0x02_0020, |o| {
                o.u32(id);
                o.u32(if video { NOT_KEY } else { KEY });
            });
            o.full(*b"tfdt", 1, 0, |o| o.u64(first.unsigned_abs()));
            let fields = if video { 0xF01 } else { 0x301 };
            let mut all = both().enumerate();
            for (run, place) in g.runs().zip(places) {
                o.full(*b"trun", u8::from(negative), fields, |o| {
                    o.u32(u32::try_from(run.len()).expect("few"));
                    o.u32(u32::try_from(*place).unwrap_or(u32::MAX));
                    for (i, (f, d)) in all.by_ref().take(run.len()) {
                        let next = decoded.get(i + 1);
                        let lasts = next.map_or(i64::from(f.lasts), |next| next - d);
                        o.u32(u32::try_from(lasts).unwrap_or(u32::MAX));
                        let size = lane.track.prefix.len() + f.data.len();
                        o.u32(u32::try_from(size).expect("smaller than a block can be"));
                        if video {
                            o.u32(if f.key { KEY } else { NOT_KEY });
                            let shown = shown(f, *d).clamp(i32::MIN.into(), i32::MAX.into());
                            o.0.extend(i32::try_from(shown).expect("clamped").to_be_bytes());
                        }
                    }
                });
            }
        });
        end
    }
}
