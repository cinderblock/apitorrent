//! What a release's name says about the episode in it, and the name for a pack of several.
//!
//! Understood: `Show.S01E05.Title.1080p.WEB-DL.H264-GROUP` (also `S01E05E06`, `S01E05-E07`,
//! and with spaces or underscores), `Show 1x05`, and `[Group] Show - 05 [1080p]`.

use std::sync::LazyLock;

use regex::Regex;

/// More than this in one name is a misread number.
const MAX_SPAN: u32 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Episode {
    /// `None` where the name only numbers the episodes.
    pub season: Option<u32>,
    /// In order, never empty.
    pub episodes: Vec<u32>,
    /// How often it was fixed (PROPER, REPACK, `v2`).
    pub revision: u32,
    /// What the releases of one season have in common.
    pub key: Key,
    /// The name up to where the episode is given, with the separator.
    head: String,
    /// What follows it.
    tail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    /// Lowercase words.
    show: String,
    season: Option<u32>,
    resolution: Option<String>,
    source: Option<&'static str>,
    group: Option<String>,
}

impl Episode {
    /// The name up to where the episode is given, with the separator.
    pub(crate) fn head(&self) -> &str {
        &self.head
    }
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static SEASON_EPISODE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[^a-z0-9])(s(\d{1,3})[ ._-]?e(\d{1,4}))"));
static CROSS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[^a-z0-9])((\d{1,2})x(\d{2,3}))(?:[^a-z0-9]|$)"));
static NUMBERED: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^(\[[^\]]+\][ _]*.+?[ _]+-[ _]+)(\d{1,4})(?:v(\d))?(?:[ _.\[(]|$)"));
static MORE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^([ ._]?-?[ ._]?)e(\d{1,4})"));
static UP_TO: LazyLock<Regex> = LazyLock::new(|| re(r"^-(\d{1,3})(?:[^a-zA-Z0-9]|$)"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^v(\d)(?:[^a-z0-9]|$)"));
static RESOLUTION: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)(?:^|[^a-z0-9])(\d{3,4}[pi]|4k)(?:[^a-z0-9]|$)"));
static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)(?:^|[^a-z0-9])(?:(web(?:[ ._-]?dl|[ ._-]?rip)?)|(blu[ ._-]?ray|b[dr]rip|bdremux)|([hp]dtv)|(dvd(?:rip)?))(?:[^a-z0-9]|$)",
    )
});
static GROUP: LazyLock<Regex> = LazyLock::new(|| re(r"-([A-Za-z0-9]{2,})(?:[ ._]?\[[^\]]*\])?$"));
static CHECKSUM: LazyLock<Regex> = LazyLock::new(|| re(r"[ _.]?\[[0-9A-Fa-f]{8}\]"));

/// Endings of the files that come as single-file torrents, which name the torrent.
const MEDIA: [&str; 11] = [
    ".mkv", ".mp4", ".avi", ".m4v", ".ts", ".m2ts", ".mov", ".wmv", ".webm", ".mpg", ".mpeg",
];

pub(crate) fn without_ending(name: &str) -> &str {
    MEDIA
        .iter()
        .find_map(|ending| {
            let at = name.len().checked_sub(ending.len())?;
            name.get(at..)?
                .eq_ignore_ascii_case(ending)
                .then(|| &name[..at])
        })
        .unwrap_or(name)
}

fn words(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_revision(word: &str) -> bool {
    ["proper", "repack", "rerip", "real", "repack2", "proper2"]
        .iter()
        .any(|r| word.eq_ignore_ascii_case(r))
}

/// The words of a name's end, each with where it starts.
fn tokens(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (matches!(c, ' ' | '.' | '_'), start) {
            (true, Some(s)) => {
                out.push((s, &text[s..i]));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, &text[s..]));
    }
    out
}

fn source(tail: &str) -> Option<&'static str> {
    let found = SOURCE.captures(tail)?;
    ["web", "bluray", "hdtv", "dvd"]
        .into_iter()
        .enumerate()
        .find_map(|(i, name)| found.get(i + 1).map(|_| name))
}

