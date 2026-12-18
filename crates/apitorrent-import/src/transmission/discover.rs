//! Where Transmission keeps its files, finding the installations on this machine, and
//! telling whether one is running.
//!
//! Everything is in one config directory. Its daemon, `transmission-daemon`, and its desktop
//! apps have one each:
//!
//! | | |
//! |---|---|
//! | Linux | `~/.config/transmission-daemon`, `~/.config/transmission` |
//! | Windows | `%LOCALAPPDATA%\transmission-daemon`, `%LOCALAPPDATA%\transmission` |
//! | macOS | `~/Library/Application Support/transmission-daemon`, `…/Transmission` |
//!
//! `TRANSMISSION_HOME` names another, and `--config-dir` (`-g`) goes before both.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use apitorrent_types::{ClientKind, ClientLogin};

use super::rpc::Rpc;
use super::settings::Settings;
use crate::Found;
use crate::remote::{AskError, Installation};
use crate::system::{self, Client, Invocation, Places, Running, Uses};

const DAEMON: &str = "transmission-daemon";

/// One installation: its config directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub dir: PathBuf,
}

impl Install {
    /// The installation `dir` belongs to: its config directory, a folder in that, or the
    /// one that holds it.
    #[must_use]
    pub fn locate(dir: &Path) -> Option<Self> {
        Self::at(dir)
            .or_else(|| {
                let inside = dir.file_name().is_some_and(|n| {
                    ["torrents", "resume", "blocklists"]
                        .iter()
                        .any(|d| n.eq_ignore_ascii_case(d))
                });
                inside.then(|| dir.parent().and_then(Self::at)).flatten()
            })
            .or_else(|| {
                [DAEMON, "transmission", "info"]
                    .iter()
                    .find_map(|n| Self::at(&dir.join(n)))
            })
    }

    fn at(dir: &Path) -> Option<Self> {
        // Its folders together are like no other client's. A new one may have only settings.
        let holds = dir.join("torrents").is_dir() && dir.join("resume").is_dir();
        (holds || Settings::read(dir).is_ok_and(|s| s.is_transmission())).then(|| Self {
            dir: dir.to_path_buf(),
        })
    }

    /// Whether Transmission runs with it.
    pub(super) fn is_running(&self, places: &Places) -> Running {
        let by_process = system::running(places, &Transmission, &self.dir);
        if matches!(by_process, Running::Yes(_)) {
            return by_process;
        }
        match system::lock_held(&self.dir.join("lock")) {
            // Something holds it, though no process that can be seen says it does.
            Some(true) => Running::Maybe,
            // Only newer versions hold it, so one nobody holds says nothing.
            _ => by_process,
        }
    }
}

/// Whether the program that uses `dir`, or that `run` is of, is the daemon: its remote
/// control is on unless turned off, and off unless turned on in the others.
pub(super) fn is_daemon(dir: Option<&Path>, run: Option<&Invocation>) -> bool {
    match run {
        Some(r) => r.program.file_name(),
        None => dir.and_then(Path::file_name),
    }
    .is_some_and(|n| n.to_string_lossy().contains("daemon"))
}

impl Installation for Install {
    type Remote = Rpc;

    const KIND: ClientKind = ClientKind::Transmission;
    const REMOTE: &'static str = "remote access";

    fn places() -> Places {
        places()
    }

    fn locate(dir: &Path) -> Option<Self> {
        Self::locate(dir)
    }

    fn running(places: &Places, install: Option<&Self>, dir: &Path) -> Running {
        match install {
            Some(i) => i.is_running(places),
            None => system::running(places, &Transmission, dir),
        }
    }

    fn has_torrents(&self) -> bool {
        self.dir.join("resume").is_dir()
    }

    fn saved_states(&self, ids: &[String]) -> Result<HashMap<String, bool>, String> {
        super::saved_states(self, ids).map_err(|e| e.to_string())
    }

