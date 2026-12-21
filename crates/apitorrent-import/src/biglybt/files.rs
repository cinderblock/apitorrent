//! Where a download's files are and what they are called. Every file it renamed, moved, or
//! gave an ending has a link from its usual path to the one it has.

use std::collections::HashMap;
use std::path::Path;

use apitorrent_bencode::Dict;
use apitorrent_metainfo::{FileEntry, Torrent, sanitize::Naming};

use super::{Own, Reader, flag, text};
use crate::ClientTorrent;
use crate::files::Files;
use crate::paths::{has_drive, same_path, split, under};

impl Reader<'_> {
    /// Where its files are, what they are called, and where they go once it finishes.
    pub(super) fn place(
        &self,
        t: &mut ClientTorrent,
        torrent: &Torrent,
        item: &Dict<'_>,
        own: &Own<'_, '_>,
    ) {
        let Some(mut save) = text(item, b"save_dir") else {
            return;
        };
        let files = &torrent.info.files;
        let mut names = usual_names(torrent, &save, text(item, b"save_file").as_deref());
        let single = torrent.info.is_single_file();
        let skipped = |t: &ClientTorrent, i: usize| {
            t.file_priorities
                .as_ref()
                .is_some_and(|p| p.get(i) == Some(&0))
        };
        let mut elsewhere = 0u32;
        for (i, target) in links(own, &save, &names) {
            let Some(name) = names.get_mut(i) else {
                continue;
            };
            if single {
                let (folder, file) = split(&target);
                file.clone_into(name);
                folder.clone_into(&mut save);
            } else if let Some(rest) = under(&save, &target) {
                *name = rest;
            } else if !skipped(t, i) {
                elsewhere += 1;
            }
        }
        unmarked(&self.install.files, t, own, &save, files, &mut names);
        for (i, (name, f)) in names.iter().zip(files).enumerate() {
            if !f.is_pad() && *name != f.path.join("/") {
                t.renamed.insert(i, name.clone());
            }
        }
        t.save_path = Some(save.clone());

        let reordered = !t.complete()
            && stored(own).any(|(i, how)| matches!(how, 'R' | 'X' | 'C') && !skipped(t, i));
        if elsewhere > 0 {
            t.not_carried.push(format!(
                "{elsewhere} of its files {} in a folder apart from the others, so it comes in \
                 paused",
                if elsewhere == 1 { "is" } else { "are" }
            ));
        }
        if reordered {
            t.not_carried.push(
                "the pieces it has: their order in its files is the client's own until it \
                 finishes, so it comes in paused"
                    .to_owned(),
            );
        }
        if elsewhere > 0 || reordered {
            // They would look missing or wrong here, and be fetched again.
            t.paused = true;
            t.pieces = None;
        }
        let compact: Vec<usize> = stored(own)
            .filter(|(_, how)| matches!(how, 'C' | 'X'))
            .map(|(i, _)| i)
            .collect();
        let gone: Vec<usize> = (0..files.len())
            .filter(|&i| skipped(t, i) && !files[i].is_pad())
            .filter(|i| {
                compact.contains(i)
                    || !self
                        .install
                        .files
                        .exists(&Path::new(&save).join(&names[*i]))
            })
            .collect();
        for i in gone {
            forget(t, &files[i], torrent.info.piece_length);
        }
        if !t.complete() && !own.has(flag::NO_MOVE | flag::MOVED) {
            t.move_completed = own
                .text(b"moc.dir")
                .or_else(|| {
                    self.tags
                        .of(&t.id)
                        .find_map(|tag| tag.move_completed.clone())
                })
                .or_else(|| self.settings.move_completed(&save))
                .filter(|to| !same_path(to, &save));
        }
    }
}

/// Each file's path under the save path as the client makes it, before any link.
fn usual_names(torrent: &Torrent, save: &str, root: Option<&str>) -> Vec<String> {
    let windows = has_drive(save) || save.starts_with(r"\\");
    let files = &torrent.info.files;
    let verbatim = torrent
        .info
        .paths(Naming::Verbatim)
        .ok()
        .filter(|v| v.len() == files.len());
    files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let mut parts: Vec<String> = f
                .path
                .iter()
                .enumerate()
                .map(|(j, safe)| {
                    verbatim
                        .as_ref()
                        .and_then(|v| v[i].get(j))
                        .and_then(|raw| component(raw, windows))
                        .unwrap_or_else(|| safe.clone())
                })
                .collect();
            if let (Some(root), Some(first)) = (root, parts.first_mut()) {
                root.clone_into(first);
            }
            parts.join("/")
        })
        .collect()
}

