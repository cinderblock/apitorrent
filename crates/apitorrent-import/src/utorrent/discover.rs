//! Where µTorrent and BitTorrent keep their files, finding the installations on this machine,
//! and telling whether one is running.
//!
//! Everything is in one settings folder:
//!
//! | | |
//! |---|---|
//! | Windows | `%APPDATA%\uTorrent`, `%APPDATA%\BitTorrent` |
//! | macOS | `~/Library/Application Support/uTorrent`, `…/BitTorrent` |
//! | Linux, µTorrent Server | the folder `utserver` runs in, or its `-settingspath` |
//! | Linux, under Wine | as on Windows, in the Wine prefix |
//!
//! The folder the program itself is in goes before those, when it has a `settings.dat`.

use std::path::{Path, PathBuf};

use apitorrent_types::ClientKind;

use crate::Found;
use crate::paths::has_drive;
use crate::system::{self, Client, Invocation, Places, Running, Uses};

/// One installation: its settings folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub dir: PathBuf,
}

impl Install {
    /// The installation in `dir`, or in the folder in it that its programs make.
    #[must_use]
    pub fn locate(dir: &Path) -> Option<Self> {
        Self::at(dir).or_else(|| {
            ["uTorrent", "BitTorrent"]
                .iter()
                .find_map(|n| Self::at(&dir.join(n)))
        })
    }

    fn at(dir: &Path) -> Option<Self> {
        // Other programs use these names too; these two are dictionaries.
        ["resume.dat", "settings.dat"]
            .iter()
            .any(|f| starts_as_dictionary(&dir.join(f)))
            .then(|| Self {
                dir: dir.to_path_buf(),
            })
    }

    pub(super) fn resume(&self) -> PathBuf {
        self.dir.join("resume.dat")
    }
}

fn starts_as_dictionary(file: &Path) -> bool {
    use std::io::Read as _;
    let mut first = [0; 1];
    std::fs::File::open(file).is_ok_and(|mut f| f.read_exact(&mut first).is_ok()) && first == *b"d"
}

/// This machine, with the places `kind` uses.
#[must_use]
pub fn places(kind: ClientKind) -> Places {
    let this = Program(kind);
    let dir = |var: &str| std::env::var_os(var).map(PathBuf::from);
    let mut candidates = Vec::new();
    if cfg!(windows) {
        candidates.extend(dir("APPDATA").map(|d| d.join(this.folder())));
    } else if cfg!(target_os = "linux") {
        if kind == ClientKind::Utorrent {
            candidates.extend(
                [
                    "/opt/utorrent",
                    "/opt/utorrent-server",
                    "/var/lib/utorrent",
                    // Container images.
                    "/utorrent",
                    "/utorrent/settings",
                ]
                .map(PathBuf::from),
            );
        }
        let prefix = dir("WINEPREFIX").or_else(|| dir("HOME").map(|h| h.join(".wine")));
        candidates.extend(prefix.iter().flat_map(|p| this.in_wine(p)));
    }
    Places::system(candidates)
}

/// The installations of `kind` in `places`, running ones first, then by name.
#[must_use]
pub fn discover(kind: ClientKind, places: &Places) -> Vec<Found> {
    system::discover(places, &Program(kind))
}

/// Whether `kind` runs with the settings folder `dir`.
#[must_use]
pub fn running(kind: ClientKind, places: &Places, dir: &Path) -> Running {
    let dir = Install::locate(dir).map_or_else(|| dir.to_path_buf(), |i| i.dir);
    system::running(places, &Program(kind), &dir)
}

/// The program under one of its two names.
struct Program(ClientKind);

impl Program {
    /// Its folder's name.
    fn folder(&self) -> &'static str {
        if self.0 == ClientKind::Bittorrent {
            "BitTorrent"
        } else {
            "uTorrent"
        }
    }

    /// Its settings folders in a Wine prefix.
    fn in_wine(&self, prefix: &Path) -> Vec<PathBuf> {
        let Ok(users) = std::fs::read_dir(prefix.join("drive_c/users")) else {
            return Vec::new();
        };
        users
            .flatten()
            .flat_map(|user| {
                ["AppData/Roaming", "Application Data"]
                    .map(|d| user.path().join(d).join(self.folder()))
            })
            .filter(|d| d.is_dir())
            .collect()
    }
}

/// The Wine prefix a program runs in.
fn wine_prefix(run: &Invocation) -> Option<PathBuf> {
    run.var("WINEPREFIX")
        .map(PathBuf::from)
        .or_else(|| run.home.as_ref().map(|h| h.join(".wine")))
}

