//! Which of a torrent's files are archives, and which of them belong together.

use std::collections::{BTreeMap, HashSet};

/// The format of an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Rar,
    Zip,
    SevenZip,
    /// Read in place, but not unpacked to a copy.
    Tar,
}

impl Kind {
    fn ending(self) -> &'static str {
        match self {
            Self::Rar => "rar",
            Self::Zip => "zip",
            Self::SevenZip => "7z",
            Self::Tar => "tar",
        }
    }

    /// Whether it can be unpacked to a copy.
    pub fn unpacks(self) -> bool {
        self != Self::Tar
    }
}

/// One file of a torrent.
#[derive(Debug, Clone, Copy)]
pub struct Listed<'a> {
    /// Its path in the torrent, with `/`.
    pub path: &'a str,
    /// Whether it was downloaded in full.
    pub here: bool,
}

/// An archive, with all its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub kind: Kind,
    /// The path of its first part.
    pub path: String,
    /// The path of the folder its files go to: the archive's own, without the ending. No
    /// file or folder of the torrent is there.
    pub folder: String,
    /// Its parts in order, as positions in the list that was searched.
    pub parts: Vec<usize>,
    /// How many of those, from the first on, are here without a gap.
    pub usable: usize,
    /// Why it can't be unpacked, when the names of its parts already tell.
    pub problem: Option<Problem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// This part isn't in the torrent, or wasn't downloaded.
    Missing(String),
    /// A ZIP archive split into `.z01`, `.z02`, and so on.
    SplitZip,
}

/// How the parts of an archive are named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Naming {
    /// `name.part1.rar`, `name.part2.rar`, …
    RarPart,
    /// `name.rar`, `name.r00`, `name.r01`, …
    RarOld,
    /// `name.zip`, with `name.z01` and so on before it when it is split.
    Zip,
    /// `name.zip.001`, …
    ZipCut,
    /// `name.7z`
    SevenZip,
    /// `name.7z.001`, …
    SevenZipCut,
    /// `name.tar`
    Tar,
}

/// The part a file name stands for.
struct Part<'a> {
    naming: Naming,
    /// The name without what makes it a part.
    stem: &'a str,
    /// Counted from 0. The `.zip` of a split ZIP is 0, though it comes last.
    index: usize,
    /// The digits of the number, for the names of its neighbours.
    width: usize,
}

fn strip_ending<'a>(name: &'a str, ending: &str) -> Option<&'a str> {
    let at = name.len().checked_sub(ending.len())?;
    let (stem, end) = name.split_at_checked(at)?;
    end.eq_ignore_ascii_case(ending).then_some(stem)
}

fn number(digits: &str) -> Option<usize> {
    if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn parse(name: &str) -> Option<Part<'_>> {
    // `.zip` alone is a hidden file, not an archive.
    parse_any(name).filter(|p| !p.stem.is_empty())
}

fn parse_any(name: &str) -> Option<Part<'_>> {
    let part = |naming, stem, index, width| {
        Some(Part {
            naming,
            stem,
            index,
            width,
        })
    };
    if let Some(stem) = strip_ending(name, ".rar") {
        let numbered = stem.rsplit_once('.').and_then(|(stem, tag)| {
            let (word, digits) = tag.split_at_checked(4)?;
            let n = number(digits).filter(|_| word.eq_ignore_ascii_case("part"))?;
            Some((stem, n.checked_sub(1)?, digits.len()))
        });
        return match numbered {
            Some((stem, index, width)) => part(Naming::RarPart, stem, index, width),
            None => part(Naming::RarOld, stem, 0, 0),
        };
    }
    if let Some(stem) = strip_ending(name, ".zip") {
        return part(Naming::Zip, stem, 0, 0);
    }
    if let Some(stem) = strip_ending(name, ".7z") {
        return part(Naming::SevenZip, stem, 0, 0);
    }
    if let Some(stem) = strip_ending(name, ".tar") {
        return part(Naming::Tar, stem, 0, 0);
    }
    let (stem, end) = name.rsplit_once('.')?;
    if end.len() < 3 {
        return None;
    }
    if let Some(n) = number(end) {
        let index = n.checked_sub(1)?;
        return match strip_ending(stem, ".7z") {
            Some(stem) => part(Naming::SevenZipCut, stem, index, end.len()),
            None => part(
                Naming::ZipCut,
                strip_ending(stem, ".zip")?,
                index,
                end.len(),
            ),
        };
    }
    let letter = end.bytes().next()?.to_ascii_lowercase();
    let n = number(end.get(1..)?).filter(|_| end.len() == 3)?;
    match letter {
        b'z' if n > 0 => part(Naming::Zip, stem, n, 2),
        b'r'..=b'y' => part(
            Naming::RarOld,
            stem,
            usize::from(letter - b'r') * 100 + n + 1,
            2,
        ),
        _ => None,
    }
}

