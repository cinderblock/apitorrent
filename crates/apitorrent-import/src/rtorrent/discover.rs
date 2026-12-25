//! Where rTorrent keeps its torrents, finding the installations on this machine, and telling
//! whether one is running.
//!
//! An installation is its session directory, which is wherever its configuration says. The
//! configuration is in the user's home (`~/.rtorrent.rc` or
//! `~/.config/rtorrent/rtorrent.rc`) or named on the command line, so it is found first, and
//! from the session directory it is looked for nearby, then in every home.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use apitorrent_types::{ClientKind, ClientLogin};

use super::config::{self, Config};
use super::rpc::{Rpc, Way};
use crate::Found;
use crate::files::Files;
use crate::line::Line;
use crate::remote::{AskError, Installation};
use crate::system::{self, Client, Invocation, Places, Running, There, Uses};

/// Who runs with the session directory. Gone when nobody does, unless it crashed.
const LOCK: &str = "rtorrent.lock";

/// One installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// Its session directory.
    pub session: PathBuf,
    /// The configuration file that names it, when that was found.
    pub config: Option<PathBuf>,
    /// The machine it is on.
    pub files: Files,
}

impl Install {
    /// The installation `dir` belongs to: its session directory, or a directory with its
    /// configuration.
    ///
    /// `places` say where else on the machine its configuration can be.
    #[must_use]
    pub fn locate(places: &Places, dir: &Path) -> Option<Self> {
        let files = &places.files;
        let config = config_near(files, dir).filter(|_| files.is_dir(dir));
        // A new one has nothing in it yet, and is known by its configuration.
        if config.is_some() || is_session(files, dir) {
            return Some(Self {
                session: dir.to_path_buf(),
                config: config.or_else(|| config_elsewhere(dir, places)),
                files: files.clone(),
            });
        }
        config::files_in(files, dir)
            .find_map(|file| {
                let session = Config::read(files, &file).ok()?.session()?;
                files.is_dir(&session).then(|| Self {
                    session,
                    config: Some(file),
                    files: files.clone(),
                })
            })
            .or_else(|| {
                ["session", ".session"]
                    .iter()
                    .map(|n| dir.join(n))
                    .find(|d| is_session(files, d))
                    .map(|session| Self {
                        config: config_near(files, &session)
                            .or_else(|| config_elsewhere(&session, places)),
                        session,
                        files: files.clone(),
                    })
            })
    }

    /// Its configuration, when it was found and can be read.
    pub(super) fn read_config(&self) -> Option<Config> {
        Config::read(&self.files, self.config.as_deref()?).ok()
    }

    /// Whether rTorrent runs with it.
    pub(super) fn is_running(&self, places: &Places) -> Running {
        let by_process = system::running(places, &RTorrent, &self.session);
        if matches!(by_process, Running::Yes(_)) {
            return by_process;
        }
        if locked(&self.session, places) {
            // No process that can be seen says it does: it may be in a container.
            Running::Maybe
        } else {
            by_process
        }
    }
}

/// Whether `dir` is a session directory. Its files are named by the id in capitals, which
/// no other client does.
fn is_session(files: &Files, dir: &Path) -> bool {
    files.is_file(&dir.join(LOCK))
        || files
            .read_dir(dir)
            .is_ok_and(|entries| entries.iter().any(|e| super::is_torrent_file(&e.path)))
}

/// The configuration that names this session directory, from the directories around it.
fn config_near(files: &Files, session: &Path) -> Option<PathBuf> {
    session
        .ancestors()
        .skip(1)
        .take(4)
        .flat_map(|dir| config::files_in(files, dir))
        .find(|file| names(files, file, session))
}

/// The configuration that names this session directory: the one its process reads, or one
/// in somebody's home.
fn config_elsewhere(session: &Path, places: &Places) -> Option<PathBuf> {
    let files = &places.files;
    if let Running::Yes(p) = system::running(places, &RTorrent, session)
        && let Some(file) = config::file_of(files, &p.run)
    {
        return Some(file);
    }
    system::homes(places)
        .iter()
        .flat_map(|h| config::files_in(files, h))
        .find(|file| names(files, file, session))
}

/// Whether a configuration file has this as its session directory.
fn names(files: &Files, file: &Path, session: &Path) -> bool {
    Config::read(files, file)
        .ok()
        .and_then(|c| c.session())
        .is_some_and(|s| files.canonical(&s) == files.canonical(session))
}

