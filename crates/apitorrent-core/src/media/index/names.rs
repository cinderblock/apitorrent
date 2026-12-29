//! What a release's name says: the film or the show, its year, season, and episode.
//!
//! Names are written by people, so this guesses. A wrong guess only puts something in another
//! folder of the library: the share's own folder still has it, under its own name.

/// Words that say which version it is. Everything from the first of them on does.
const TAGS: &[&str] = &[
    "4k", "8k", "bdrip", "blu-ray", "bluray", "brrip", "dvdrip", "h.264", "h.265", "h264", "h265",
    "hdrip", "hdtv", "hevc", "pdtv", "remux", "sdtv", "uhd", "web-dl", "webdl", "webrip", "x264",
    "x265", "xvid",
];
/// Words that say it too, and can also come before those.
const SOFT: &[&str] = &[
    "bd", "complete", "dovi", "dv", "dvd", "hdr", "hdr10", "hdr10+", "hdr10p", "hybrid",
    "internal", "ntsc", "proper", "repack", "repack2", "repack3", "rerip", "sdr",
];
/// Where a stream came from, which counts like those. Only as it is written here: `Ma` is a film.
const FROM: &[&str] = &[
    "AMZN", "APTV", "ATVP", "DSNP", "HMAX", "HULU", "MA", "NF", "PCOK", "PMTP",
];

/// A name taken apart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::media) struct Name {
    pub title: String,
    pub year: Option<u16>,
    /// It is a show, or a part of one.
    pub show: Option<Mark>,
    /// The episode's title, or the film's edition.
    pub rest: String,
    /// The words that tell versions apart: `1080p WEB-DL`.
    pub version: String,
}

/// Which part of a show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::media) struct Mark {
    /// `None`: more than one, or the name doesn't say.
    pub season: Option<u32>,
    /// `S01E02`, `E02`, or a date.
    pub episode: Option<String>,
}

/// A name with spaces where it has dots and underscores instead of them. Dots stay in `5.1`,
/// `H.264`, and `S.W.A.T`.
pub(super) fn readable(name: &str) -> String {
    if !name.contains(['.', '_']) {
        return name.to_owned();
    }
    if name.contains(char::is_whitespace) {
        // `The Alps.2020.1080p`: a few spaces got into a name with dots.
        let spaced: Vec<_> = name.split_whitespace().map(spaces).collect();
        let says = |w: &str| is_tag(w) || code(w).is_some();
        let mixed = |w: &String| w.contains(' ') && w.split(' ').any(says);
        return if spaced.iter().any(mixed) {
            spaced.join(" ")
        } else {
            name.to_owned()
        };
    }
    spaces(name)
}

fn spaces(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    // The word before a separator, and that separator.
    let mut before: Option<(&str, char)> = None;
    for part in name.split_inclusive(['.', '_']) {
        let word = part.trim_end_matches(['.', '_']);
        if let Some((last, separator)) = before {
            let keep = separator == '.' && belong_together(last, word);
            out.push(if keep { '.' } else { ' ' });
        }
        out.push_str(word);
        let separator = part[word.len()..].chars().next().unwrap_or('_');
        before = Some((word, separator));
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { name.to_owned() } else { out }
}

fn belong_together(a: &str, b: &str) -> bool {
    let one_letter = |w: &str| w.len() == 1 && w.as_bytes()[0].is_ascii_alphabetic();
    if one_letter(a) && one_letter(b) {
        return true;
    }
    if a.eq_ignore_ascii_case("h") && ["264", "265", "266"].iter().any(|n| b.starts_with(n)) {
        return true;
    }
    // One digit on each side.
    let digits = a.bytes().rev().take_while(u8::is_ascii_digit).count();
    let mut b = b.bytes();
    digits == 1
        && b.next().is_some_and(|c| c.is_ascii_digit())
        && b.next().is_none_or(|c| !c.is_ascii_alphanumeric())
}

/// A word without the brackets around it, or the dot after it.
fn bare(word: &str) -> &str {
    word.trim_matches(['(', ')', '[', ']', '{', '}', ',', '.'])
}

fn is_tag(word: &str) -> bool {
    let word = bare(word);
    // As a word of a title it isn't all capitals.
    if word == "WEB" || word.starts_with("WEB-") {
        return true;
    }
    let lower = word.to_ascii_lowercase();
    let first = lower.split('-').next().unwrap_or_default();
    let lines = first.strip_suffix(['p', 'i']);
    TAGS.contains(&&*lower)
        || TAGS.contains(&first)
        || lines.is_some_and(|n| (3..=4).contains(&n.len()) && number(n).is_some())
}

fn is_soft(word: &str) -> bool {
    let word = bare(word);
    FROM.contains(&word) || SOFT.contains(&&*word.to_ascii_lowercase())
}

fn number(s: &str) -> Option<u32> {
    let digits = (1..=4).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| s.parse().ok()).flatten()
}

