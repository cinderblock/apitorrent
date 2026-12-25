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

use apitorrent_text::Text;
use std::path::{Path, PathBuf};

use apitorrent_types::ClientKind;

use crate::Found;
use crate::files::Files;
use crate::paths::has_drive;
use crate::system::{self, Client, Invocation, Places, Running, There, Uses};

/// One installation: its settings folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub dir: PathBuf,
    /// The machine it is on.
    pub files: Files,
}

impl Install {
    /// The installation in `dir`, or in the folder in it that its programs make.
    #[must_use]
    pub fn locate(files: &Files, dir: &Path) -> Option<Self> {
        Self::at(files, dir).or_else(|| {
            ["uTorrent", "BitTorrent"]
                .iter()
                .find_map(|n| Self::at(files, &dir.join(n)))
        })
    }

    fn at(files: &Files, dir: &Path) -> Option<Self> {
        // Other programs use these names too; these two are dictionaries.
        ["resume.dat", "settings.dat"]
            .iter()
            .any(|f| files.starts_with(&dir.join(f), b'd'))
            .then(|| Self {
                dir: dir.to_path_buf(),
                files: files.clone(),
            })
    }

    pub(super) fn resume(&self) -> PathBuf {
        self.dir.join("resume.dat")
    }
}

/// The places µTorrent Server is put in.
const USUAL: [&str; 5] = [
    "/opt/utorrent",
    "/opt/utorrent-server",
    "/var/lib/utorrent",
    // Container images.
    "/utorrent",
    "/utorrent/settings",
];

/// Another machine, with the places `kind` uses.
#[must_use]
pub fn places_there(kind: ClientKind, there: &There) -> Places {
    let mut candidates = Vec::new();
    if kind == ClientKind::Utorrent {
        candidates.extend(USUAL.map(PathBuf::from));
    }
    let prefix = there.home.join(".wine");
    candidates.extend(Program(kind).in_wine(&there.files, &prefix));
    Places::there(there, candidates)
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
            candidates.extend(USUAL.map(PathBuf::from));
        }
        let prefix = dir("WINEPREFIX").or_else(|| dir("HOME").map(|h| h.join(".wine")));
        candidates.extend(prefix.iter().flat_map(|p| this.in_wine(&Files::here(), p)));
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
    let dir = Install::locate(&places.files, dir).map_or_else(|| dir.to_path_buf(), |i| i.dir);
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
    fn in_wine(&self, files: &Files, prefix: &Path) -> Vec<PathBuf> {
        let Ok(users) = files.read_dir(&prefix.join("drive_c/users")) else {
            return Vec::new();
        };
        users
            .iter()
            .flat_map(|user| {
                ["AppData/Roaming", "Application Data"]
                    .map(|d| user.path.join(d).join(self.folder()))
            })
            .filter(|d| files.is_dir(d))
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
fn location(files: &Files, run: &Invocation) -> Option<PathBuf> {
    let program = run.program.to_string_lossy();
    if files.on_windows() || !has_drive(&program) {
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

    fn uses(&self, files: &Files, run: &Invocation) -> Uses {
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
        let beside = location(files, run).and_then(|program| {
            program
                .ancestors()
                .skip(1)
                .take(up)
                .find(|d| files.is_file(&d.join("settings.dat")))
                .map(Path::to_path_buf)
        });
        if let Some(dir) = beside {
            return Uses::This(dir);
        }
        let dir = if files.on_windows() {
            run.var("APPDATA")
                .map(PathBuf::from)
                .or_else(|| run.home.as_ref().map(|h| h.join("AppData/Roaming")))
                .map(|d| d.join(self.folder()))
        } else if files.on_mac() {
            run.home
                .as_ref()
                .map(|h| h.join("Library/Application Support").join(self.folder()))
        } else {
            wine_prefix(run).and_then(|p| self.in_wine(files, &p).into_iter().next())
        };
        match dir {
            None => Uses::Unknown,
            Some(d) if !files.on_linux() && run.env.is_some() => Uses::This(d),
            // Its environment, which can't be read, may name another, and a Wine prefix may
            // have several users.
            Some(d) => Uses::Likely(d),
        }
    }

    fn in_home(&self, files: &Files) -> &[&str] {
        match (files.on_mac(), self.0) {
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

    fn inspect(&self, places: &Places, dir: &Path) -> Option<Found> {
        let files = &places.files;
        if !files.is_dir(dir) {
            return None;
        }
        let denied = |e: &std::io::Error| e.kind() == std::io::ErrorKind::PermissionDenied;
        // A directory we can't list: we can't tell whose it is, unless it has the name.
        if files.read_dir(dir).is_err_and(|e| denied(&e)) {
            return dir
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(self.folder()))
                .then(|| system::blank(files, self.0, dir, Some(system::unreadable(self.0))));
        }
        let install = Install::at(files, dir)?;
        let mut f = system::blank(files, self.0, dir, None);
        match super::count(&install) {
            Ok(n) => f.torrents = Some(u32::try_from(n).unwrap_or(u32::MAX)),
            Err(super::Error::Io { source, .. }) if denied(&source) => {
                f.problem = Some(system::unreadable(self.0));
            }
            Err(e) => f.problem = Some(Text::from(e)),
        }
        Some(f)
    }
}
