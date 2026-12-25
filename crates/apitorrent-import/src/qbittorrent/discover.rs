//! Where qBittorrent keeps its files, finding the installations on this machine, and telling
//! whether one is running.
//!
//! qBittorrent has a config and a data directory (`base/profile_p.cpp`):
//!
//! | | config | data |
//! |---|---|---|
//! | Linux | `~/.config/qBittorrent` | `~/.local/share/qBittorrent` (older: `~/.local/share/data/qBittorrent`) |
//! | Windows | `%APPDATA%\qBittorrent` | `%LOCALAPPDATA%\qBittorrent` |
//! | macOS | `~/Library/Preferences/qBittorrent`, with the settings in `~/.config/qBittorrent` | `~/Library/Application Support/qBittorrent` |
//! | `--profile DIR` | `DIR/qBittorrent/config` | `DIR/qBittorrent/data` |
//!
//! Container images set `XDG_CONFIG_HOME` and `XDG_DATA_HOME` to one folder, so both are the
//! same. `--configuration NAME` makes `qBittorrent` `qBittorrent_NAME` throughout.
//!
//! A running qBittorrent keeps `lockfile` in its config directory locked.

use apitorrent_text::{Text, text};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use apitorrent_types::{ClientKind, ClientLogin};

use super::web::{Way, Web};
use super::{Category, FOLLOW, ShareLimits, Unfinished, database};
use crate::Found;
use crate::files::Files;
use crate::ini::Ini;
use crate::line::Line;
use crate::remote::{AskError, Installation};
use crate::system::{self, Client, Invocation, Places, Running, There, Uses};

const NAME: &str = "qBittorrent";

/// One installation's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// The folder that stands for it: the profile's, else the config directory, else the
    /// data directory.
    pub root: PathBuf,
    /// Holds `lockfile` and `categories.json`.
    pub config: PathBuf,
    /// The settings file, when there is one.
    pub settings_file: Option<PathBuf>,
    /// Holds `BT_backup` or `torrents.db`; `None` when it has no torrents yet, or they
    /// weren't found.
    pub data: Option<PathBuf>,
    /// What the relative paths in a portable profile are under.
    pub base: PathBuf,
    /// The machine all of it is on.
    pub files: Files,
}

fn settings_in(files: &Files, dir: &Path) -> Option<PathBuf> {
    ["qBittorrent.conf", "qBittorrent.ini"]
        .iter()
        .map(|f| dir.join(f))
        .find(|f| files.is_file(f))
}

fn has_torrents(files: &Files, dir: &Path) -> bool {
    files.is_dir(&dir.join("BT_backup")) || files.is_file(&dir.join("torrents.db"))
}

impl Install {
    /// The installation `dir` belongs to: its config or data directory, its profile's, or
    /// the folder one of those is in.
    #[must_use]
    pub fn locate(files: &Files, dir: &Path) -> Option<Self> {
        Self::at(files, dir).or_else(|| {
            // The folder around it: a `--profile` folder, or a container's `/config`.
            Self::at(files, &dir.join(NAME))
        })
    }

    fn at(files: &Files, dir: &Path) -> Option<Self> {
        let profile = |base: &Path| {
            let (config, data) = (base.join("config"), base.join("data"));
            let settings_file = settings_in(files, &config);
            (settings_file.is_some() || has_torrents(files, &data)).then(|| Self {
                root: base.to_path_buf(),
                data: has_torrents(files, &data).then_some(data),
                config,
                settings_file,
                base: base.to_path_buf(),
                files: files.clone(),
            })
        };
        if let Some(p) = profile(dir) {
            return Some(p);
        }
        let name = dir.file_name()?;
        // One of a profile's two halves.
        if (name == "config" || name == "data")
            && let Some(p) = dir.parent().and_then(profile)
            && p.settings_file.is_some()
            && p.data.is_some()
        {
            return Some(p);
        }
        let settings_file = settings_in(files, dir);
        let holds = has_torrents(files, dir);
        if settings_file.is_some() {
            let data = if holds {
                Some(dir.to_path_buf())
            } else {
                data_for(dir).into_iter().find(|d| has_torrents(files, d))
            };
            let config = mac_config_for(files, dir).unwrap_or_else(|| dir.to_path_buf());
            return Some(Self {
                root: dir.to_path_buf(),
                config,
                settings_file,
                data,
                base: dir.to_path_buf(),
                files: files.clone(),
            });
        }
        if !holds {
            return None;
        }
        // Only its torrents: the settings are where they go with it.
        let found = config_for(dir)
            .into_iter()
            .find_map(|c| settings_in(files, &c).map(|s| (c, s)));
        Some(match found {
            Some((c, s)) => Self {
                root: c.clone(),
                config: mac_config_for(files, &c).unwrap_or_else(|| c.clone()),
                settings_file: Some(s),
                data: Some(dir.to_path_buf()),
                base: c,
                files: files.clone(),
            },
            None => Self {
                root: dir.to_path_buf(),
                config: dir.to_path_buf(),
                settings_file: None,
                data: Some(dir.to_path_buf()),
                base: dir.to_path_buf(),
                files: files.clone(),
            },
        })
    }

