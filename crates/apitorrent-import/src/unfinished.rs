//! Files that another client gave an ending while they were unfinished (`.part`, `.!ut`).

use std::path::Path;

use apitorrent_metainfo::Torrent;

use crate::ClientTorrent;
use crate::files::Files;

/// Add `ending` to the files of `t` that have it, in [`ClientTorrent::renamed`]. `names` are
/// the files' paths without it, relative to the save path.
///
/// What is on disk decides. Where that can't be seen from here (the files are under another
/// path, which the import maps later), `expected` does, from a file's index and whether the
/// client has all of it.
pub(crate) fn mark(
    files: &Files,
    t: &mut ClientTorrent,
    torrent: &Torrent,
    names: &[String],
    ending: &str,
    expected: impl Fn(usize, bool) -> bool,
) {
    let Some(save) = &t.save_path else { return };
    if t.complete() {
        return;
    }
    let save = Path::new(save);
    let visible = files.is_dir(save);
    let length = torrent.info.piece_length.max(1);
    let complete = |start: u64, end: u64| {
        t.pieces.as_ref().is_some_and(|p| {
            (start / length..end.div_ceil(length)).all(|i| {
                usize::try_from(i)
                    .ok()
                    .and_then(|i| p.get(i))
                    .is_some_and(|&has| has != 0)
            })
        })
    };
    let marked = |i: usize| format!("{}{ending}", names[i]);
    let have: Vec<usize> = torrent
        .info
        .files
        .iter()
        .enumerate()
        .filter(|(i, f)| {
            !f.is_pad()
                && if visible {
                    files.exists(&save.join(marked(*i))) && !files.exists(&save.join(&names[*i]))
                } else {
                    expected(*i, complete(f.offset, f.end()))
                }
        })
        .map(|(i, _)| i)
        .collect();
    if !have.is_empty() {
        t.unfinished_ending = Some(ending.to_owned());
    }
    for i in have {
        t.renamed.insert(i, marked(i));
    }
}