fn year(word: &str) -> Option<u16> {
    let word = bare(word);
    let n = number(word).filter(|_| word.len() == 4)?;
    u16::try_from(n).ok().filter(|y| (1900..2100).contains(y))
}

/// The number at the start, and what follows it.
fn leading(s: &str) -> Option<(u32, &str)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    Some((number(&s[..digits])?, &s[digits..]))
}

/// Whether a word ends here.
fn ends(rest: &str) -> bool {
    !rest.starts_with(char::is_alphanumeric)
}

fn episode(season: u32, first: u32, last: u32) -> Mark {
    let mut name = format!("S{season:02}E{first:02}");
    if last > first {
        name = format!("{name}-E{last:02}");
    }
    Mark {
        season: Some(season),
        episode: Some(name),
    }
}

/// The last episode in what follows the first: `-E03`, `E02E03`, `-03`.
fn last_episode(first: u32, mut rest: &str) -> u32 {
    let mut last = first;
    loop {
        let next = rest.strip_prefix('-').unwrap_or(rest);
        let next = next.strip_prefix('e').unwrap_or(next);
        match leading(next) {
            Some((n, after))
                if next.len() < rest.len() && (ends(after) || after.starts_with('e')) =>
            {
                last = last.max(n);
                rest = after;
            }
            _ => return last,
        }
    }
}

/// `S01`, `S01E02`, `S01E02-E03`, `S01-S03`, `S01Extra02`, or `1x02`.
fn code(word: &str) -> Option<Mark> {
    let word = bare(word).to_ascii_lowercase();
    if let Some(s) = word.strip_prefix('s') {
        let (season, rest) = leading(s)?;
        if let Some((first, rest)) = rest.strip_prefix('e').and_then(leading) {
            return Some(episode(season, first, last_episode(first, rest)));
        }
        let extra = rest.strip_prefix("extra");
        let extra = extra.map(|r| r.trim_start_matches(|c: char| c == 's' || c.is_ascii_digit()));
        let rest = extra.filter(|r| ends(r)).unwrap_or(rest);
        if !ends(rest) || s.len() - rest.len() < 2 {
            return None;
        }
        let to = rest.strip_prefix('-').unwrap_or_default();
        let several = leading(to.strip_prefix('s').unwrap_or(to)).is_some_and(|(_, r)| ends(r));
        return Some(Mark {
            season: (!several).then_some(season),
            episode: None,
        });
    }
    let (season, rest) = leading(&word)?;
    let digits = rest.strip_prefix('x')?;
    let (first, rest) = leading(digits)?;
    let fits = season < 100 && (2..=3).contains(&(digits.len() - rest.len())) && ends(rest);
    fits.then(|| episode(season, first, first))
}

