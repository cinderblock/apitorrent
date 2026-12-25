//! What an archive says is in it, checked before anything is unpacked.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::time::SystemTime;

use apitorrent_metainfo::sanitize::{MAX_COMPONENT_BYTES, Naming};

use crate::{Error, Limits};

/// The longest path in an archive, in bytes.
const MAX_PATH: usize = 4096;

/// What an entry of an archive is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    File,
    Folder,
    /// A symbolic or hard link, a junction, or a reference to another file.
    Link,
    /// A device, a pipe, a socket, or something else that isn't a file.
    Other,
}

impl What {
    /// From the file type bits of a Unix mode; 0 where the archive doesn't say.
    pub fn of_mode(mode: u32, folder: bool) -> Self {
        match mode & 0o170_000 {
            0o120_000 => Self::Link,
            0 | 0o100_000 | 0o040_000 if folder => Self::Folder,
            0 | 0o100_000 => Self::File,
            0o040_000 => Self::Folder,
            _ => Self::Other,
        }
    }

    /// From Windows' attributes.
    pub fn of_attributes(attributes: u32, folder: bool) -> Self {
        const DEVICE: u32 = 0x40;
        const REPARSE_POINT: u32 = 0x400;
        if attributes & REPARSE_POINT != 0 {
            Self::Link
        } else if attributes & DEVICE != 0 {
            Self::Other
        } else if folder {
            Self::Folder
        } else {
            Self::File
        }
    }
}

/// An entry of an archive, as the archive has it.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub name: String,
    pub what: What,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub encrypted: bool,
}

/// An entry that is fine to unpack.
#[derive(Debug, Clone)]
pub(crate) struct Planned {
    /// Its place in the folder that is unpacked to.
    pub path: Vec<String>,
    pub folder: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub encrypted: bool,
}

/// A file in an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// Its path, with `/`.
    pub path: String,
    pub size: u64,
}

/// What an archive unpacks to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contents {
    pub files: Vec<File>,
    /// The size of all files.
    pub bytes: u64,
}

fn refused(name: &str, why: impl FnOnce(String) -> Text) -> Error {
    // The name is the stranger's: no control characters, and no more than a line.
    let mut shown: String = name.chars().filter(|c| !c.is_control()).take(80).collect();
    if shown.len() < name.len() {
        shown.push('…');
    }
    Error::Refused(why(shown))
}

/// The parts of an entry's path, if it stays in the folder and every part is a name this
/// system takes as it is.
fn parts(name: &str, depth: usize) -> Result<Vec<String>, Error> {
    if name.len() > MAX_PATH {
        return Err(refused(name, |name| {
            text!("“{name}” in the archive has too long a path", name)
        }));
    }
    // Windows programs write `\`, also in formats that ask for `/`.
    let all: Vec<&str> = name.split(['/', '\\']).collect();
    let drive = all[0].len() == 2 && all[0].ends_with(':');
    if (all[0].is_empty() && all.len() > 1) || drive {
        return Err(refused(name, |name| {
            text!("“{name}” in the archive has an absolute path", name)
        }));
    }
    let native = Naming::Native {
        case_insensitive: false,
    };
    let mut kept = Vec::with_capacity(all.len());
    for part in all {
        match part {
            "" | "." => {}
            ".." => {
                return Err(refused(name, |name| {
                    text!("“{name}” in the archive leaves its folder", name)
                }));
            }
            _ if part.len() > MAX_COMPONENT_BYTES => {
                return Err(refused(name, |name| {
                    text!("“{name}” in the archive has too long a name", name)
                }));
            }
            _ if native.component(part.as_bytes()) != part => {
                return Err(refused(name, |name| {
                    text!(
                        "“{name}” in the archive has a name this system doesn't take",
                        name
                    )
                }));
            }
            _ => kept.push(part.to_owned()),
        }
    }
    if kept.len() > depth {
        return Err(refused(name, |name| {
            text!("“{name}” in the archive is in too many folders", name)
        }));
    }
    Ok(kept)
}