    /// Its settings; empty when it has no settings file.
    pub fn settings(&self) -> std::io::Result<Ini> {
        let Some(path) = &self.settings_file else {
            return Ok(Ini::default());
        };
        self.files
            .read(path)
            .map(|b| Ini::parse(&String::from_utf8_lossy(&b)))
    }

    /// Whether its torrents are in `torrents.db` rather than `BT_backup`. The other may be
    /// left from before it was changed.
    #[must_use]
    pub fn uses_database(&self, settings: &Ini) -> bool {
        let Some(data) = &self.data else { return false };
        let there = self.files.is_file(&data.join("torrents.db"));
        let chosen = settings
            .text("BitTorrent/Session/ResumeDataStorageType")
            .is_some_and(|v| v == "SQLite" || v == "1");
        there && (chosen || !self.files.is_dir(&data.join("BT_backup")))
    }

    pub(super) fn categories(&self) -> Result<BTreeMap<String, Category>, Text> {
        let bytes = match self.files.read(&self.config.join("categories.json")) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(Text::of(&e)),
        };
        let json: BTreeMap<String, serde_json::Value> =
            serde_json::from_slice(&bytes).map_err(|e| Text::of(&e))?;
        Ok(json
            .into_iter()
            .map(|(name, c)| {
                let text = |key: &str| {
                    c.get(key)
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let number = |key: &str| {
                    c.get(key)
                        .and_then(serde_json::Value::as_f64)
                        .unwrap_or(FOLLOW)
                };
                let word = |key: &str| Some(text(key)).filter(|w| !w.is_empty());
                let d = ShareLimits::default();
                let category = Category {
                    // Before 4.4 it was `save_path` too; before that only the path itself.
                    save_path: c.as_str().map_or_else(|| text("save_path"), str::to_owned),
                    unfinished: match c.get("download_path") {
                        Some(serde_json::Value::Bool(true)) => Unfinished::In(String::new()),
                        Some(serde_json::Value::String(p)) => Unfinished::In(p.clone()),
                        _ => Unfinished::NotSaid,
                    },
                    limits: ShareLimits {
                        ratio: number("ratio_limit"),
                        seeding: number("seeding_time_limit"),
                        inactive: number("inactive_seeding_time_limit"),
                        mode: word("share_limits_mode").unwrap_or(d.mode),
                        action: word("share_limit_action").unwrap_or(d.action),
                    },
                };
                (name, category)
            })
            .collect())
    }

    /// Whether qBittorrent runs with it.
    pub(super) fn is_running(&self, places: &Places) -> Running {
        let by_process = system::running(places, &Qbittorrent, &self.root);
        if matches!(by_process, Running::Yes(_)) {
            return by_process;
        }
        match system::lock_held(&self.files, &self.config.join("lockfile")) {
            // Something holds it, though no process that can be seen says it does.
            Some(true) => Running::Maybe,
            // The lock settles it: the process there is another installation's.
            Some(false) if cfg!(unix) => Running::No,
            _ => by_process,
        }
    }
}

impl Installation for Install {
    type Remote = Web;
    type Way = Way;

