//! Several copies of one film or episode: how each is called in their list, which is the best, and
//! which files are of the same episode.

use std::collections::BTreeSet;

use apitorrent_dlna::criteria::plain;

/// What a name's version says of the picture.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Quality {
    /// How many lines; 0 when it doesn't say.
    pub lines: u32,
    interlaced: bool,
    /// The rest, in the order to show it.
    says: Vec<&'static str>,
}

/// What the words behind a name say, such as `2160p UHD BluRay DV HDR x265-GRP`.
pub(super) fn quality(version: &str) -> Quality {
    let mut q = Quality::default();
    let words: BTreeSet<String> = version
        .split([' ', '-', '(', ')', '[', ']', ','])
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let any = |all: &[&str]| all.iter().any(|w| words.contains(*w));
    for w in &words {
        for (end, interlaced) in [('p', false), ('i', true)] {
            let lines = w.strip_suffix(end).filter(|n| (3..=4).contains(&n.len()));
            if let Some(n) = lines.and_then(|n| n.parse().ok())
                && n > q.lines
            {
                (q.lines, q.interlaced) = (n, interlaced);
            }
        }
    }
    if q.lines == 0 && any(&["4k", "uhd"]) {
        q.lines = 2160;
    }
    let mut say = |is: bool, name| {
        if is {
            q.says.push(name);
        }
    };
    say(any(&["3d"]), "3D");
    say(any(&["dv", "dovi"]), "Dolby Vision");
    let plus = any(&["hdr10+", "hdr10p", "hdr10plus"]);
    say(plus, "HDR10+");
    say(!plus && any(&["hdr", "hdr10"]), "HDR");
    // `Blu-Ray` is two words here.
    let disc = any(&["bluray", "bd", "bdrip", "brrip"]) || (any(&["blu"]) && any(&["ray"]));
    let dvd = any(&["dvd", "dvdrip"]);
    let remux = any(&["remux"]);
    let web = any(&["web", "webdl", "webrip"]);
    let tv = any(&["hdtv", "pdtv", "sdtv"]);
    let from = match () {
        () if remux && dvd => Some("DVD Remux"),
        () if remux => Some("Blu-ray Remux"),
        () if disc => Some("Blu-ray"),
        () if dvd => Some("DVD"),
        () if web => Some("WEB"),
        () if tv => Some("TV"),
        () => None,
    };
    q.says.extend(from);
    q
}

/// How a copy is called next to the others: `Final Cut · 4K · Dolby Vision · Blu-ray · 51 GB`.
/// `None` when nothing but its size is known.
pub(super) fn label(edition: &str, quality: &Quality, videos: usize, size: u64) -> Option<String> {
    let mut all = Vec::new();
    if !edition.is_empty() {
        all.push(edition.to_owned());
    }
    match quality.lines {
        0 => {}
        2160 => all.push("4K".to_owned()),
        n => all.push(format!("{n}{}", if quality.interlaced { 'i' } else { 'p' })),
    }
    all.extend(quality.says.iter().map(|&s| s.to_owned()));
    if all.is_empty() {
        return None;
    }
    if videos > 1 {
        all.push(format!("{videos}\u{a0}videos"));
    }
    all.push(bytes(size));
    Some(all.join(" · "))
}

/// The words of a version that [`label`] doesn't show, for two copies it calls the same:
/// `AMZN DDP5.1 H.264-GRP`.
pub(super) fn others(version: &str) -> String {
    const SHOWN: [&str; 26] = [
        "3d",
        "4k",
        "bd",
        "bdrip",
        "blu-ray",
        "bluray",
        "brrip",
        "dovi",
        "dv",
        "dvd",
        "dvdrip",
        "hdr",
        "hdr10",
        "hdr10+",
        "hdr10p",
        "hdr10plus",
        "hdtv",
        "pdtv",
        "remux",
        "sdtv",
        "uhd",
        "web",
        "web-dl",
        "web-rip",
        "webdl",
        "webrip",
    ];
    let shown = |w: &&str| {
        let w = w
            .trim_matches(['(', ')', '[', ']', ','])
            .to_ascii_lowercase();
        let lines = w.strip_suffix(['p', 'i']);
        let lines = lines.is_some_and(|n| n.len() > 2 && n.bytes().all(|b| b.is_ascii_digit()));
        lines || SHOWN.contains(&&*w)
    };
    let left: Vec<&str> = version.split(' ').filter(|w| !shown(w)).collect();
    left.join(" ")
}

/// `51 GB`, `4.7 GB`, or `700 MB`.
pub(super) fn bytes(n: u64) -> String {
    let (mut unit, mut name) = (1, "B");
    for next in ["kB", "MB", "GB", "TB"] {
        // What would be rounded to 1000 is one of the next.
        if n.saturating_mul(2) < unit * 1999 {
            break;
        }
        (unit, name) = (unit * 1000, next);
    }
    let round = |n: u64| n.saturating_add(unit / 2) / unit;
    let tenths = round(n.saturating_mul(10));
    if unit > 1 && tenths < 100 && !tenths.is_multiple_of(10) {
        return format!("{}.{}\u{a0}{name}", tenths / 10, tenths % 10);
    }
    format!("{}\u{a0}{name}", round(n))
}