/// The episode numbers after the first: `E06`, `-E07`, or `-07`. Moves `rest` past them.
fn more_episodes(first: u32, rest: &mut &str) -> Vec<u32> {
    let mut episodes = vec![first];
    loop {
        let last = *episodes.last().expect("never empty");
        let (number, used, range) = if let Some(c) = MORE.captures(rest) {
            let range = c[1].contains('-');
            (c[2].parse().unwrap_or(0), c[0].len(), range)
        } else if let Some(c) = UP_TO.captures(rest) {
            (c[1].parse().unwrap_or(0), 1 + c[1].len(), true)
        } else {
            return episodes;
        };
        // `S01E05-03` and the like: not an episode.
        if number <= last || number - last > MAX_SPAN {
            return episodes;
        }
        if range {
            episodes.extend(last + 1..=number);
        } else {
            episodes.push(number);
        }
        *rest = &rest[used..];
    }
}

pub(crate) fn parse(name: &str) -> Option<Episode> {
    let name = without_ending(name.trim());
    let (head, season, episodes, version, tail, leading_group) =
        if let Some(c) = SEASON_EPISODE.captures(name) {
            let mark = c.get(1).expect("always there");
            let mut rest = &name[mark.end()..];
            let episodes = more_episodes(c[3].parse().ok()?, &mut rest);
            (
                &name[..mark.start()],
                Some(c[2].parse().ok()?),
                episodes,
                None,
                rest,
                None,
            )
        } else if let Some(c) = CROSS.captures(name) {
            let mark = c.get(1).expect("always there");
            (
                &name[..mark.start()],
                Some(c[2].parse().ok()?),
                vec![c[3].parse().ok()?],
                None,
                &name[mark.end()..],
                None,
            )
        } else {
            let c = NUMBERED.captures(name)?;
            let head = c.get(1).expect("always there").as_str();
            let end = c.get(3).or(c.get(2)).expect("always there").end();
            (
                head,
                None,
                vec![c[2].parse().ok()?],
                c.get(3).and_then(|v| v.as_str().parse::<u32>().ok()),
                &name[end..],
                head.split_once(']').map(|(g, _)| g.trim_start_matches('[')),
            )
        };
    let (version, tail) = match VERSION.captures(tail) {
        Some(v) if version.is_none() => (v[1].parse().ok(), &tail[1 + v[1].len()..]),
        _ => (version, tail),
    };
    let fixes = tokens(tail).iter().filter(|(_, w)| is_revision(w)).count();
    let resolution = RESOLUTION
        .captures(tail)
        .map(|c| c[1].to_lowercase().replace("4k", "2160p"));
    let source = source(tail);
    // Without either, what follows the last dash is as likely part of the title.
    let group = leading_group.map(str::to_lowercase).or_else(|| {
        (resolution.is_some() || source.is_some())
            .then(|| GROUP.captures(tail))
            .flatten()
            .map(|c| c[1].to_lowercase())
            .filter(|g| !matches!(g.as_str(), "dl" | "ray" | "rip"))
    });
    // `S01E05` of nothing can't be told from another show's.
    let show = words(head);
    if show.is_empty() {
        return None;
    }
    Some(Episode {
        season,
        episodes,
        revision: version.unwrap_or(1).saturating_sub(1) + u32::try_from(fixes).unwrap_or(0),
        key: Key {
            show,
            season,
            resolution,
            source,
            group,
        },
        head: head.to_owned(),
        tail: tail.to_owned(),
    })
}

/// Whether they are all episodes of one show, whichever seasons and releases.
fn one_show(all: &[&Episode]) -> bool {
    all.windows(2).all(|w| w[0].key.show == w[1].key.show)
}

/// What the names end in alike, as the least fixed one spells it: episode titles differ,
/// the quality and the group don't.
fn common_tail(all: &[&Episode]) -> String {
    let Some(base) = all.iter().min_by_key(|e| e.revision) else {
        return String::new();
    };
    let tail = CHECKSUM.replace_all(&base.tail, "").into_owned();
    let plain = |text: &str| -> Vec<String> {
        let text = CHECKSUM.replace_all(text, "").into_owned();
        tokens(&text)
            .into_iter()
            .filter(|(_, w)| !is_revision(w))
            .map(|(_, w)| w.to_lowercase())
            .collect()
    };
    let base_words = plain(&tail);
    let mut same = base_words.len();
    for e in all {
        let other = plain(&e.tail);
        same = base_words
            .iter()
            .rev()
            .zip(other.iter().rev())
            .take(same)
            .take_while(|(a, b)| a == b)
            .count();
    }
    let all_tokens = tokens(&tail);
    let mut kept: Vec<(usize, &str)> = all_tokens
        .into_iter()
        .filter(|(_, w)| !is_revision(w))
        .collect();
    kept.drain(..kept.len() - same);
    // The dash before a title that went.
    let start = kept
        .iter()
        .find(|(_, w)| w.chars().any(char::is_alphanumeric))
        .map(|(at, _)| *at);
    let Some(start) = start else {
        return String::new();
    };
    // Fixes inside the common part (all of them were fixed) go as well.
    let mut out = String::new();
    let mut from = start;
    for (at, w) in tokens(&tail).into_iter().filter(|(at, _)| *at >= start) {
        if is_revision(w) {
            out.push_str(&tail[from..at]);
            from = (at + w.len() + 1).min(tail.len());
        }
    }
    out.push_str(&tail[from..]);
    out
}

