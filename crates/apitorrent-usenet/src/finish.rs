//! Giving a complete download its folder, and its files their names.
//!
//! What goes where is decided once and written down ([`PLAN`]) before anything moves, so that
//! doing it again after a crash finishes it.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::download::fetched;
use crate::nzb::{Nzb, safe_name};

/// The file in an unfinished download's folder that says where its files go.
const PLAN: &str = "plan.json";

/// Where a download is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub folder: PathBuf,
    /// The names of the files in it.
    pub files: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Plan {
    folder: PathBuf,
    files: Vec<Move>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Move {
    from: String,
    to: String,
}

/// Whether the files of the download in `part` are all here and on their way out.
pub(crate) fn is_planned(part: &Path) -> bool {
    part.join(PLAN).is_file()
}

/// Move the files of the complete download in `part` to a new folder in `dir`: `name`, or
/// `name (2)` and so on when that is taken. `dir` may be on another disk. [`clear`] removes
/// `part` afterwards, once the caller has written down where the files are.
pub fn finish(part: &Path, nzb: &Nzb, dir: &Path, name: &str) -> io::Result<Finished> {
    let plan = match fs::read(part.join(PLAN)) {
        Ok(text) => serde_json::from_slice(&text)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => plan(part, nzb, dir, name)?,
        Err(e) => return Err(e),
    };
    fs::create_dir_all(&plan.folder)?;
    for file in &plan.files {
        let from = part.join(&file.from);
        // Moved before a crash.
        if from.exists() {
            carry(&from, &plan.folder, &file.to)?;
        }
    }
    Ok(Finished {
        folder: plan.folder,
        files: plan.files.into_iter().map(|f| f.to).collect(),
    })
}

fn plan(part: &Path, nzb: &Nzb, dir: &Path, name: &str) -> io::Result<Plan> {
    let mut files = Vec::new();
    for file in fetched(part, nzb)? {
        let from = file.at.file_name().unwrap_or_default();
        files.push(Move {
            from: from.to_string_lossy().into_owned(),
            to: file.name,
        });
    }
    let name = safe_name(name);
    let folder = (1..=u32::MAX)
        .map(|n| match n {
            1 => dir.join(&name),
            n => dir.join(format!("{name} ({n})")),
        })
        .find(|f| f.symlink_metadata().is_err())
        .expect("there is always another number");
    let plan = Plan { folder, files };
    let new = part.join("plan.new");
    let mut file = File::create(&new)?;
    file.write_all(&serde_json::to_vec(&plan)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, part.join(PLAN))?;
    Ok(plan)
}

/// Move a file into `folder`, which may be on another disk.
fn carry(from: &Path, folder: &Path, name: &str) -> io::Result<()> {
    let to = folder.join(name);
    match fs::rename(from, &to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
        done => return done,
    }
    // Under a name of its own until it is whole.
    let near = folder.join(format!(
        "{}.part",
        from.file_name().unwrap_or_default().to_string_lossy()
    ));
    let copied = fs::copy(from, &near)
        .and_then(|_| File::options().write(true).open(&near)?.sync_all())
        .and_then(|()| fs::rename(&near, &to));
    if let Err(e) = copied {
        let _ = fs::remove_file(&near);
        return Err(e);
    }
    fs::remove_file(from)
}

/// Delete an unfinished download, or what is left of a finished one: the files in `part`,
/// and `part` itself. Folders in it aren't ours, and stay.
pub fn clear(part: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(part) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            fs::remove_file(entry.path())?;
        }
    }
    fs::remove_dir(part)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::tests::a_download;

    #[test]
    fn files_get_their_names() {
        let root = tempfile::tempdir().unwrap();
        let (part, dir) = (root.path().join("part"), root.path().join("done"));
        let nzb = a_download(&part);
        let done = finish(&part, &nzb, &dir, "../A post").unwrap();
        assert_eq!(done.folder, dir.join("A post"));
        assert_eq!(done.files, ["a.bin", "b.bin", "c.bin"]);
        assert_eq!(fs::read(done.folder.join("b.bin")).unwrap(), b"1");
        // Nobody wrote it down, so it is asked for again.
        assert_eq!(finish(&part, &nzb, &dir, "A post").unwrap(), done);
        clear(&part).unwrap();
        clear(&part).unwrap();
        assert!(!part.exists());

        let nzb = a_download(&part);
        let again = finish(&part, &nzb, &dir, "A post").unwrap();
        assert_eq!(again.folder, dir.join("A post (2)"));
    }

    #[test]
    fn goes_on_after_a_crash() {
        let root = tempfile::tempdir().unwrap();
        let part = root.path().join("part");
        let nzb = a_download(&part);
        let plan = plan(&part, &nzb, root.path(), "x").unwrap();
        assert!(is_planned(&part));
        fs::create_dir(&plan.folder).unwrap();
        carry(&part.join("0"), &plan.folder, "a.bin").unwrap();
        let done = finish(&part, &nzb, root.path(), "x").unwrap();
        assert_eq!(done.folder, root.path().join("x"));
        for name in &done.files {
            assert!(done.folder.join(name).is_file(), "{name}");
        }
    }

    #[test]
    fn a_folder_that_isnt_ours_stays() {
        let root = tempfile::tempdir().unwrap();
        let part = root.path().join("part");
        a_download(&part);
        fs::create_dir(part.join("photos")).unwrap();
        fs::write(part.join("photos/one"), "x").unwrap();
        assert!(clear(&part).is_err());
        assert!(part.join("photos/one").is_file());
        assert!(!part.join("0").exists());
    }
}