/// Where the program is on this machine. Under Wine it can be started by a Windows path.
fn location(run: &Invocation) -> Option<PathBuf> {
    let program = run.program.to_string_lossy();
    if cfg!(windows) || !has_drive(&program) {
        return run.resolve(&program);
    }
    let (drive, rest) = program.split_at(2);
    Some(
        wine_prefix(run)?
            .join("dosdevices")
            .join(drive.to_ascii_lowercase())
            .join(rest[1..].replace('\\', "/")),
    )
}

/// A program's file name without `.exe`, in lower case.
fn plain(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

/// The part of µTorrent that shows its window, which runs only while it does.
fn is_helper(name: &str) -> bool {
    name.ends_with("torrentie")
}

impl Client for Program {
    fn kind(&self) -> ClientKind {
        self.0
    }

    fn is_program(&self, name: &str) -> bool {
        let name = plain(name);
        if name == "utserver" {
            return self.0 == ClientKind::Utorrent;
        }
        // It is often run as it was downloaded, as `uTorrent (1).exe` or with its version.
        name.strip_prefix(&self.folder().to_ascii_lowercase())
            .is_some_and(|rest| rest == "ie" || !rest.starts_with(|c: char| c.is_alphabetic()))
    }

    fn uses(&self, run: &Invocation) -> Uses {
        if let Some(p) = run.option(None, "-settingspath") {
            return run.resolve(p).map_or(Uses::Unknown, Uses::This);
        }
        let name = run.program.to_string_lossy();
        let name = plain(name.rsplit(['/', '\\']).next().unwrap_or_default());
        if name == "utserver" {
            return run.cwd.clone().map_or(Uses::Unknown, Uses::This);
        }
        // The helper is in `updates\<version>` there.
        let up = if is_helper(&name) { 3 } else { 1 };
        let beside = location(run).and_then(|program| {
            program
                .ancestors()
                .skip(1)
                .take(up)
                .find(|d| d.join("settings.dat").is_file())
                .map(Path::to_path_buf)
        });
        if let Some(dir) = beside {
            return Uses::This(dir);
        }
        let dir = if cfg!(windows) {
            run.var("APPDATA")
                .map(PathBuf::from)
                .or_else(|| run.home.as_ref().map(|h| h.join("AppData/Roaming")))
                .map(|d| d.join(self.folder()))
        } else if cfg!(target_os = "macos") {
            run.home
                .as_ref()
                .map(|h| h.join("Library/Application Support").join(self.folder()))
        } else {
            wine_prefix(run).and_then(|p| self.in_wine(&p).into_iter().next())
        };
        match dir {
            None => Uses::Unknown,
            Some(d) if cfg!(not(target_os = "linux")) && run.env.is_some() => Uses::This(d),
            // Its environment, which can't be read, may name another, and a Wine prefix may
            // have several users.
            Some(d) => Uses::Likely(d),
        }
    }

    fn in_home(&self) -> &[&str] {
        match (cfg!(target_os = "macos"), self.0) {
            (true, ClientKind::Bittorrent) => &["Library/Application Support/BitTorrent"],
            (true, _) => &["Library/Application Support/uTorrent"],
            _ => &[],
        }
    }

    fn plain_names(&self) -> &[&str] {
        &[
            "uTorrent",
            "BitTorrent",
            "utorrent",
            "settings",
            "Roaming",
            "AppData",
            "Application Data",
            "Application Support",
            "Library",
        ]
    }

    fn inspect(&self, dir: &Path) -> Option<Found> {
        if !std::fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
            return None;
        }
        let denied = |e: &std::io::Error| e.kind() == std::io::ErrorKind::PermissionDenied;
        // A directory we can't list: we can't tell whose it is, unless it has the name.
        if std::fs::read_dir(dir).is_err_and(|e| denied(&e)) {
            return dir
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(self.folder()))
                .then(|| system::blank(self.0, dir, Some(system::unreadable(self.0))));
        }
        let install = Install::at(dir)?;
        let mut f = system::blank(self.0, dir, None);
        match super::count(&install) {
            Ok(n) => f.torrents = Some(u32::try_from(n).unwrap_or(u32::MAX)),
            Err(super::Error::Io { source, .. }) if denied(&source) => {
                f.problem = Some(system::unreadable(self.0));
            }
            Err(e) => f.problem = Some(e.to_string()),
        }
        Some(f)
    }
}