/// The path to show an entry of an archive by, with `/`, or `None` when it makes no sense:
/// it leads out of the archive, or nothing can have such a name. Nothing is written there, so
/// names that only some system refuses are fine.
pub(crate) fn shown_path(name: &str, depth: usize) -> Option<String> {
    if name.len() > MAX_PATH || name.chars().any(char::is_control) {
        return None;
    }
    let all: Vec<&str> = name.split(['/', '\\']).collect();
    let drive = all[0].len() == 2 && all[0].ends_with(':');
    if (all[0].is_empty() && all.len() > 1) || drive {
        return None;
    }
    let kept: Vec<&str> = all
        .into_iter()
        .filter(|p| !matches!(*p, "" | "."))
        .collect();
    let fine = |p: &&str| *p != ".." && p.len() <= MAX_COMPONENT_BYTES;
    let ok = !kept.is_empty() && kept.len() <= depth && kept.iter().all(fine);
    ok.then(|| kept.join("/"))
}

/// A key that is the same for two names that are one file here.
fn key(path: &str) -> String {
    if cfg!(any(windows, target_os = "macos")) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

/// Check every entry of an archive of `size` bytes. The answer has a [`Planned`] for each, in
/// the same order.
pub(crate) fn check(
    entries: Vec<Entry>,
    size: u64,
    limits: &Limits,
) -> Result<(Vec<Planned>, Contents), Error> {
    if entries.len() > limits.entries {
        return Err(Error::Refused(text!(
            "there are more than {entries} files in the archive",
            entries = limits.entries
        )));
    }
    let most = limits
        .bytes
        .saturating_add(size.saturating_mul(limits.ratio));
    // Every path, and whether it is a folder.
    let mut taken: HashMap<String, bool> = HashMap::new();
    let mut planned = Vec::with_capacity(entries.len());
    let mut contents = Contents::default();
    for entry in entries {
        let folder = match entry.what {
            What::File => false,
            What::Folder => true,
            What::Link => {
                return Err(refused(&entry.name, |name| {
                    text!("“{name}” in the archive is a link", name)
                }));
            }
            What::Other => {
                return Err(refused(&entry.name, |name| {
                    text!("“{name}” in the archive isn't a file or a folder", name)
                }));
            }
        };
        let path = parts(&entry.name, limits.depth)?;
        if path.is_empty() && !folder {
            return Err(refused(&entry.name, |name| {
                text!("“{name}” in the archive has no name", name)
            }));
        }
        for end in 1..path.len() {
            // A folder that is only there for the files in it.
            if !*taken.entry(key(&path[..end].join("/"))).or_insert(true) {
                return Err(refused(&entry.name, |name| {
                    text!("“{name}” in the archive is in a file", name)
                }));
            }
        }
        let joined = path.join("/");
        if !path.is_empty()
            && let Some(was_folder) = taken.insert(key(&joined), folder)
            && !(folder && was_folder)
        {
            return Err(refused(&entry.name, |name| {
                text!("“{name}” in the archive is there twice", name)
            }));
        }
        if !folder {
            contents.bytes = contents.bytes.saturating_add(entry.size);
            if contents.bytes > most {
                return Err(Error::Refused(text!(
                    "the archive unpacks to far more than its own size"
                )));
            }
            contents.files.push(File {
                path: joined,
                size: entry.size,
            });
        }
        planned.push(Planned {
            path,
            folder,
            size: entry.size,
            modified: entry.modified,
            encrypted: entry.encrypted,
        });
    }
    if contents.files.is_empty() {
        return Err(Error::Refused(text!("there are no files in the archive")));
    }
    Ok((planned, contents))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, what: What) -> Entry {
        Entry {
            name: name.to_owned(),
            what,
            size: 10,
            modified: None,
            encrypted: false,
        }
    }

    fn checked(entries: &[(&str, What)]) -> Result<Contents, String> {
        let entries = entries.iter().map(|&(n, w)| entry(n, w)).collect();
        check(entries, 100, &Limits::default())
            .map(|(_, contents)| contents)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn ordinary_names_are_fine() {
        let contents = checked(&[
            ("dir/", What::Folder),
            ("dir/a.txt", What::File),
            (r"dir\sub\b.txt", What::File),
            ("./c..d", What::File),
            ("dir", What::Folder),
        ])
        .unwrap();
        let paths: Vec<_> = contents.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["dir/a.txt", "dir/sub/b.txt", "c..d"]);
        assert_eq!(contents.bytes, 30);
    }

    #[test]
    fn shown_paths() {
        for (name, shown) in [
            ("a/b", Some("a/b")),
            (r"a\b", Some("a/b")),
            ("./a//b", Some("a/b")),
            ("what?", Some("what?")),
            ("a..b", Some("a..b")),
            ("../a", None),
            ("a/../b", None),
            ("/a", None),
            (r"\\server\x", None),
            ("C:/a", None),
            ("a\nb", None),
            ("", None),
            ("./", None),
        ] {
            assert_eq!(shown_path(name, 32).as_deref(), shown, "{name:?}");
        }
        assert_eq!(shown_path(&"x".repeat(300), 32), None);
        assert_eq!(shown_path("a/b/c", 2), None);
    }

    #[test]
    fn nothing_leaves_the_folder() {
        for (name, why) in [
            ("../x", "leaves its folder"),
            ("a/../../x", "leaves its folder"),
            (r"a\..\..\x", "leaves its folder"),
            ("a/..", "leaves its folder"),
            ("/etc/passwd", "has an absolute path"),
            (r"\\server\share\x", "has an absolute path"),
            (r"C:\x", "has an absolute path"),
            ("c:/x", "has an absolute path"),
            ("a\0b", "has a name this system doesn't take"),
            ("a\nb", "has a name this system doesn't take"),
            ("", "has no name"),
            ("./", "has no name"),
        ] {
            let e = checked(&[(name, What::File)]).unwrap_err();
            assert!(e.ends_with(why), "{name:?}: {e}");
        }
        let long = "x".repeat(300);
        assert!(checked(&[(&long, What::File)]).is_err());
        let deep = "d/".repeat(40) + "x";
        assert!(checked(&[(&deep, What::File)]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn names_windows_changes_are_refused() {
        for name in [
            "NUL",
            "con.txt",
            "a/COM1.log",
            "a.txt:stream",
            "a.txt.",
            "a ",
            "what?",
            "C:x",
        ] {
            assert!(checked(&[(name, What::File)]).is_err(), "{name:?}");
        }
        assert!(checked(&[("a.txt", What::File), ("A.TXT", What::File)]).is_err());
    }

    #[test]
    fn links_and_devices_are_refused() {
        assert!(
            checked(&[("a", What::Link)])
                .unwrap_err()
                .ends_with("is a link")
        );
        assert!(checked(&[("a", What::Other)]).is_err());
        assert_eq!(What::of_mode(0o120_777, false), What::Link);
        assert_eq!(What::of_mode(0o060_600, false), What::Other);
        assert_eq!(What::of_mode(0o100_755, false), What::File);
        assert_eq!(What::of_mode(0o755, true), What::Folder);
        assert_eq!(What::of_attributes(0x410, true), What::Link);
    }

    #[test]
    fn two_entries_never_share_a_place() {
        assert!(checked(&[("a", What::File), ("a", What::File)]).is_err());
        assert!(checked(&[("a", What::File), ("a/b", What::File)]).is_err());
        assert!(checked(&[("a/b", What::File), ("a", What::File)]).is_err());
        assert!(checked(&[("a", What::File), ("a", What::Folder)]).is_err());
    }

    #[test]
    fn size_and_number_are_limited() {
        let limits = Limits {
            entries: 3,
            bytes: 50,
            ratio: 2,
            ..Limits::default()
        };
        let sized = |size, n: usize| {
            let entries = (0..n)
                .map(|i| Entry {
                    size,
                    ..entry(&format!("f{i}"), What::File)
                })
                .collect();
            check(entries, 100, &limits)
        };
        assert!(sized(125, 2).is_ok());
        assert!(sized(126, 2).is_err());
        assert!(sized(u64::MAX, 3).is_err());
        assert!(sized(1, 4).is_err());
        assert!(checked(&[("only/", What::Folder)]).is_err());
    }
}
