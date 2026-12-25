//! Moving a stopped torrent's files to another folder ("move storage"), on a disk thread.
//!
//! Nothing is ever replaced. If any move fails, the ones already done are moved back, so a
//! failed move leaves the files where they were. The journal (see `journal`) covers a stop
//! halfway.

use apitorrent_text::{Text, text};
use std::io;
use std::path::{Path, PathBuf};

use apitorrent_engine::moves::{self, Settled};
use apitorrent_engine::storage;

/// Why [`move_all`] failed.
#[derive(Debug)]
pub(crate) struct Failed {
    pub error: Text,
    /// It was told to stop: the files moved so far stay at their new places.
    pub stopped: bool,
    /// Files that couldn't be moved back either, by their place in the list: they are at
    /// their new places.
    pub stuck: Vec<usize>,
}

/// Move each `(from, to)` that exists, files and folders. On failure, moves the done ones
/// back and says which path failed and why. `stop` is asked now and then; when it says so,
/// what is done stays done, for the next start to carry on from.
pub(crate) fn move_all(
    pairs: &[(PathBuf, PathBuf)],
    stop: &dyn Fn() -> bool,
) -> Result<(), Failed> {
    let mut done: Vec<usize> = Vec::new();
    for (i, (from, to)) in pairs.iter().enumerate() {
        if !moves::taken(from) {
            continue; // Not there: nothing to move (a file not downloaded yet, say).
        }
        if let Err(e) = move_path(from, to, stop) {
            let stopped = e.kind() == io::ErrorKind::Interrupted;
            let mut stuck = Vec::new();
            if !stopped {
                for &i in done.iter().rev() {
                    let (back_to, back_from) = &pairs[i];
                    if let Err(e) = move_path(back_from, back_to, &|| false) {
                        tracing::error!(from = %back_from.display(), to = %back_to.display(), error = %e,
                            "could not move a file back after a failed move");
                        stuck.push(i);
                    }
                }
            }
            return Err(Failed {
                error: text!("could not move {from}", from = from.display(); e),
                stopped,
                stuck,
            });
        }
        done.push(i);
    }
    Ok(())
}

/// Move a file or a whole folder to where nothing is yet, creating the folders above it.
fn move_path(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> io::Result<()> {
    if !std::fs::symlink_metadata(from)?.is_dir() {
        return moves::move_new(from, to, stop).map(drop);
    }
    let made = moves::create_parents(to)?;
    let result = move_folder(from, to, stop);
    if result.is_err() {
        moves::remove_made(&made);
    }
    result
}

/// Like a file's move: a folder copied to another volume gets its name once it is complete.
fn move_folder(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> io::Result<()> {
    match moves::rename_new(from, to) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {}
        done => return done,
    }
    if moves::taken(to) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            text!("{path} already exists", path = to.display()),
        ));
    }
    let copying = moves::copying_path(to);
    remove_folder(&copying)?;
    copy_folder(from, &copying, stop)
        .and_then(|()| moves::rename_new(&copying, to))
        .inspect_err(|_| {
            let _ = remove_folder(&copying);
        })?;
    std::fs::remove_dir_all(from)
}

fn copy_folder(from: &Path, to: &Path, stop: &dyn Fn() -> bool) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            copy_folder(&from, &to, stop)?;
            continue;
        }
        if stop() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                text!("the move was stopped"),
            ));
        }
        std::fs::copy(&from, &to)?;
        // The copy must be on disk before the original goes.
        storage::flush_copy(&to)?;
    }
    moves::sync_dir(to);
    Ok(())
}

fn remove_folder(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Find out how far the move of a torrent's own folder (its held area) got, where nothing
/// was at `to` when it began, and tidy up what it left.
pub(crate) fn settle_folder(from: &Path, to: &Path) -> Settled {
    if let Err(e) = remove_folder(&moves::copying_path(to)) {
        tracing::warn!(to = %to.display(), error = %e, "could not delete an unfinished copy");
    }
    if !moves::taken(to) && moves::taken(from) {
        return Settled::Stayed;
    }
    // It got its name once complete; deleting the original was next.
    if moves::taken(to)
        && let Err(e) = remove_folder(from)
    {
        tracing::warn!(from = %from.display(), error = %e, "could not delete the original of a moved folder");
    }
    Settled::Arrived
}

/// Remove the folders a file's rename from `from` to `to`, both in one folder, left empty.
pub(crate) fn prune_renamed(from: &Path, to: &Path) {
    let both: PathBuf = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c)
        .collect();
    prune_empty_dirs(&[from.to_path_buf()], &both);
}