    async fn connect(
        install: Option<&Self>,
        run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> Result<Rpc, AskError> {
        Rpc::connect(install, run, login).await
    }
}

/// This machine, with the places Transmission's packages use.
#[must_use]
pub fn places() -> Places {
    let mut candidates = vec![
        // Debian and Ubuntu, then Fedora and Arch.
        PathBuf::from("/var/lib/transmission-daemon/.config/transmission-daemon"),
        PathBuf::from("/var/lib/transmission-daemon/info"),
        PathBuf::from("/var/lib/transmission/.config/transmission-daemon"),
        PathBuf::from("/root/.config/transmission-daemon"),
        // Container images.
        PathBuf::from("/config"),
        PathBuf::from("/config/transmission-home"),
    ];
    let dir = |var: &str| std::env::var_os(var).map(PathBuf::from);
    candidates.extend(dir("TRANSMISSION_HOME"));
    for base in [
        dir("XDG_CONFIG_HOME"),
        dir("HOME").map(|h| h.join(".config")),
        dir("LOCALAPPDATA"),
    ]
    .into_iter()
    .flatten()
    {
        candidates.push(base.join(DAEMON));
        candidates.push(base.join("transmission"));
    }
    if cfg!(windows) {
        // The daemon as a service runs as Local Service.
        candidates.extend(dir("SystemRoot").map(|r| {
            r.join("ServiceProfiles/LocalService/AppData/Local")
                .join(DAEMON)
        }));
    }
    Places::system(candidates)
}

/// The Transmission installations in `places`, running ones first, then by name.
#[must_use]
pub fn discover(places: &Places) -> Vec<Found> {
    system::discover(places, &Transmission)
}

pub(super) struct Transmission;

impl Client for Transmission {
    fn kind(&self) -> ClientKind {
        ClientKind::Transmission
    }

    fn is_program(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        // Nix wraps programs, as `.transmission-gtk-wrapped`.
        let name = name
            .trim_start_matches('.')
            .trim_end_matches(".exe")
            .trim_end_matches("-wrapped");
        // Not `transmission-remote`, which is only a remote control.
        matches!(
            name,
            "transmission" | "transmission-daemon" | "transmission-gtk" | "transmission-qt"
        )
    }

    fn uses(&self, run: &Invocation) -> Uses {
        if let Some(p) = run
            .option(Some("-g"), "--config-dir")
            .or_else(|| run.var("TRANSMISSION_HOME"))
        {
            return run.resolve(p).map_or(Uses::Unknown, Uses::This);
        }
        let home = run.home.as_ref();
        let daemon = is_daemon(None, Some(run));
        let dir = if cfg!(windows) {
            run.var("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(|| home.map(|h| h.join("AppData/Local")))
        } else if cfg!(target_os = "macos") {
            home.map(|h| h.join("Library/Application Support"))
        } else {
            run.var("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| home.map(|h| h.join(".config")))
        };
        let name = if daemon {
            DAEMON
        } else if cfg!(target_os = "macos") {
            "Transmission"
        } else {
            "transmission"
        };
        match dir.map(|d| d.join(name)) {
            None => Uses::Unknown,
            Some(d) if run.env.is_some() => Uses::This(d),
            // Its environment, which can't be read, may name another.
            Some(d) => Uses::Likely(d),
        }
    }

    fn in_home(&self) -> &[&str] {
        if cfg!(windows) {
            &[]
        } else if cfg!(target_os = "macos") {
            &[
                "Library/Application Support/Transmission",
                "Library/Application Support/transmission-daemon",
            ]
        } else {
            &[
                ".config/transmission-daemon",
                ".config/transmission",
                ".var/app/com.transmissionbt.Transmission/config/transmission",
            ]
        }
    }

    fn plain_names(&self) -> &[&str] {
        &["info", "transmission-home", "Local", "AppData"]
    }

    fn inspect(&self, dir: &Path) -> Option<Found> {
        let denied = |r: std::io::Result<()>| {
            r.is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
        };
        let kind = ClientKind::Transmission;
        if !std::fs::metadata(dir).is_ok_and(|m| m.is_dir()) {
            return None;
        }
        // A directory we can't list: we can't tell whose it is, unless it has the name.
        if denied(std::fs::read_dir(dir).map(|_| ())) {
            return dir
                .file_name()
                .is_some_and(|n| {
                    n.to_string_lossy()
                        .to_lowercase()
                        .starts_with("transmission")
                })
                .then(|| system::blank(kind, dir, Some(system::unreadable(kind))));
        }
        let install = Install::at(dir)?;
        let mut f = system::blank(kind, &install.dir, None);
        f.running = system::lock_held(&install.dir.join("lock")) == Some(true);
        let settings = match Settings::read(&install.dir) {
            Ok(s) => s,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    f.problem = Some(system::unreadable(kind));
                }
                Settings::default()
            }
        };
        f.control_port = super::rpc::listens(&settings, is_daemon(Some(&install.dir), None), None)
            .and_then(|l| l.port());
        match std::fs::read_dir(install.dir.join("torrents")) {
            Ok(entries) => {
                let n = entries
                    .flatten()
                    .filter(|e| super::is_torrent_file(&e.path()))
                    .count();
                f.torrents = Some(u32::try_from(n).unwrap_or(u32::MAX));
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                f.problem = Some(system::unreadable(kind));
            }
            // Installed, and never used for a torrent.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => f.torrents = Some(0),
            Err(_) => {}
        }
        Some(f)
    }
}
