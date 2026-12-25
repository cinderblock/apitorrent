//! Files new torrents leave out (see [`SkipFiles`]): which pattern skips which file. Applied
//! once, when a torrent's files are first known; its file priorities are its own from then on.

use apitorrent_metainfo::Torrent;
use apitorrent_text::{Text, text};
use apitorrent_types::files::SkipFiles;

use crate::Core;
use crate::automation::matcher::FileGlob;

/// The most patterns there can be: every file of every new torrent is held against them.
const MAX_PATTERNS: usize = 500;

/// Reject patterns that can't be used.
pub(crate) fn validate(s: &SkipFiles) -> Result<(), Text> {
    if s.patterns.len() > MAX_PATTERNS {
        return Err(text!(
            "at most {most} patterns can skip files",
            most = MAX_PATTERNS
        ));
    }
    for p in &s.patterns {
        if p.trim().is_empty() {
            return Err(text!("a pattern that skips files can't be empty"));
        }
        FileGlob::compile(p).map_err(|e| text!("skipping files"; e))?;
    }
    Ok(())
}

/// The patterns, ready to use.
#[derive(Debug)]
pub(crate) struct Skip(Vec<(String, FileGlob)>);

impl Skip {
    /// `None` when nothing is skipped. A pattern that doesn't compile is left out (they are
    /// checked when saved, so only one stored by another version might not).
    pub fn new(s: &SkipFiles) -> Option<Self> {
        if !s.enabled {
            return None;
        }
        let globs: Vec<_> = s
            .patterns
            .iter()
            .filter_map(|p| match FileGlob::compile(p) {
                Ok(glob) => Some((p.trim().to_owned(), glob)),
                Err(error) => {
                    tracing::warn!(%error, "a pattern that skips files doesn't work");
                    None
                }
            })
            .collect();
        (!globs.is_empty()).then_some(Self(globs))
    }

    /// The first pattern that skips the file at `path`, as the torrent has it.
    pub fn by(&self, path: &str) -> Option<&str> {
        let (pattern, _) = self.0.iter().find(|(_, glob)| glob.is_match(path))?;
        Some(pattern)
    }

    /// Skip the files that match, among those `priorities` has wanted. Returns them, each with
    /// its pattern.
    fn apply(&self, torrent: &Torrent, priorities: &mut [u8]) -> Vec<(u32, String)> {
        let mut skipped = Vec::new();
        for (i, (file, priority)) in torrent.info.files.iter().zip(priorities).enumerate() {
            if file.is_pad() || *priority == 0 {
                continue;
            }
            if let Some(pattern) = self.by(&file.display_path()) {
                *priority = 0;
                skipped.push((u32::try_from(i).expect("fits"), pattern.to_owned()));
            }
        }
        skipped
    }
}

/// Whether nothing is left of a torrent some of whose files were `skipped`.
pub(crate) fn nothing_left(
    torrent: &Torrent,
    priorities: &[u8],
    skipped: &[(u32, String)],
) -> bool {
    !skipped.is_empty()
        && torrent
            .info
            .files
            .iter()
            .zip(priorities)
            .all(|(f, &p)| p == 0 || f.is_pad())
}

impl Core {
    /// Skip a new torrent's files as the settings say. `wanted` is what its request says about
    /// that, and `chosen` whether the priorities are somebody's choice.
    pub(crate) fn skip_files(
        &self,
        torrent: &Torrent,
        wanted: Option<bool>,
        chosen: bool,
        priorities: &mut [u8],
    ) -> Vec<(u32, String)> {
        if !wanted.unwrap_or(!chosen) {
            return Vec::new();
        }
        let skip = Skip::new(&self.settings().skip_files);
        let skipped = skip.map_or_else(Vec::new, |s| s.apply(torrent, priorities));
        if !skipped.is_empty() {
            tracing::info!(
                name = %torrent.info.name,
                skipped = skipped.len(),
                nothing_left = nothing_left(torrent, priorities, &skipped),
                "files match the patterns to skip"
            );
        }
        skipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apitorrent_metainfo::{FileSource, TorrentBuilder, Version};

    fn setting(patterns: &[&str]) -> SkipFiles {
        SkipFiles {
            enabled: true,
            patterns: patterns.iter().map(|&p| p.to_owned()).collect(),
        }
    }

    fn torrent() -> Torrent {
        let file = |path: &[&str]| FileSource::from_bytes(path, vec![1; 100]);
        let bytes = TorrentBuilder::new("Show", Version::V1)
            .piece_length(16 * 1024)
            .file(file(&["a.mkv"]))
            .file(file(&["info.NFO"]))
            .file(file(&["Sample", "a.mkv"]))
            .build()
            .unwrap();
        Torrent::from_bytes(&bytes).unwrap()
    }

    #[test]
    fn each_skipped_file_has_its_pattern() {
        let t = torrent();
        let skip = Skip::new(&setting(&["*.nfo", "**/Sample/**"])).unwrap();
        let mut priorities = vec![4; 3];
        let skipped = skip.apply(&t, &mut priorities);
        assert_eq!(priorities, [4, 0, 0]);
        assert_eq!(
            skipped,
            [(1, "*.nfo".to_owned()), (2, "**/Sample/**".to_owned())]
        );
        assert!(!nothing_left(&t, &priorities, &skipped));
    }

    #[test]
    fn files_already_left_out_arent_the_patterns_doing() {
        let t = torrent();
        let skip = Skip::new(&setting(&["*.nfo"])).unwrap();
        let mut priorities = vec![7, 0, 1];
        assert_eq!(skip.apply(&t, &mut priorities), []);
        assert_eq!(priorities, [7, 0, 1]);
        assert!(!nothing_left(&t, &[0, 0, 0], &[]));
    }

    #[test]
    fn off_or_empty_skips_nothing() {
        let off = SkipFiles {
            enabled: false,
            ..setting(&["*"])
        };
        assert!(Skip::new(&off).is_none());
        assert!(Skip::new(&setting(&[])).is_none());
    }

    #[test]
    fn patterns_are_checked() {
        assert!(validate(&setting(&["*.nfo", "**/Sample/**"])).is_ok());
        assert!(validate(&setting(&[" "])).is_err());
        assert!(validate(&setting(&["[a"])).is_err());
    }
}