    const KIND: ClientKind = ClientKind::Qbittorrent;
    fn remote() -> Text {
        text!("Web UI")
    }

    fn locate(places: &Places, dir: &Path) -> Option<Self> {
        Self::locate(&places.files, dir)
    }

    fn running(places: &Places, install: Option<&Self>, dir: &Path) -> Running {
        match install {
            Some(i) => i.is_running(places),
            None => system::running(places, &Qbittorrent, dir),
        }
    }

    fn has_torrents(&self) -> bool {
        self.data.is_some()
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

    async fn connect(line: &Line, way: Way) -> Result<Web, AskError> {
        Web::connect(line, way).await
    }
}

/// Where the data directory is for a config directory.
fn data_for(config: &Path) -> Vec<PathBuf> {
    let (Some(name), Some(parent)) = (config.file_name(), config.parent()) else {
        return Vec::new();
    };
    let Some(home) = parent.parent() else {
        return Vec::new();
    };
    match parent.file_name().map(|n| n.to_string_lossy()).as_deref() {
        Some(".config") => vec![
            home.join(".local/share").join(name),
            home.join(".local/share/data").join(name),
            home.join("Library/Application Support").join(name),
        ],
        // Flatpak: `~/.var/app/<app>/config/qBittorrent`.
        Some("config") => vec![home.join("data").join(name)],
        Some("Roaming") => vec![home.join("Local").join(name)],
        _ => Vec::new(),
    }
}

/// Where the settings are for a data directory.
fn config_for(data: &Path) -> Vec<PathBuf> {
    let Some(name) = data.file_name() else {
        return Vec::new();
    };
    let up = |n: usize| data.ancestors().nth(n).map(Path::to_path_buf);
    let mut out = Vec::new();
    if data.parent().is_some_and(|p| p.ends_with(".local/share")) {
        out.extend(up(3).map(|h| h.join(".config")));
    }
    if data
        .parent()
        .is_some_and(|p| p.ends_with(".local/share/data"))
    {
        out.extend(up(4).map(|h| h.join(".config")));
    }
    if data
        .parent()
        .is_some_and(|p| p.ends_with("Library/Application Support"))
    {
        out.extend(up(3).map(|h| h.join(".config")));
    }
    match data
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy())
        .as_deref()
    {
        Some("data") => out.extend(up(2).map(|h| h.join("config"))),
        Some("Local") => out.extend(up(2).map(|h| h.join("Roaming"))),
        _ => {}
    }
    out.into_iter().map(|d| d.join(name)).collect()
}

/// On macOS the settings file is apart from the rest of the config directory.
fn mac_config_for(files: &Files, settings_dir: &Path) -> Option<PathBuf> {
    let parent = settings_dir.parent()?;
    if !parent.ends_with(".config") {
        return None;
    }
    let dir = parent
        .parent()?
        .join("Library/Preferences")
        .join(settings_dir.file_name()?);
    files.is_dir(&dir).then_some(dir)
}

/// The places qBittorrent's packages use.
const USUAL: [&str; 6] = [
    "/var/lib/qbittorrent/.config/qBittorrent",
    "/var/lib/qbittorrent/qBittorrent",
    "/var/lib/qBittorrent/qBittorrent",
    "/var/lib/qbittorrent-nox/.config/qBittorrent",
    "/root/.config/qBittorrent",
    // Container images.
    "/config/qBittorrent",
];

/// Another machine, with the places qBittorrent's packages use.
#[must_use]
pub fn places_there(there: &There) -> Places {
    Places::there(there, USUAL.map(PathBuf::from).to_vec())
}

/// This machine, with the places qBittorrent's packages use.
#[must_use]
pub fn places() -> Places {
    let mut candidates = USUAL.map(PathBuf::from).to_vec();
    for (var, rest) in [
        ("XDG_CONFIG_HOME", "qBittorrent"),
        ("HOME", ".config/qBittorrent"),
        ("APPDATA", "qBittorrent"),
    ] {
        if let Some(dir) = std::env::var_os(var) {
            candidates.push(PathBuf::from(dir).join(rest));
        }
    }
    Places::system(candidates)
}

