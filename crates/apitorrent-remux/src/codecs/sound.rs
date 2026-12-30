//! Formats of sound. What MP4 wants to know about most of them is only in their frames.

use bytes::Bytes;

use super::Codec;
use crate::boxes::Out;
use crate::matroska::Track;

/// Whether the first frame has to be looked at.
pub(crate) fn needs_a_frame(t: &Track) -> bool {
    matches!(
        t.codec.as_str(),
        "A_AC3" | "A_EAC3" | "A_DTS" | "A_MPEG/L3" | "A_MPEG/L2"
    )
}

pub(super) fn audio(t: &Track, channels: u16, first: Option<&[u8]>) -> Option<Codec> {
    let c = &t.private;
    match t.codec.as_str() {
        "A_AAC" => {
            let (rate, frame) = aac(c)?;
            sound(*b"mp4a", channels, rate, frame, |o| esds(o, 0x40, c))
        }
        "A_AC3" => {
            let (rate, config) = ac3(first?)?;
            sound(*b"ac-3", channels, rate, 1536, |o| {
                o.named(*b"dac3", |o| o.u24(config));
            })
        }
        "A_EAC3" => {
            let (rate, frame, config) = eac3(first?)?;
            sound(*b"ec-3", channels, rate, frame, |o| {
                o.named(*b"dec3", |o| o.bytes(&config));
            })
        }
        "A_DTS" => {
            let (rate, frame) = dts(first?)?;
            sound(*b"mp4a", channels, rate, frame, |o| esds(o, 0xA9, &[]))
        }
        "A_MPEG/L3" | "A_MPEG/L2" => {
            let (rate, frame, format) = mpeg(first?)?;
            sound(*b"mp4a", channels, rate, frame, |o| esds(o, format, &[]))
        }
        "A_FLAC" => flac(c, channels),
        "A_OPUS" => opus(c),
        _ => None,
    }
}

/// Its ticks are its samples.
fn sound(
    name: [u8; 4],
    channels: u16,
    rate: u32,
    frame: u32,
    config: impl FnOnce(&mut Out),
) -> Option<Codec> {
    if rate == 0 || frame == 0 {
        return None;
    }
    let mut o = Out::default();
    o.named(name, |o| {
        o.zeros(6);
        o.u16(1);
        o.zeros(8);
        o.u16(channels);
        o.u16(16);
        o.zeros(4);
        o.u16(u16::try_from(rate).unwrap_or(0));
        o.u16(0);
        config(o);
    });
    Some(Codec {
        entry: o.0,
        rate,
        frame,
        least: frame,
    })
}

/// `esds`, for the formats that MPEG-4 has numbers for.
fn esds(o: &mut Out, format: u8, config: &[u8]) {
    o.full(*b"esds", 0, 0, |o| {
        o.descriptor(3, |o| {
            o.u16(0);
            o.u8(0);
            o.descriptor(4, |o| {
                o.u8(format);
                // Sound.
                o.u8(0x15);
                // The size of a buffer, and how fast it comes: not known.
                o.zeros(11);
                if !config.is_empty() {
                    o.descriptor(5, |o| o.bytes(config));
                }
            });
            o.descriptor(6, |o| o.u8(2));
        });
    });
}

fn flac(config: &[u8], channels: u16) -> Option<Codec> {
    let info = config
        .strip_prefix(b"fLaC\0\0\0\x22")
        .or_else(|| config.strip_prefix(b"fLaC\x80\0\0\x22"))?;
    let info = info.get(..34)?;
    let least = u16::from_be_bytes([info[0], info[1]]);
    let frame = u16::from_be_bytes([info[2], info[3]]);
    let rate = u32::from_be_bytes([0, info[10], info[11], info[12]]) >> 4;
    let codec = sound(*b"fLaC", channels, rate, frame.into(), |o| {
        o.full(*b"dfLa", 0, 0, |o| {
            // The last block of its header, and the only one.
            o.u32(0x8000_0022);
            o.bytes(info);
        });
    })?;
    Some(Codec {
        least: least.max(16).min(frame).into(),
        ..codec
    })
}

fn opus(config: &[u8]) -> Option<Codec> {
    let head = config.strip_prefix(b"OpusHead")?;
    let (&[_, channels, s0, s1, r0, r1, r2, r3, g0, g1, family], map) =
        head.split_first_chunk::<11>()?;
    let map = if family == 0 {
        &[]
    } else {
        map.get(..2 + usize::from(channels))?
    };
    let codec = sound(*b"Opus", channels.into(), 48_000, 960, |o| {
        o.named(*b"dOps", |o| {
            // The same, with the numbers written the other way round.
            o.bytes(&[0, channels, s1, s0, r3, r2, r1, r0, g1, g0, family]);
            o.bytes(map);
        });
    })?;
    Some(Codec {
        least: 120,
        ..codec
    })
}