/// The name for a pack of these episodes; `None` when they aren't of one show.
pub(crate) fn pack_name(all: &[&Episode]) -> Option<String> {
    let first = all.first()?;
    if !one_show(all) {
        return None;
    }
    let tail = common_tail(all);
    let seasons: Option<Vec<u32>> = all.iter().map(|e| e.season).collect();
    let mark = if let Some(seasons) = seasons {
        let (low, high) = (seasons.iter().min()?, seasons.iter().max()?);
        if low == high {
            format!("S{low:02}")
        } else {
            format!("S{low:02}-S{high:02}")
        }
    } else {
        let numbers = || all.iter().flat_map(|e| &e.episodes);
        let (low, high) = (numbers().min()?, numbers().max()?);
        format!("{low:02}-{high:02}")
    };
    let separator = if first.head.contains(' ') || !first.head.contains('.') {
        " "
    } else {
        "."
    };
    let mut name = format!("{}{mark}", first.head);
    if !tail.is_empty() {
        name.push_str(separator);
        name.push_str(&tail);
    }
    Some(name.trim().to_owned())
}

/// What names that aren't episodes start with alike, up to a word's end.
pub(crate) fn common_start(names: &[&str]) -> String {
    let Some((first, others)) = names.split_first() else {
        return String::new();
    };
    let mut end = first.len();
    for other in others {
        end = first
            .char_indices()
            .zip(other.chars())
            .find(|((_, a), b)| a != b)
            .map_or(first.len().min(other.len()), |((i, _), _)| i)
            .min(end);
    }
    let boundary = |c: char| !c.is_alphanumeric();
    // Not half a word.
    let cut_word = names.iter().any(|n| {
        n.get(end..)
            .and_then(|r| r.chars().next())
            .is_some_and(char::is_alphanumeric)
    });
    let mut start = &first[..end];
    if cut_word {
        start = &start[..start.rfind(boundary).unwrap_or(0)];
    }
    let start = start.trim_end_matches(|c: char| boundary(c) && c != ')' && c != ']');
    if start.chars().filter(|c| c.is_alphanumeric()).count() < 3 {
        return String::new();
    }
    start.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str) -> (Option<u32>, Vec<u32>) {
        let e = parse(name).unwrap_or_else(|| panic!("not an episode: {name}"));
        (e.season, e.episodes)
    }

    #[test]
    fn episodes_are_read() {
        for (name, season, episodes) in [
            ("Show.S01E05.1080p.WEB-DL-GRP", Some(1), vec![5]),
            ("Show S01E05.mkv", Some(1), vec![5]),
            ("show_name_s2e11_720p", Some(2), vec![11]),
            ("Show - S01E05 - A Title.mp4", Some(1), vec![5]),
            ("Show.S01E05E06.1080p", Some(1), vec![5, 6]),
            ("Show.S01E05-E08.1080p", Some(1), vec![5, 6, 7, 8]),
            ("Show.S01E05-08.1080p", Some(1), vec![5, 6, 7, 8]),
            ("Show.S01E05-1080p.WEB", Some(1), vec![5]),
            ("Show.S01E05-GRP", Some(1), vec![5]),
            ("Show 1x05 Title", Some(1), vec![5]),
            ("[Grp] Show - 05 [1080p].mkv", None, vec![5]),
            (
                "[Grp] Show Two - 105v2 (720p) [ABCD1234].mkv",
                None,
                vec![105],
            ),
        ] {
            assert_eq!(read(name), (season, episodes), "{name}");
        }
        for name in [
            "Show.S01.1080p.WEB-DL-GRP",
            "Film.2024.1080p.BluRay.x264-GRP",
            "Film 1920x1080",
            "S01E05.mkv",
            "ubuntu-26.04-desktop-amd64.iso",
            "",
        ] {
            assert_eq!(parse(name), None, "{name}");
        }
    }

    #[test]
    fn releases_of_one_season_belong_together() {
        let key = |n: &str| parse(n).unwrap().key;
        let one = key("The.Show.S01E01.Pilot.1080p.WEB-DL.H264-GRP.mkv");
        for same in [
            "The.Show.S01E02.1080p.WEB-DL.H264-GRP.mkv",
            "The Show S01E03 REPACK 1080p WEB h264-grp",
            "The.Show.S01E04E05.1080p.WEBRip.x265-GRP[site]",
        ] {
            assert_eq!(key(same), one, "{same}");
        }
        for other in [
            "The.Show.S02E01.1080p.WEB-DL.H264-GRP.mkv",
            "The.Show.S01E02.720p.WEB-DL.H264-GRP.mkv",
            "The.Show.S01E02.1080p.BluRay.H264-GRP.mkv",
            "The.Show.S01E02.1080p.WEB-DL.H264-OTHER.mkv",
            "Show.S01E02.1080p.WEB-DL.H264-GRP.mkv",
        ] {
            assert_ne!(key(other), one, "{other}");
        }
        // A title that ends in a dash and a word names no group.
        assert_eq!(
            key("Show - S01E01 - Spider-Man"),
            key("Show - S01E02 - The End")
        );
        assert_eq!(key("Show.S01E01.1080p.WEB-DL").group, None);
    }

    #[test]
    fn fixes_are_counted() {
        let revision = |n: &str| parse(n).unwrap().revision;
        assert_eq!(revision("Show.S01E01.1080p.WEB-GRP"), 0);
        assert_eq!(revision("Show.S01E01.REPACK.1080p.WEB-GRP"), 1);
        assert_eq!(revision("Show.S01E01.REAL.PROPER.1080p.WEB-GRP"), 2);
        assert_eq!(revision("[Grp] Show - 01v2 [1080p]"), 1);
        assert_eq!(revision("Show.S01E01v2.1080p"), 1);
    }

    #[test]
    fn packs_are_named_after_their_episodes() {
        let name = |names: &[&str]| {
            let all: Vec<_> = names.iter().map(|n| parse(n).unwrap()).collect();
            pack_name(&all.iter().collect::<Vec<_>>())
        };
        assert_eq!(
            name(&[
                "Show.S01E01.Pilot.1080p.WEB-DL.DDP5.1.H.264-GRP.mkv",
                "Show.S01E02.REPACK.The.End.1080p.WEB-DL.DDP5.1.H.264-GRP.mkv",
            ])
            .unwrap(),
            "Show.S01.1080p.WEB-DL.DDP5.1.H.264-GRP"
        );
        // A fix between the words they share.
        assert_eq!(
            name(&[
                "Show.S01E01.1080p.REPACK.WEB.H264-GRP",
                "Show.S01E02.1080p.WEB.H264-GRP",
            ])
            .unwrap(),
            "Show.S01.1080p.WEB.H264-GRP"
        );
        assert_eq!(
            name(&[
                "Show.S01E01.1080p.REPACK.WEB.H264-GRP",
                "Show.S01E02.1080p.REPACK.WEB.H264-GRP",
            ])
            .unwrap(),
            "Show.S01.1080p.WEB.H264-GRP"
        );
        assert_eq!(
            name(&[
                "Show Name - S02E01 - First - 720p.mkv",
                "Show Name - S02E02 - Second - 720p.mkv",
            ])
            .unwrap(),
            "Show Name - S02 720p"
        );
        assert_eq!(
            name(&["Show.S01E01.mkv", "Show.S02E01.mkv"]).unwrap(),
            "Show.S01-S02"
        );
        assert_eq!(name(&["Show 1x01", "Show 1x02"]).unwrap(), "Show S01");
        assert_eq!(
            name(&[
                "[Grp] Show - 01 [1080p][ABCD1234].mkv",
                "[Grp] Show - 12v2 [1080p][00FF1234].mkv",
            ])
            .unwrap(),
            "[Grp] Show - 01-12 [1080p]"
        );
        assert_eq!(name(&["Show.S01E01", "Other.S01E02"]), None);
    }

    #[test]
    fn other_packs_are_named_after_what_they_share() {
        assert_eq!(
            common_start(&["Film Series 1 (2001)", "Film Series 2 (2004)"]),
            "Film Series"
        );
        assert_eq!(common_start(&["Filmed", "Films"]), "");
        assert_eq!(common_start(&["Band - One", "Band - Other"]), "Band");
        assert_eq!(common_start(&["Été 1", "Été 2"]), "Été");
        assert_eq!(common_start(&["a", "b"]), "");
        assert_eq!(common_start(&["Same", "Same"]), "Same");
    }
}