/// Remove the folders left empty above each of `paths`, up to (not including) `root`. One
/// that is gone already was removed before a stop halfway: those above it may be left.
pub(crate) fn prune_empty_dirs(paths: &[PathBuf], root: &Path) {
    for p in paths {
        let mut dir = p.parent();
        while let Some(d) = dir {
            if d == root || !d.starts_with(root) {
                break;
            }
            match std::fs::remove_dir(d) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => break,
                _ => dir = d.parent(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_folders_go_even_when_some_are_gone_already() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("root");
        std::fs::create_dir_all(root.join("outer")).unwrap();
        prune_empty_dirs(&[root.join("outer/inner/a")], &root);
        assert!(!root.join("outer").exists());
        assert!(root.exists());

        // One with a file in it stays, and so do those above it.
        std::fs::create_dir_all(root.join("outer/kept")).unwrap();
        std::fs::write(root.join("outer/kept/theirs"), b"theirs").unwrap();
        prune_empty_dirs(&[root.join("outer/kept/gone/a")], &root);
        assert!(root.join("outer/kept/theirs").exists());
    }

    #[test]
    fn moves_files_and_trees_and_skips_missing_ones() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("old");
        std::fs::create_dir_all(a.join("pack/dir")).unwrap();
        std::fs::write(a.join("pack/one.bin"), b"one").unwrap();
        std::fs::write(a.join("pack/dir/two.bin"), b"two").unwrap();
        std::fs::create_dir_all(a.join("held/x")).unwrap();
        std::fs::write(a.join("held/x/h"), b"held").unwrap();
        let b = t.path().join("new");
        let pairs = vec![
            (a.join("pack/one.bin"), b.join("pack/one.bin")),
            (a.join("pack/dir/two.bin"), b.join("pack/dir/two.bin")),
            (a.join("pack/missing.bin"), b.join("pack/missing.bin")),
            (a.join("held/x"), b.join("held/x")),
        ];
        move_all(&pairs, &|| false).unwrap();
        assert_eq!(std::fs::read(b.join("pack/dir/two.bin")).unwrap(), b"two");
        assert_eq!(std::fs::read(b.join("held/x/h")).unwrap(), b"held");
        assert!(!a.join("pack/one.bin").exists());
        prune_empty_dirs(&pairs.iter().map(|p| p.0.clone()).collect::<Vec<_>>(), &a);
        assert!(!a.join("pack").exists(), "emptied folders go");
        assert!(a.exists(), "the old save path itself stays");
    }

    #[test]
    fn a_failed_move_puts_everything_back() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("old");
        let b = t.path().join("new");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("one"), b"1").unwrap();
        std::fs::write(a.join("two"), b"2").unwrap();
        // Something is already where the second file would go.
        std::fs::write(b.join("two"), b"other").unwrap();
        let pairs = vec![
            (a.join("one"), b.join("one")),
            (a.join("two"), b.join("two")),
        ];
        let err = move_all(&pairs, &|| false).unwrap_err();
        assert!(err.error.to_string().contains("two"), "{err:?}");
        assert!(!err.stopped && err.stuck.is_empty());
        assert_eq!(std::fs::read(a.join("one")).unwrap(), b"1");
        assert_eq!(std::fs::read(a.join("two")).unwrap(), b"2");
        assert!(!b.join("one").exists());
        assert_eq!(std::fs::read(b.join("two")).unwrap(), b"other");
    }

    #[test]
    fn a_folder_cut_short_is_settled() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        let fill = |dir: &Path| {
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            std::fs::write(dir.join("sub/f"), b"held").unwrap();
        };
        // Cut short while copying: the original is whole, and the copy goes.
        fill(&a);
        std::fs::create_dir_all(moves::copying_path(&b)).unwrap();
        assert_eq!(settle_folder(&a, &b), Settled::Stayed);
        assert!(!moves::copying_path(&b).exists() && !b.exists());
        // Cut short while deleting the original.
        fill(&b);
        std::fs::remove_file(a.join("sub/f")).unwrap();
        assert_eq!(settle_folder(&a, &b), Settled::Arrived);
        assert!(!a.exists());
        assert_eq!(std::fs::read(b.join("sub/f")).unwrap(), b"held");
        assert_eq!(settle_folder(&a, &b), Settled::Arrived, "again");
        // Nothing was held at all.
        let (none, there) = (t.path().join("c"), t.path().join("d"));
        assert_eq!(settle_folder(&none, &there), Settled::Arrived);
    }
}