/// `E02`: an episode of the season that something else names, or of the only one. One digit is
/// enough at an `edge`: the start of the name, or right before the version.
fn only_episode(word: &str, edge: bool) -> Option<Mark> {
    let digits = bare(word).strip_prefix('E')?;
    let e = number(digits).filter(|_| edge || digits.len() == 2)?;
    Some(Mark {
        season: None,
        episode: Some(format!("E{e:02}")),
    })
}

/// Whether these are the numbers of several seasons: `1-7`, `1-2-3`, or `1,2`.
fn several(word: &str) -> bool {
    let all: Vec<_> = word.split(['-', ',', '+', '&']).map(number).collect();
    all.len() > 1 && all.iter().all(|n| n.is_some_and(|n| n < 100))
}

/// The day of a show that is on every day, at the start of these words: `2026 01 31` or
/// `2026-01-31`. And how many words it takes.
fn date(words: &[&str]) -> Option<(usize, Mark)> {
    let first = bare(words.first()?);
    let joined: Vec<&str> = first.split('-').collect();
    let (parts, n) = match (&joined[..], words) {
        (&[y, m, d], _) => ([y, m, d], 1),
        (_, &[_, m, d, ..]) => ([first, bare(m), bare(d)], 3),
        _ => return None,
    };
    let part = |s: &str, most: u32| {
        let n = number(s).filter(|_| s.len() == 2);
        n.filter(|n| (1..=most).contains(n))
    };
    let (y, m, d) = (year(parts[0])?, part(parts[1], 12)?, part(parts[2], 31)?);
    let mark = Mark {
        season: Some(y.into()),
        episode: Some(format!("{y}-{m:02}-{d:02}")),
    };
    Some((n, mark))
}

/// What says which part of a show it is: where, how many words, and what.
fn mark(words: &[&str]) -> Option<(usize, usize, Mark)> {
    let word = |i: usize| words.get(i).map_or("", |w| bare(w));
    let numbered = |i: usize, name: &str| {
        let is = word(i).eq_ignore_ascii_case(name);
        is.then(|| number(word(i + 1))).flatten()
    };
    let seasons = |i: usize| {
        let is = ["season", "seasons"]
            .iter()
            .any(|s| word(i).eq_ignore_ascii_case(s));
        (is && several(word(i + 1))).then(Mark::default)
    };
    for i in 0..words.len() {
        let season = |n| Mark {
            season: Some(n),
            episode: None,
        };
        // "Open Season" (2006) is a film.
        let one = || numbered(i, "season").filter(|_| year(word(i + 1)).is_none());
        let found = code(words[i])
            .or_else(|| only_episode(words[i], i == 0 || i + 1 == words.len()))
            .map(|m| (1, m))
            .or_else(|| one().map(|n| (2, season(n))))
            .or_else(|| seasons(i).map(|m| (2, m)));
        let Some((n, m)) = found else {
            if let Some((n, m)) = date(&words[i..]) {
                return Some((i, n, m));
            }
            continue;
        };
        // `S01 E02`, `Season 1 Episode 2`.
        if let (Some(season), None) = (m.season, &m.episode) {
            let short = word(i + n).strip_prefix(['e', 'E']).and_then(number);
            if let Some(e) = short {
                return Some((i, n + 1, episode(season, e, e)));
            }
            let dash = usize::from(word(i + n) == "-");
            if let Some(e) = numbered(i + n + dash, "episode") {
                return Some((i, n + dash + 2, episode(season, e, e)));
            }
        }
        return Some((i, n, m));
    }
    None
}

/// Words as text, without dashes that now separate nothing.
fn text(words: &[&str]) -> String {
    let all = words.join(" ");
    all.trim_matches([' ', '-', ',']).to_owned()
}