/// The name of part `index`, for one that isn't there.
fn part_name(naming: Naming, stem: &str, index: usize, width: usize) -> String {
    match naming {
        Naming::RarPart => format!("{stem}.part{:0width$}.rar", index + 1),
        Naming::RarOld => {
            let n = index.saturating_sub(1);
            let letter = char::from(b"rstuvwxy"[(n / 100).min(7)]);
            format!("{stem}.{letter}{:02}", n % 100)
        }
        Naming::ZipCut => format!("{stem}.zip.{:0width$}", index + 1),
        Naming::SevenZipCut => format!("{stem}.7z.{:0width$}", index + 1),
        Naming::Zip => format!("{stem}.zip"),
        Naming::SevenZip => format!("{stem}.7z"),
        Naming::Tar => format!("{stem}.tar"),
    }
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// The archives among `files`. One whose first part wasn't downloaded is left out: the person
/// didn't want it.
pub fn find(files: &[Listed<'_>]) -> Vec<Found> {
    // By folder, name without case, and naming: each part's number and position.
    let mut groups: BTreeMap<(&str, String, Naming), BTreeMap<usize, usize>> = BTreeMap::new();
    for (at, file) in files.iter().enumerate() {
        let (dir, name) = split(file.path);
        if let Some(part) = parse(name) {
            groups
                .entry((dir, part.stem.to_lowercase(), part.naming))
                .or_default()
                .entry(part.index)
                .or_insert(at);
        }
    }
    let mut found: Vec<Found> = groups
        .into_iter()
        .filter_map(|((dir, _, naming), parts)| one(files, dir, naming, parts))
        .collect();
    found.sort_by_key(|f| f.parts[0]);

    // Every file and folder of the torrent, so that nothing is unpacked where one is.
    let mut taken: HashSet<String> = HashSet::new();
    for file in files {
        let mut path = file.path;
        while taken.insert(path.to_lowercase()) && path.contains('/') {
            path = split(path).0;
        }
    }
    for f in &mut found {
        let base = std::mem::take(&mut f.folder);
        let mut folder = base.clone();
        let mut n = 1;
        while !taken.insert(folder.to_lowercase()) {
            folder = match n {
                1 => format!("{base} ({})", f.kind.ending()),
                n => format!("{base} ({} {n})", f.kind.ending()),
            };
            n += 1;
        }
        f.folder = folder;
    }
    found
}

fn one(
    files: &[Listed<'_>],
    dir: &str,
    naming: Naming,
    parts: BTreeMap<usize, usize>,
) -> Option<Found> {
    let first = &files[*parts.get(&0)?];
    if !first.here {
        return None;
    }
    let Part { stem, width, .. } = parse(split(first.path).1)?;
    let last = *parts.keys().next_back()?;
    let kind = match naming {
        Naming::RarPart | Naming::RarOld => Kind::Rar,
        Naming::Zip | Naming::ZipCut => Kind::Zip,
        Naming::SevenZip | Naming::SevenZipCut => Kind::SevenZip,
        Naming::Tar => Kind::Tar,
    };
    let problem = if naming == Naming::Zip && last > 0 {
        Some(Problem::SplitZip)
    } else {
        (0..=last)
            .find(|i| !parts.get(i).is_some_and(|&at| files[at].here))
            .map(|i| match parts.get(&i) {
                Some(&at) => split(files[at].path).1.to_owned(),
                None => part_name(naming, stem, i, width),
            })
            .map(Problem::Missing)
    };
    let usable = (0..=last)
        .take_while(|i| parts.get(i).is_some_and(|&at| files[at].here))
        .count();
    // Windows drops spaces and dots at the end of a name.
    let stem = match stem.trim_end_matches([' ', '.']) {
        "" => "archive",
        stem => stem,
    };
    Some(Found {
        kind,
        path: first.path.to_owned(),
        folder: if dir.is_empty() {
            stem.to_owned()
        } else {
            format!("{dir}/{stem}")
        },
        parts: parts.into_values().collect(),
        usable,
        problem,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed<'a>(paths: &[&'a str]) -> Vec<Listed<'a>> {
        paths
            .iter()
            .map(|path| Listed { path, here: true })
            .collect()
    }

    fn all(paths: &[&str]) -> Vec<Found> {
        find(&listed(paths))
    }

    #[allow(clippy::unnecessary_wraps)] // compared with `Found::problem`
    fn missing(name: &str) -> Option<Problem> {
        Some(Problem::Missing(name.to_owned()))
    }

    #[test]
    fn parts_belong_together() {
        let found = all(&[
            "Show/show.r00",
            "Show/show.r01",
            "Show/show.rar",
            "Show/show.nfo",
            "Show/Subs/subs.part02.rar",
            "Show/Subs/subs.part01.rar",
            "Show/disc.7z.002",
            "Show/disc.7z.001",
            "Show/extras.ZIP",
            "Show/book.cbz",
            "Show/.zip",
            "Show/photos.tar",
        ]);
        let short: Vec<_> = found
            .iter()
            .map(|f| (f.path.as_str(), f.folder.as_str(), f.parts.clone()))
            .collect();
        assert_eq!(
            short,
            [
                ("Show/show.rar", "Show/show", vec![2, 0, 1]),
                ("Show/Subs/subs.part01.rar", "Show/Subs/subs", vec![5, 4]),
                ("Show/disc.7z.001", "Show/disc", vec![7, 6]),
                ("Show/extras.ZIP", "Show/extras", vec![8]),
                ("Show/photos.tar", "Show/photos", vec![11]),
            ]
        );
        assert!(found.iter().all(|f| f.problem.is_none()));
    }

    #[test]
    fn a_missing_part_is_named() {
        let problem = |paths: &[&str]| all(paths)[0].problem.clone();
        assert_eq!(
            problem(&["a.part1.rar", "a.part3.rar"]),
            missing("a.part2.rar")
        );
        assert_eq!(problem(&["a.rar", "a.r00", "a.r02"]), missing("a.r01"));
        assert_eq!(problem(&["a.7z.001", "a.7z.003"]), missing("a.7z.002"));
        assert_eq!(problem(&["a.z01", "a.zip"]), Some(Problem::SplitZip));

        let mut files = listed(&["a.rar", "a.r00"]);
        files[1].here = false;
        assert_eq!(find(&files)[0].problem, missing("a.r00"));
        // Without the first part there is nothing to unpack.
        files[0].here = false;
        assert!(find(&files).is_empty());
    }

    #[test]
    fn past_a_hundred_volumes_the_letter_changes() {
        let mut names = vec!["a.rar".to_owned()];
        names.extend((0..100).map(|n| format!("a.r{n:02}")));
        names.extend((0..5).map(|n| format!("a.s{n:02}")));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let found = all(&names);
        assert_eq!(found[0].parts, (0..106).collect::<Vec<_>>());
        assert_eq!(found[0].problem, None);
        assert_eq!(part_name(Naming::RarOld, "a", 101, 2), "a.s00");
    }

    #[test]
    fn nothing_goes_where_the_torrent_has_something() {
        let found = all(&["T/a.zip", "T/A/readme.txt", "T/b.zip", "T/b.7z", "T/c .zip"]);
        let folders: Vec<_> = found.iter().map(|f| f.folder.as_str()).collect();
        assert_eq!(folders, ["T/a (zip)", "T/b", "T/b (7z)", "T/c"]);
    }
}