/// Whether the lock file in a session directory is of a running rTorrent, or may be.
fn locked(session: &Path, places: &Places) -> bool {
    let files = &places.files;
    let text = match files.read_to_string(&session.join(LOCK)) {
        Ok(t) => t,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    // `host:+pid`. On another host, or in a container, there is no telling.
    let holder = text
        .trim()
        .rsplit_once(":+")
        .and_then(|(host, pid)| Some((host, pid.parse::<u32>().ok()?)));
    match holder {
        Some((host, pid)) if Some(host) == name_of(files).as_deref() => is_alive(places, pid),
        _ => true,
    }
}

/// The machine's name, as rTorrent writes it.
fn name_of(files: &Files) -> Option<String> {
    if files.is_here() {
        return host_name();
    }
    let name = files.read_to_string(Path::new("/proc/sys/kernel/hostname"));
    name.ok().map(|n| n.trim().to_owned())
}

/// This machine's.
#[cfg(unix)]
pub(super) fn host_name() -> Option<String> {
    rustix::system::uname()
        .nodename()
        .to_str()
        .ok()
        .map(str::to_owned)
}

#[cfg(not(unix))]
pub(super) fn host_name() -> Option<String> {
    None
}

fn is_alive(places: &Places, pid: u32) -> bool {
    match &places.proc {
        Some(proc) => places.files.exists(&proc.join(pid.to_string())),
        None => signals_reach(pid),
    }
}

#[cfg(unix)]
fn signals_reach(pid: u32) -> bool {
    use rustix::io::Errno;
    use rustix::process::{Pid, test_kill_process};
    i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .is_some_and(|p| test_kill_process(p) != Err(Errno::SRCH))
}

#[cfg(not(unix))]
fn signals_reach(_pid: u32) -> bool {
    true
}

impl Installation for Install {
    type Remote = Rpc;
    type Way = Way;

    const KIND: ClientKind = ClientKind::Rtorrent;
    fn remote() -> Text {
        text!("remote control (SCGI)")
    }
    // It saves them every 20 minutes, so a start may be missing for that long, and the files
    // are never older.
    const SAVES_STOPS: bool = false;

    fn locate(places: &Places, dir: &Path) -> Option<Self> {
        Self::locate(places, dir)
    }

    fn running(places: &Places, install: Option<&Self>, dir: &Path) -> Running {
        match install {
            Some(i) => i.is_running(places),
            None => system::running(places, &RTorrent, dir),
        }
    }

    fn has_torrents(&self) -> bool {
        self.files.is_dir(&self.session)
    }

    fn saved_states(&self, ids: &[String]) -> Result<HashMap<String, bool>, Text> {
        super::saved_states(self, ids).map_err(Text::from)
    }

    fn way(
        install: Option<&Self>,
        run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> Result<Way, AskError> {
        Way::find(install, run, login)
    }

    async fn connect(line: &Line, way: Way) -> Result<Rpc, AskError> {
        Rpc::connect(line, way).await
    }
}

/// The places rTorrent's packages and container images use.
const USUAL: [&str; 5] = [
    "/root",
    "/var/lib/rtorrent",
    "/config/rtorrent",
    "/data/rtorrent",
    "/downloads/.session",
];

/// Another machine, with the places rTorrent's packages and container images use.
#[must_use]
pub fn places_there(there: &There) -> Places {
    Places::there(there, USUAL.map(PathBuf::from).to_vec())
}

/// This machine, with the places rTorrent's packages and container images use.
#[must_use]
pub fn places() -> Places {
    let mut candidates = USUAL.map(PathBuf::from).to_vec();
    let dir = |var: &str| std::env::var_os(var).map(PathBuf::from);
    candidates.extend(dir("XDG_CONFIG_HOME"));
    candidates.extend(dir("HOME"));
    Places::system(candidates)
}

/// The rTorrent installations in `places`, running ones first, then by name.
#[must_use]
pub fn discover(places: &Places) -> Vec<Found> {
    let mut found = system::discover(places, &RTorrent);
    for f in &mut found {
        f.running |= locked(&f.config_dir, places);
    }
    found.sort_by(|a, b| b.running.cmp(&a.running).then_with(|| a.name.cmp(&b.name)));
    found
}

pub(super) struct RTorrent;

impl Client for RTorrent {
    fn kind(&self) -> ClientKind {
        ClientKind::Rtorrent
    }

    fn is_program(&self, name: &str) -> bool {
        // Nix wraps programs, as `.rtorrent-wrapped`.
        name.trim_start_matches('.').trim_end_matches("-wrapped") == "rtorrent"
    }

    fn uses(&self, files: &Files, run: &Invocation) -> Uses {
        match Config::of(files, run).and_then(|c| c.session()) {
            None => Uses::Unknown,
            Some(d) if run.env.is_some() => Uses::This(d),
            // Its environment, which can't be read, may name another configuration.
            Some(d) => Uses::Likely(d),
        }
    }

    fn in_home(&self, _: &Files) -> &[&str] {
        // The configuration in each says where the session is.
        &["", "rtorrent"]
    }

    fn plain_names(&self) -> &[&str] {
        &["session", ".session", "rtorrent", ".rtorrent"]
    }

    fn inspect(&self, places: &Places, dir: &Path) -> Option<Found> {
        let files = &places.files;
        let kind = ClientKind::Rtorrent;
        let install = Install::locate(places, dir)?;
        let mut f = system::blank(files, kind, &install.session, None);
        f.control_port = install
            .read_config()
            .and_then(|c| c.address())
            .map(|(_, port)| port);
        match files.read_dir(&install.session) {
            Ok(entries) => {
                let n = entries
                    .iter()
                    .filter(|e| super::is_torrent_file(&e.path))
                    .count();
                f.torrents = Some(u32::try_from(n).unwrap_or(u32::MAX));
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                f.problem = Some(system::unreadable(kind));
            }
            Err(_) => {}
        }
        Some(f)
    }
}