/// The qBittorrent installations in `places`, running ones first, then by name.
#[must_use]
pub fn discover(places: &Places) -> Vec<Found> {
    system::discover(places, &Qbittorrent)
}

pub(super) struct Qbittorrent;

impl Client for Qbittorrent {
    fn kind(&self) -> ClientKind {
        ClientKind::Qbittorrent
    }

    fn is_program(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        // Nix wraps programs, as `.qbittorrent-nox-wrapped`.
        let name = name
            .trim_start_matches('.')
            .trim_end_matches(".exe")
            .trim_end_matches("-wrapped");
        matches!(name, "qbittorrent" | "qbittorrent-nox")
    }

    fn uses(&self, files: &Files, run: &Invocation) -> Uses {
        let name = match run
            .option(None, "--configuration")
            .or_else(|| run.var("QBT_CONFIGURATION"))
        {
            Some(n) => format!("{NAME}_{n}"),
            None => NAME.to_owned(),
        };
        if let Some(p) = run
            .option(None, "--profile")
            .or_else(|| run.var("QBT_PROFILE"))
        {
            return run
                .resolve(p)
                .map_or(Uses::Unknown, |p| Uses::This(p.join(name)));
        }
        // Portable: a `profile` folder beside the program.
        if let Some(p) = run
            .program
            .parent()
            .filter(|d| d.has_root())
            .map(|d| d.join("profile"))
            .filter(|p| files.is_dir(p))
        {
            return Uses::This(p.join(name));
        }
        let home = run.home.as_ref();
        let dir = if files.on_windows() {
            run.var("APPDATA")
                .map(PathBuf::from)
                .or_else(|| home.map(|h| h.join("AppData/Roaming")))
        } else {
            run.var("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| home.map(|h| h.join(".config")))
        };
        match dir.map(|d| d.join(name)) {
            None => Uses::Unknown,
            Some(d) if run.env.is_some() => Uses::This(d),
            // Its environment, which can't be read, may name another.
            Some(d) => Uses::Likely(d),
        }
    }

    fn in_home(&self, files: &Files) -> &[&str] {
        if files.on_windows() {
            &[]
        } else {
            &[
                ".config/qBittorrent",
                ".var/app/org.qbittorrent.qBittorrent/config/qBittorrent",
            ]
        }
    }

    fn plain_names(&self) -> &[&str] {
        &["qBittorrent", "Roaming", "AppData"]
    }

    fn inspect(&self, places: &Places, dir: &Path) -> Option<Found> {
        let files = &places.files;
        let denied = |r: std::io::Result<()>| {
            r.is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
        };
        let kind = ClientKind::Qbittorrent;
        if !files.is_dir(dir) {
            return None;
        }
        // A directory we can't list: we can't tell whose it is, unless it has the name.
        if denied(files.read_dir(dir).map(|_| ())) {
            return dir
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(NAME))
                .then(|| system::blank(files, kind, dir, Some(system::unreadable(kind))));
        }
        let install = Install::at(files, dir)?;
        let mut f = system::blank(files, kind, &install.root, None);
        f.running = system::lock_held(files, &install.config.join("lockfile")) == Some(true);
        let settings = match install.settings() {
            Ok(ini) => ini,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                f.problem = Some(system::unreadable(kind));
                Ini::default()
            }
            Err(_) => Ini::default(),
        };
        f.control_port = super::web::listens(&settings, None).map(|l| l.port);
        let Some(data) = &install.data else {
            // Installed, and never used for a torrent.
            f.torrents = Some(0);
            return Some(f);
        };
        if install.uses_database(&settings) {
            f.torrents = database::count(files, &data.join("torrents.db")).ok();
        } else {
            match files.read_dir(&data.join("BT_backup")) {
                Ok(entries) => {
                    let n = entries
                        .iter()
                        .filter(|e| e.path.extension().is_some_and(|x| x == "fastresume"))
                        .count();
                    f.torrents = Some(u32::try_from(n).unwrap_or(u32::MAX));
                }
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                    f.problem = Some(system::unreadable(kind));
                }
                Err(_) => {}
            }
        }
        Some(f)
    }
}