/// How many samples a frame has, in a format where they differ and say it.
pub(crate) fn samples(t: &Track, frame: &[u8]) -> Option<u32> {
    if t.codec != "A_OPUS" {
        return None;
    }
    let first = *frame.first()?;
    let each = match first >> 3 {
        n @ 0..=11 => [480, 960, 1920, 2880][usize::from(n & 3)],
        n @ 12..=15 => [480, 960][usize::from(n & 1)],
        n => [120, 240, 480, 960][usize::from(n & 3)],
    };
    let count = match first & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(*frame.get(1)? & 0x3F),
    };
    Some((each * count).clamp(120, 5760))
}

/// Reads numbers of any number of bits.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, n: usize) -> Option<u32> {
        let mut all = 0;
        for _ in 0..n {
            let byte = self.bytes.get(self.at / 8)?;
            all = all << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(all)
    }
}

const AAC_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8000,
    7350,
];

/// Samples per second and per frame, from an `AudioSpecificConfig`.
fn aac(config: &Bytes) -> Option<(u32, u32)> {
    fn kind(b: &mut Bits<'_>) -> Option<u32> {
        match b.take(5)? {
            31 => Some(32 + b.take(6)?),
            n => Some(n),
        }
    }
    fn rate(b: &mut Bits<'_>) -> Option<u32> {
        match b.take(4)? {
            15 => b.take(24),
            n => AAC_RATES.get(n as usize).copied(),
        }
    }
    let mut b = Bits::new(config);
    let sort = kind(&mut b)?;
    let core = rate(&mut b)?;
    b.take(4)?;
    // Those that add to the sound of a core say what that is.
    if matches!(sort, 5 | 29) {
        rate(&mut b)?;
        kind(&mut b)?;
    }
    let short = b.take(1)? == 1;
    Some((core, if short { 960 } else { 1024 }))
}

const DOLBY_RATES: [u32; 3] = [48_000, 44_100, 32_000];
const DOLBY_SYNC: u32 = 0x0B77;

/// The sampling rate, and `dac3`.
fn ac3(frame: &[u8]) -> Option<(u32, u32)> {
    let mut b = Bits::new(frame);
    if b.take(16)? != DOLBY_SYNC {
        return None;
    }
    b.take(16)?;
    let rate = b.take(2)?;
    let size = b.take(6)?;
    let version = b.take(5)?;
    let mode = b.take(3)?;
    let layout = b.take(3)?;
    if version > 10 {
        return None;
    }
    if layout & 1 != 0 && layout != 1 {
        b.take(2)?;
    }
    if layout & 4 != 0 {
        b.take(2)?;
    }
    if layout == 2 {
        b.take(2)?;
    }
    let bass = b.take(1)?;
    let config =
        rate << 22 | version << 17 | mode << 14 | layout << 11 | bass << 10 | (size >> 1) << 5;
    // The lowest rates are halves and quarters of these.
    let slower = version.saturating_sub(8);
    Some((DOLBY_RATES.get(rate as usize)? >> slower, config))
}

/// One of the parts that a frame of Dolby Digital Plus is made of.
struct Substream {
    /// It adds speakers to the one before.
    dependent: bool,
    id: u32,
    rate: u32,
    rate_code: u32,
    blocks: u32,
    version: u32,
    layout: u32,
    bass: u32,
    /// Which speakers it adds, as `dec3` has them.
    places: u32,
}

/// Where the speakers that can be added are in a frame, and in `dec3`.
const PLACES: [(u32, u32); 9] = [
    (5, 0),
    (6, 1),
    (7, 2),
    (8, 3),
    (9, 4),
    (10, 5),
    (11, 6),
    (12, 7),
    (14, 8),
];

impl Substream {
    /// With its length.
    fn parse(b: &[u8]) -> Option<(Self, usize)> {
        let mut b = Bits::new(b);
        if b.take(16)? != DOLBY_SYNC {
            return None;
        }
        let dependent = b.take(2)? == 1;
        let id = b.take(3)?;
        let size = (b.take(11)? as usize + 1) * 2;
        let rate_code = b.take(2)?;
        let next = b.take(2)? as usize;
        let (rate, blocks) = match DOLBY_RATES.get(rate_code as usize) {
            Some(rate) => (*rate, [1, 2, 3, 6][next]),
            None => (DOLBY_RATES.get(next)? / 2, 6),
        };
        let layout = b.take(3)?;
        let bass = b.take(1)?;
        let version = b.take(5)?;
        // How loud it is, twice for two languages.
        for _ in 0..if layout == 0 { 2 } else { 1 } {
            b.take(5)?;
            if b.take(1)? == 1 {
                b.take(8)?;
            }
        }
        let mut places = 0;
        if dependent && b.take(1)? == 1 {
            let map = b.take(16)?;
            for (bit, place) in PLACES {
                places |= (map >> (15 - bit) & 1) << place;
            }
        }
        let one = Self {
            dependent,
            id,
            rate,
            rate_code,
            blocks,
            version,
            layout,
            bass,
            places,
        };
        Some((one, size))
    }
}