/// A name in a torrent as the client writes it; `None` for one that can't be a name.
fn component(raw: &str, windows: bool) -> Option<String> {
    let name: String = raw
        .chars()
        .map(|c| match c {
            '"' => '\'',
            '\\' | '/' | ':' | '?' | '*' | '<' | '>' | '|' if windows => '_',
            c => c,
        })
        .collect();
    let bad = matches!(name.as_str(), "" | "." | "..")
        || name.contains(|c: char| c == '/' || c.is_control() || c == char::REPLACEMENT_CHARACTER);
    (!bad).then_some(name)
}

/// The files with a link, by index, and where each is. They are kept as the index, the usual
/// path, and the other one, with a line for each; the index can be missing.
fn links(own: &Own<'_, '_>, save: &str, names: &[String]) -> HashMap<usize, String> {
    let plain = |path: &str| path.replace('\\', "/");
    let usual = |from: &str| {
        let from = plain(from);
        let save = plain(save);
        let save = save.trim_end_matches('/');
        names
            .iter()
            .position(|n| from.strip_prefix(save).and_then(|r| r.strip_prefix('/')) == Some(n))
    };
    own.texts(b"filelinks2")
        .unwrap_or_default()
        .iter()
        .filter_map(|link| {
            let mut parts = link.split('\n');
            let (index, from) = (parts.next()?, parts.next()?);
            let to = parts.next().filter(|to| !to.is_empty())?;
            let index = index.parse().ok().or_else(|| usual(from))?;
            Some((index, to.to_owned()))
        })
        .collect()
}

/// How each file is kept: `L` as it is, `C` only the parts that other files need, `R` in the
/// order the pieces came, `X` both.
fn stored<'r>(own: &'r Own<'_, '_>) -> impl Iterator<Item = (usize, char)> + 'r {
    own.texts(b"storetypes")
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter_map(|(i, how)| Some((i, how.chars().next()?)))
}

/// Take the ending of unfinished files off those that no longer have it, and say what it is
/// when others do.
fn unmarked(
    on: &Files,
    t: &mut ClientTorrent,
    own: &Own<'_, '_>,
    save: &str,
    files: &[FileEntry],
    names: &mut [String],
) {
    let Some(ending) = own.text(b"incompfilesuffix").filter(|_| !t.complete()) else {
        return;
    };
    let save = Path::new(save);
    let visible = on.is_dir(save);
    let mut any = false;
    for (name, f) in names.iter_mut().zip(files) {
        let Some(plain) = name.strip_suffix(&ending) else {
            continue;
        };
        if f.is_pad() || f.path.last().is_some_and(|n| n.ends_with(&ending)) {
            continue;
        }
        if visible && !on.exists(&save.join(&*name)) && on.exists(&save.join(plain)) {
            *name = plain.to_owned();
        } else {
            any = true;
        }
    }
    if any {
        t.unfinished_ending = Some(ending);
    }
}

/// Forget the pieces that reach into a file.
fn forget(t: &mut ClientTorrent, f: &FileEntry, piece_length: u64) {
    let length = piece_length.max(1);
    let (Ok(first), Ok(end)) = (
        usize::try_from(f.offset / length),
        usize::try_from(f.end().div_ceil(length)),
    ) else {
        return;
    };
    if f.length > 0
        && let Some(span) = t.pieces.as_mut().and_then(|p| p.get_mut(first..end))
    {
        span.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_made_as_the_client_makes_them() {
        assert_eq!(component("a\"b?.txt", false).as_deref(), Some("a'b?.txt"));
        assert_eq!(component("a\"b?.txt", true).as_deref(), Some("a'b_.txt"));
        assert_eq!(component(r"a\b", true).as_deref(), Some("a_b"));
        for bad in ["", ".", "..", "a/b", "a\0b"] {
            assert_eq!(component(bad, false), None, "{bad:?}");
        }
    }
}