/// The words of an episode's title that tell it from others, and its numbers.
fn words(title: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    const ROMAN: [&str; 9] = ["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix"];
    let plain = plain(title);
    let all = plain.split(' ').filter(|w| !w.is_empty());
    let all = all.filter(|w| !matches!(*w, "the" | "a" | "an" | "and" | "part" | "of"));
    let all = all.map(|w| {
        let roman = ROMAN.iter().position(|r| *r == w);
        roman.map_or_else(|| w.to_owned(), |n| (n + 1).to_string())
    });
    all.partition(|w| !w.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether these words behind a film's year say which cut of it this is.
pub(super) fn is_edition(words: &str) -> bool {
    const WORDS: [&str; 18] = [
        "3d",
        "criterion",
        "cut",
        "edition",
        "extended",
        "imax",
        "matte",
        "multi",
        "redux",
        "remaster",
        "remastered",
        "restored",
        "theatrical",
        "uncensored",
        "uncut",
        "unrated",
        "version",
        "workprint",
    ];
    plain(words).split(' ').any(|w| WORDS.contains(&w))
}

/// Whether two titles have the same words: `The Way Down, Part II` and `Way Down (2)`.
pub(super) fn same_title(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    !a.0.is_empty() && a == b
}

/// Whether two titles are spellings of one: `Up, Part II` and `Up (2)`. Releases number the
/// episodes of some shows differently, and then the titles have nothing in common.
pub(super) fn alike(a: &str, b: &str) -> bool {
    let letters = |s: &str| plain(s).replace(' ', "");
    if letters(a) == letters(b) {
        return true;
    }
    let ((a, a_numbers), (b, b_numbers)) = (words(a), words(b));
    if !a_numbers.is_empty() && !b_numbers.is_empty() && a_numbers != b_numbers {
        return false;
    }
    let fewest = a.len().min(b.len());
    fewest > 0 && a.intersection(&b).count() * 2 >= fewest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        for (edition, version, is) in [
            (
                "The Final Cut",
                "REPACK 2160p UHD BluRay TrueHD 7.1 Atmos DV HDR x265-GRP",
                "The Final Cut · 4K · Dolby Vision · HDR · Blu-ray",
            ),
            ("", "1080p AMZN WEB-DL DDP5.1 H.264-GRP", "1080p · WEB"),
            ("", "1080i BluRay REMUX AVC-GRP", "1080i · Blu-ray Remux"),
            ("", "Blu-ray 1080p", "1080p · Blu-ray"),
            ("", "UHD HDR10+", "4K · HDR10+"),
            ("", "NTSC DVD x264", "DVD"),
            ("", "720p HDTV", "720p · TV"),
            ("Unrated", "", "Unrated"),
            ("", "1080p 3D BluRay", "1080p · 3D · Blu-ray"),
        ] {
            let is = format!("{is} · 5\u{a0}GB");
            let got = label(edition, &quality(version), 1, 5_000_000_000);
            assert_eq!(got.as_deref(), Some(&*is), "{version}");
        }
        assert_eq!(label("", &quality("x264-GRP"), 1, 9), None);
        let disc = label("", &quality("1080p BluRay"), 2, 90_000_000_000);
        let is = "1080p · Blu-ray · 2\u{a0}videos · 90\u{a0}GB";
        assert_eq!(disc.as_deref(), Some(is));
    }

    #[test]
    fn what_a_label_leaves_out() {
        for (version, is) in [
            (
                "1080p AMZN WEB-DL DDP5.1 H.264-GRP",
                "AMZN DDP5.1 H.264-GRP",
            ),
            ("(2160p UHD Blu-ray DV) x265", "x265"),
            ("1080p WEB-DL", ""),
        ] {
            assert_eq!(others(version), is);
        }
    }

    #[test]
    fn sizes() {
        for (n, is) in [
            (0, "0 B"),
            (100, "100 B"),
            (999, "999 B"),
            (1500, "1.5 kB"),
            (700_400_000, "700 MB"),
            (999_700_000, "1 GB"),
            (4_660_000_000, "4.7 GB"),
            (9_960_000_000, "10 GB"),
            (51_400_000_000, "51 GB"),
            (1_200_000_000_000, "1.2 TB"),
        ] {
            assert_eq!(bytes(n), is.replace(' ', "\u{a0}"), "{n}");
        }
        assert!(bytes(u64::MAX).ends_with("TB"));
    }

    #[test]
    fn titles_of_one_episode() {
        for (a, b, is) in [
            ("Up Part 2", "Up, Part II", true),
            ("The Way Down", "Way Down", true),
            ("Time Less", "Timeless", true),
            ("The Way Down (1)", "The Way Down", true),
            ("Down Part 1", "Down Part 2", false),
            ("Up", "Down", false),
            ("The Trees", "The Water", false),
        ] {
            assert_eq!(alike(a, b), is, "{a} | {b}");
        }
    }
}
