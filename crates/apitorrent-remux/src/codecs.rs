//! How MP4 describes each format of video and sound, from what Matroska says about it or from the
//! first frame.

mod sound;

use crate::boxes::Out;
use crate::matroska::{Colour, Kind, Track, Video};

/// A track that can be in an MP4.
#[derive(Debug)]
pub(crate) struct Codec {
    /// Its box in `stsd`.
    pub entry: Vec<u8>,
    /// Ticks per second.
    pub rate: u32,
    /// How long a frame is, in ticks. Of video that is a guess when the file doesn't say.
    pub frame: u32,
    /// How many ticks a frame has at least.
    pub least: u32,
}

pub(crate) use sound::{needs_a_frame, samples};

/// `None` when MP4 has no way for it that players know. `first` is its first frame, for those that
/// need it.
pub(crate) fn codec(t: &Track, first: Option<&[u8]>) -> Option<Codec> {
    match &t.kind {
        Kind::Video(v) => video(t, v),
        Kind::Audio(a) => sound::audio(t, a.channels, first),
    }
}

/// The usual speeds, whose times Matroska rounds to milliseconds: ticks per second, and in a frame.
const SPEEDS: [(u32, u32); 9] = [
    (24_000, 1001),
    (24_000, 1000),
    (25_000, 1000),
    (30_000, 1001),
    (30_000, 1000),
    (50_000, 1000),
    (60_000, 1001),
    (60_000, 1000),
    (120_000, 1001),
];
/// For all others.
const VIDEO_RATE: u32 = 90_000;

fn speed(frame: Option<u64>) -> (u32, u32) {
    let Some(ns) = frame else {
        return (VIDEO_RATE, VIDEO_RATE / 24);
    };
    let exact = |&&(rate, ticks): &&(u32, u32)| {
        let real = u64::from(ticks) * 1_000_000_000 / u64::from(rate);
        real.abs_diff(ns) < real / 50_000
    };
    SPEEDS.iter().find(exact).copied().unwrap_or_else(|| {
        let ticks = u128::from(ns) * u128::from(VIDEO_RATE) / 1_000_000_000;
        let ticks = u32::try_from(ticks).unwrap_or(VIDEO_RATE);
        (VIDEO_RATE, ticks.clamp(VIDEO_RATE / 480, VIDEO_RATE))
    })
}

fn video(t: &Track, v: &Video) -> Option<Codec> {
    let c = &t.private;
    let dolby = v.dolby_vision.as_ref().map(|d| (d[2] >> 1, d));
    // Without the configuration of one whose second layer MP4 has no place for, players show the
    // first layer.
    let dolby = dolby.filter(|(profile, _)| matches!(profile, 5 | 8 | 9 | 10));
    let (name, config, right) = match t.codec.as_str() {
        "V_MPEG4/ISO/AVC" => (*b"avc1", *b"avcC", c.len() >= 7 && c[0] == 1),
        "V_MPEGH/ISO/HEVC" => {
            // One that no other player could show has another name.
            let only_dolby = dolby.is_some_and(|(p, _)| p == 5);
            let name = if only_dolby { *b"dvh1" } else { *b"hvc1" };
            (name, *b"hvcC", c.len() >= 23 && c[0] == 1)
        }
        "V_AV1" => (*b"av01", *b"av1C", c.len() >= 4 && c[0] == 0x81),
        _ => return None,
    };
    if !right {
        return None;
    }
    let mut o = Out::default();
    o.named(name, |o| {
        o.zeros(6);
        o.u16(1);
        o.zeros(16);
        o.u16(v.width);
        o.u16(v.height);
        // 72 dots per inch, both ways.
        o.u32(0x48_0000);
        o.u32(0x48_0000);
        o.zeros(4);
        o.u16(1);
        o.zeros(32);
        o.u16(24);
        o.u16(0xFFFF);
        o.named(config, |o| o.bytes(c));
        let (across, down) = aspect(v);
        if across != down {
            o.named(*b"pasp", |o| {
                o.u32(across);
                o.u32(down);
            });
        }
        if let Some(c) = &v.colour {
            colour(o, c);
        }
        if let Some((profile, d)) = dolby {
            let name = if profile > 7 { *b"dvvC" } else { *b"dvcC" };
            o.named(name, |o| o.bytes(d));
        }
    });
    let (rate, frame) = speed(t.frame);
    Some(Codec {
        entry: o.0,
        rate,
        frame,
        // Up to 120 pictures a second, or more if the file says so.
        least: frame.min(rate / 120),
    })
}

/// The shape of a pixel: across, down.
pub(crate) fn aspect(v: &Video) -> (u32, u32) {
    let Some((width, height)) = v.display else {
        return (1, 1);
    };
    let across = u64::from(width) * u64::from(v.height);
    let down = u64::from(height) * u64::from(v.width);
    // A pixel more or less is only rounding.
    if across.abs_diff(down) <= across.max(down) / 500 {
        return (1, 1);
    }
    let (mut a, mut b) = (across, down);
    while b > 0 {
        (a, b) = (b, a % b);
    }
    match ((across / a).try_into(), (down / a).try_into()) {
        (Ok(across), Ok(down)) => (across, down),
        _ => (1, 1),
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "numbers out of range end at the limits"
)]
fn colour(o: &mut Out, c: &Colour) {
    o.named(*b"colr", |o| {
        o.bytes(b"nclx");
        o.u16(c.primaries);
        o.u16(c.transfer);
        o.u16(c.matrix);
        o.u8(u8::from(c.full_range) << 7);
    });
    if let Some(m) = &c.mastering {
        let place = |p: f64| (p * 50_000.0).round() as u16;
        let light = |l: f64| (l * 10_000.0).round() as u32;
        let [rx, ry, gx, gy, bx, by, wx, wy] = m.points;
        o.named(*b"mdcv", |o| {
            for p in [gx, gy, bx, by, rx, ry, wx, wy] {
                o.u16(place(p));
            }
            o.u32(light(m.brightest));
            o.u32(light(m.darkest));
        });
    }
    if let Some((most, average)) = c.light {
        o.named(*b"clli", |o| {
            o.u16(most);
            o.u16(average);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds() {
        assert_eq!(speed(Some(41_708_333)), (24_000, 1001));
        assert_eq!(speed(Some(41_666_666)), (24_000, 1000));
        assert_eq!(speed(Some(40_000_000)), (25_000, 1000));
        assert_eq!(speed(Some(100_000_000)), (90_000, 9000));
        assert_eq!(speed(None), (90_000, 3750));
    }

    #[test]
    fn shapes_of_pixels() {
        let v = |display| Video {
            width: 720,
            height: 576,
            display,
            ..Video::default()
        };
        assert_eq!(aspect(&v(None)), (1, 1));
        assert_eq!(aspect(&v(Some((720, 576)))), (1, 1));
        assert_eq!(aspect(&v(Some((1024, 576)))), (64, 45));
        assert_eq!(aspect(&v(Some((16, 9)))), (64, 45));
    }
}