/// Samples per second and per frame, and `dec3`.
fn eac3(frame: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    // Each with how many depend on it, and the speakers those add.
    let mut parts: Vec<(Substream, u32, u32)> = Vec::new();
    let mut samples = 0;
    let mut left = frame;
    while let Some((s, size)) = Substream::parse(left) {
        left = left.get(size..).unwrap_or_default();
        if s.dependent {
            let (_, count, places) = parts.last_mut()?;
            *count = (*count + 1).min(15);
            *places |= s.places;
        } else {
            if s.id == 0 {
                samples += s.blocks * 256;
            }
            // Short ones follow each other until all samples are there.
            if parts.iter().all(|(p, ..)| p.id != s.id) {
                parts.push((s, 0, 0));
            }
        }
    }
    let rate = parts.first()?.0.rate;
    if samples == 0 {
        return None;
    }
    let speed = frame.len() as u64 * 8 * u64::from(rate) / u64::from(samples) / 1000;
    let speed = u16::try_from(speed.min(0x1FFF)).expect("13 bits");
    let mut o = Out::default();
    o.u16(speed << 3 | u16::try_from(parts.len() - 1).expect("ids have three bits"));
    for (s, count, places) in &parts {
        let start = s.rate_code << 22 | s.version << 17 | s.layout << 9 | s.bass << 8;
        o.u24(start | count << 1 | places >> 8 & 1);
        if *count > 0 {
            o.u8(u8::try_from(places & 0xFF).expect("eight bits"));
        }
    }
    Some((rate, samples, o.0))
}

/// Samples per second and per frame of the part that every player reads.
fn dts(frame: &[u8]) -> Option<(u32, u32)> {
    let mut b = Bits::new(frame);
    if b.take(32)? != 0x7FFE_8001 {
        return None;
    }
    b.take(7)?;
    let blocks = b.take(7)? + 1;
    b.take(20)?;
    let rate = match b.take(4)? {
        1 => 8000,
        2 => 16_000,
        3 => 32_000,
        6 => 11_025,
        7 => 22_050,
        8 => 44_100,
        11 => 12_000,
        12 => 24_000,
        13 => 48_000,
        14 => 96_000,
        15 => 192_000,
        _ => return None,
    };
    Some((rate, blocks * 32))
}

/// Samples per second and per frame of MP3 and MP2, and MPEG-4's number for it.
fn mpeg(frame: &[u8]) -> Option<(u32, u32, u8)> {
    let mut b = Bits::new(frame);
    if b.take(11)? != 0x7FF {
        return None;
    }
    let version = b.take(2)?;
    let layer = b.take(2)?;
    b.take(5)?;
    let rate = [44_100, 48_000, 32_000].get(b.take(2)? as usize)?;
    let (slower, format) = match version {
        3 => (0, 0x6B),
        2 => (1, 0x69),
        0 => (2, 0x69),
        _ => return None,
    };
    let samples = match (layer, version) {
        (2, _) | (1, 3) => 1152,
        (1, _) => 576,
        _ => return None,
    };
    Some((rate >> slower, samples, format))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_frames_say() {
        // AAC LC, 48 kHz, stereo; and HE-AAC, whose core has half the rate.
        assert_eq!(
            aac(&Bytes::from_static(&[0x11, 0x90])),
            Some((48_000, 1024))
        );
        assert_eq!(
            aac(&Bytes::from_static(&[0x2B, 0x11, 0x88, 0x00])),
            Some((24_000, 1024))
        );
        // 48 kHz, 448 kbit/s, 5.1.
        let frame = [0x0B, 0x77, 0, 0, 0x1E, 0x40, 0xE1, 0xFF];
        assert_eq!(ac3(&frame), Some((48_000, 0x10_3DE0)));
        assert_eq!(
            dts(&[0x7F, 0xFE, 0x80, 0x01, 0xFC, 0x3C, 0x7D, 0xB2, 0x77, 0]),
            Some((48_000, 512))
        );
        assert_eq!(mpeg(&[0xFF, 0xFB, 0x90, 0]), Some((44_100, 1152, 0x6B)));
        assert_eq!(mpeg(&[0xFF, 0xF3, 0x90, 0]), Some((22_050, 576, 0x69)));
    }

    #[test]
    fn dolby_digital_plus() {
        // 5.1 in the first part, and two more speakers at the back in a second one that depends
        // on it: 16 bytes each.
        let first = [0x0B, 0x77, 0, 7, 0x3F, 0x86, 0, 0];
        let second = [0x0B, 0x77, 0x40, 7, 0x35, 0x80, 0b1_0000, 0b10_0000, 0, 0];
        let mut frame = [0; 32];
        frame[..8].copy_from_slice(&first);
        frame[16..26].copy_from_slice(&second);
        let (rate, samples, config) = eac3(&frame).unwrap();
        assert_eq!((rate, samples), (48_000, 1536));
        // One part, version 16, 5.1; and one that depends on it.
        assert_eq!(config, [0, 8 << 3, 0x20, 0x0F, 0b10, 0b10]);
    }
}