/// Take a name apart, without a file's ending.
pub(in crate::media) fn parse(name: &str) -> Name {
    let spaced = readable(name);
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let tag = words.iter().position(|w| is_tag(w));
    let end = tag.unwrap_or(words.len());
    let without_soft = |from: usize| {
        let soft = words[from..end].iter().rev().take_while(|w| is_soft(w));
        end - soft.count()
    };
    let version = |from: usize| {
        let all = words[from..].join(" ");
        all.trim_matches(['(', ')', '[', ']', ' ']).to_owned()
    };
    if let Some((at, n, mark)) = mark(&words[..end]) {
        let stop = without_soft(at + n);
        // `1923` is a title.
        let year = (at > 1).then(|| year(words[at - 1])).flatten();
        return Name {
            title: text(&words[..at - usize::from(year.is_some())]),
            year,
            show: Some(mark),
            rest: text(&words[at + n..stop]),
            version: version(stop),
        };
    }
    let is_year = |i: &usize| {
        // Without such words, a number may be anything.
        let sure = tag.is_some() || i + 1 == end || words[*i].starts_with(['(', '[']);
        sure && year(words[*i]).is_some()
    };
    let stop = without_soft(0);
    let at = (1..stop).rev().find(is_year);
    let edition: Vec<&str> = words[at.map_or(stop, |at| at + 1)..stop]
        .iter()
        .copied()
        .filter(|w| !is_soft(w))
        .collect();
    let title = text(&words[..at.unwrap_or(stop)]);
    Name {
        title: if title.is_empty() {
            spaced.clone()
        } else {
            title
        },
        year: at.and_then(|at| year(words[at])),
        show: None,
        rest: text(&edition),
        version: version(stop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_for_dots() {
        for (name, is) in [
            (
                "The.Alps.2020.1080p.WEB-DL.DDP5.1.H.264-GRP",
                "The Alps 2020 1080p WEB-DL DDP5.1 H.264-GRP",
            ),
            (
                "Alps.2.2020.TrueHD.7.1.Atmos",
                "Alps 2 2020 TrueHD 7.1 Atmos",
            ),
            ("A.L.P.S.S01E02.Go...", "A.L.P.S S01E02 Go"),
            ("01_intro", "01 intro"),
            ("Mr. Alps vol.2", "Mr. Alps vol.2"),
            ("Up. S.W.A.T. 5.1 1080p", "Up. S.W.A.T. 5.1 1080p"),
            (
                "The High Alps.2020.1080p.WEB-DL.DDP5.1.H.264-GRP",
                "The High Alps 2020 1080p WEB-DL DDP5.1 H.264-GRP",
            ),
            (
                "The.Alps.S03E10.Up.the Hill.1080p",
                "The Alps S03E10 Up the Hill 1080p",
            ),
            ("...", "..."),
            ("Älps.été", "Älps été"),
        ] {
            assert_eq!(readable(name), is, "{name}");
        }
    }

    #[test]
    fn films() {
        for (name, title, year, rest) in [
            (
                "The.Alps.2020.1080p.WEB-DL.H.264-GRP",
                "The Alps",
                Some(2020),
                "",
            ),
            (
                "Alps 2049 2017 Hybrid Theatrical Cut Repack 2160p WEB-DL",
                "Alps 2049",
                Some(2017),
                "Theatrical Cut",
            ),
            (
                "The Alps - First Steps (2025) (2160p WEB-DL H265 - GRP)",
                "The Alps - First Steps",
                Some(2025),
                "",
            ),
            ("1917.2019.1080p.BluRay.x264-GRP", "1917", Some(2019), ""),
            (
                "Alps.2.Migration.2026.HDR.2160p.WEB.h265-GRP",
                "Alps 2 Migration",
                Some(2026),
                "",
            ),
            ("Alps.2020", "Alps", Some(2020), ""),
            ("Alps 2022.1080p.WEB-DL", "Alps", Some(2022), ""),
            ("Alps (2022 BD) 1080p", "Alps", Some(2022), ""),
            ("Alps.2024.MA.WEB-DL.2160p", "Alps", Some(2024), ""),
            ("Ma.2019.1080p", "Ma", Some(2019), ""),
            ("Open Season 2006 1080p", "Open Season", Some(2006), ""),
            ("Live.from.E3.2019.1080p", "Live from E3", Some(2019), ""),
            (
                "Holiday 2019 at the beach",
                "Holiday 2019 at the beach",
                None,
                "",
            ),
            (
                "Charlotte's Web 2006 720p",
                "Charlotte's Web",
                Some(2006),
                "",
            ),
            ("2160p", "2160p", None, ""),
            ("", "", None, ""),
        ] {
            let n = parse(name);
            assert_eq!(
                (&*n.title, n.year, &*n.rest, n.show),
                (title, year, rest, None),
                "{name}"
            );
        }
        let version = parse("Alps (2025) (2160p WEB-DL - GRP)").version;
        assert_eq!(version, "2160p WEB-DL - GRP");
    }

    #[test]
    fn shows() {
        // The show, its year, the season, the episode, and its title.
        for (name, is) in [
            (
                "The.Alps.S05E03.High.Up.1080p.Hybrid.WEB-DL",
                "The Alps||5|S05E03|High Up",
            ),
            (
                "The.Alps.S05E03.High.Up.2160p.REPACK.WEB-DL",
                "The Alps||5|S05E03|High Up",
            ),
            (
                "The.Alps.S05E03.High.Up.REPACK.2160p.WEB-DL",
                "The Alps||5|S05E03|High Up",
            ),
            ("The.Alps.S02.DV.HDR.2160p.WEB-DL", "The Alps||2||"),
            (
                "Alps - High (2022) S03E08 (2160p WEB-DL - GRP)",
                "Alps - High|2022|3|S03E08|",
            ),
            ("Alps.2005.S00E163.Wild.2160p", "Alps|2005|0|S00E163|Wild"),
            ("1923.S01E01.1080p", "1923||1|S01E01|"),
            ("The.100.S01.1080p", "The 100||1||"),
            ("Alps.S01E01E02.720p", "Alps||1|S01E01-E02|"),
            ("Alps S01E01-03 Up", "Alps||1|S01E01-E03|Up"),
            ("Alps.S01E01-2HD", "Alps||1|S01E01|"),
            ("Alps S01 E02 Up", "Alps||1|S01E02|Up"),
            ("Alps.S01-S03.1080p", "Alps||||"),
            ("Alps 1x02 - Up", "Alps||1|S01E02|Up"),
            ("Alps Season 1 - Episode 2", "Alps||1|S01E02|"),
            ("Season 2", "||2||"),
            ("Alps Season 1-2-3 Complete x264-GRP", "Alps||||"),
            ("Alps Seasons 1-7 720p", "Alps||||"),
            (
                "Alps s07extra01 - The End Season Seven NTSC DVD x264",
                "Alps||7||The End Season Seven",
            ),
            ("The Alps E1  1080p Remux", "The Alps|||E01|"),
            ("E01. High Up", "|||E01|High Up"),
            ("Alps.2022.E02.Up.2160p", "Alps|2022||E02|Up"),
            (
                "Alps.Tonight.2026.01.31.Guest.720p.HDTV",
                "Alps Tonight||2026|2026-01-31|Guest",
            ),
            ("Alps 2026-01-31", "Alps||2026|2026-01-31|"),
        ] {
            let n = parse(name);
            let m = n.show.unwrap_or_else(|| panic!("{name}"));
            let year = n.year.map_or(String::new(), |y| y.to_string());
            let season = m.season.map_or(String::new(), |s| s.to_string());
            let episode = m.episode.unwrap_or_default();
            let got = [n.title, year, season, episode, n.rest].join("|");
            assert_eq!(got, is, "{name}");
        }
        for no in [
            "S1m0ne 2002 1080p",
            "Alps 1920x1080",
            "Apollo S4",
            "Star Alps Episode III 2010 1080i",
        ] {
            assert_eq!(parse(no).show, None, "{no}");
        }
    }
}
