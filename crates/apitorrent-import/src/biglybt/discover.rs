//! Where BiglyBT and Vuze keep their files, finding the installations on this machine,
//! telling whether one is running, and reaching it.
//!
//! Everything is in one folder:
//!
//! | | BiglyBT | Vuze |
//! |---|---|---|
//! | Linux | `~/.biglybt` | `~/.azureus` |
//! | Windows | `%APPDATA%\BiglyBT` | `%APPDATA%\Azureus` |
//! | macOS | `~/Library/Application Support/BiglyBT` | `…/Azureus` |
//!
//! The Java property `azureus.config.path` (BiglyBT's own `biglybt.config.path` too) names
//! another.
//!
//! While it runs it holds a lock on `.azlock` there. It can be controlled through a plugin,
//! Web Remote, which speaks Transmission's older RPC.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use apitorrent_types::{ClientKind, ClientLogin};

use super::settings::Settings;
use super::{DOWNLOADS, Error};
use crate::Found;
use crate::files::Files;
use crate::line::Line;
use crate::remote::{self, AskError, Installation};
use crate::system::{self, Client, Invocation, Places, Running, There, Uses};
use crate::transmission::rpc::{Listens, Rpc, Way};

/// The plugin's folder, and its name in the settings.
const PLUGIN: &str = "xmwebui";

/// One installation: its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub kind: ClientKind,
    pub dir: PathBuf,
    /// The machine it is on.
    pub files: Files,
}

impl Install {
    /// The installation `dir` belongs to: its folder, a folder in that, or the one that
    /// holds it.
    #[must_use]
    pub fn locate(kind: ClientKind, files: &Files, dir: &Path) -> Option<Self> {
        let at = |dir: &Path| Self::at(kind, files, dir);
        at(dir)
            .or_else(|| {
                let inside = dir.file_name().is_some_and(|n| {
                    ["active", "torrents", "plugins", "dlarchive"]
                        .iter()
                        .any(|d| n.eq_ignore_ascii_case(d))
                });
                inside.then(|| dir.parent().and_then(at)).flatten()
            })
            .or_else(|| {
                let names = Program(kind).names();
                [names.folder, names.hidden]
                    .iter()
                    .find_map(|n| at(&dir.join(n)))
            })
    }

    fn at(kind: ClientKind, files: &Files, dir: &Path) -> Option<Self> {
        let holds = |name: &str| {
            files.starts_with(&dir.join(name), b'd')
                || files.starts_with(&dir.join(format!("{name}.bak")), b'd')
        };
        let other = Program(match kind {
            ClientKind::Vuze => ClientKind::Biglybt,
            _ => ClientKind::Vuze,
        });
        // One that nothing was ever changed in has no settings. Its list is named the same in
        // both.
        let its = holds(Program(kind).names().settings)
            || holds(DOWNLOADS) && !holds(other.names().settings);
        its.then(|| Self {
            kind,
            dir: dir.to_path_buf(),
            files: files.clone(),
        })
    }

    pub(super) fn settings_file(&self) -> &'static str {
        Program(self.kind).names().settings
    }

    /// Whether the client runs with it.
    fn is_running(&self, places: &Places) -> Running {
        let by_process = system::running(places, &Program(self.kind), &self.dir);
        if matches!(by_process, Running::Yes(_)) {
            return by_process;
        }
        match system::lock_held(&self.files, &self.dir.join(".azlock")) {
            // Something holds it, though no process that can be seen says it does.
            Some(true) => Running::Maybe,
            // It also runs without it, where the folder can't have one.
            _ => by_process,
        }
    }

    /// Where its plugin listens.
    ///
    /// # Errors
    ///
    /// It isn't there, or is off.
    pub(super) fn listens(&self, settings: &Settings) -> Result<Listens, AskError> {
        let key = |name: &str| format!("Plugin.{PLUGIN}.{name}");
        if !self.files.is_dir(&self.dir.join("plugins").join(PLUGIN)) && !settings.has_any(&key(""))
        {
            return Err(AskError::NotInstalled);
        }
        if !settings.is_on(&format!("PluginInfo.{PLUGIN}.enabled"), true)
            || !settings.is_on(&key("Enable"), true)
        {
            return Err(AskError::Off);
        }
        Ok(Listens::Tcp {
            secure: settings
                .text(&key("Protocol"))
                .is_some_and(|p| p.eq_ignore_ascii_case("https")),
            host: remote::host_for(&settings.text(&key("Bind IP")).unwrap_or_default()),
            port: u16::try_from(settings.int(&key("Port"), 9091)).unwrap_or(9091),
            path: "/transmission/".to_owned(),
        })
    }
}

/// One of the two, as the take-over needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Of<const VUZE: bool>(pub Install);

pub type Biglybt = Of<false>;
pub type Vuze = Of<true>;

impl<const VUZE: bool> Installation for Of<VUZE> {
    type Remote = Rpc;
    type Way = Way;

    const KIND: ClientKind = if VUZE {
        ClientKind::Vuze
    } else {
        ClientKind::Biglybt
    };
    fn remote() -> Text {
        text!("Web Remote plugin")
    }
    /// It saves its list every few minutes, and a torrent started since looks stopped in it.
    const SAVES_STOPS: bool = false;

    fn locate(places: &Places, dir: &Path) -> Option<Self> {
        Install::locate(Self::KIND, &places.files, dir).map(Self)
    }

    fn running(places: &Places, install: Option<&Self>, dir: &Path) -> Running {
        match install {
            Some(i) => i.0.is_running(places),
            None => system::running(places, &Program(Self::KIND), dir),
        }
    }

    fn has_torrents(&self) -> bool {
        self.0.files.is_file(&self.0.dir.join(DOWNLOADS))
    }

    /// Every one it has may be running, whatever its files say: they are behind.
    fn saved_states(&self, ids: &[String]) -> Result<HashMap<String, bool>, Text> {
        let listed = super::listed(&self.0).map_err(Text::from)?;
        Ok(ids
            .iter()
            .filter(|id| listed.contains(*id))
            .map(|id| (id.clone(), false))
            .collect())
    }

    fn way(
        install: Option<&Self>,
        _run: Option<&Invocation>,
        login: Option<&ClientLogin>,
    ) -> Result<Way, AskError> {
        Way::to(Self::KIND, login, || {
            let install = &install
                .ok_or_else(|| AskError::Other(text!("its settings weren't found")))?
                .0;
            let settings = Settings::read(install).map_err(|e| AskError::Other(Text::from(e)))?;
            install.listens(&settings)
        })
    }

    async fn connect(line: &Line, way: Way) -> Result<Rpc, AskError> {
        Rpc::connect(line, way).await
    }
}

/// The places container images use.
fn usual(names: &Names) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/config"),
        Path::new("/config").join(names.hidden),
        Path::new("/root").join(names.hidden),
    ]
}

/// Another machine, with the places `kind` uses.
#[must_use]
pub fn places_there(kind: ClientKind, there: &There) -> Places {
    Places::there(there, usual(&Program(kind).names()))
}

/// This machine, with the places `kind` uses.
#[must_use]
pub fn places(kind: ClientKind) -> Places {
    let names = Program(kind).names();
    let dir = |var: &str| std::env::var_os(var).map(PathBuf::from);
    let mut candidates = Vec::new();
    if cfg!(windows) {
        candidates.extend(dir("APPDATA").map(|d| d.join(names.folder)));
    } else if cfg!(target_os = "linux") {
        candidates.extend(usual(&names));
        candidates.extend(dir("HOME").map(|h| h.join(names.hidden)));
    }
    Places::system(candidates)
}

/// The installations of `kind` in `places`, running ones first, then by name.
#[must_use]
pub fn discover(kind: ClientKind, places: &Places) -> Vec<Found> {
    system::discover(places, &Program(kind))
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn uses(kind: ClientKind, run: &Invocation) -> Uses {
    Program(kind).uses(&Files::here(), run)
}

/// One of the two programs.
struct Program(ClientKind);

/// What one of them calls things.
struct Names {
    /// Its folder on Windows and macOS.
    folder: &'static str,
    /// Its folder in a home directory on Linux.
    hidden: &'static str,
    settings: &'static str,
    /// Its programs, in lower case, and the Java classes and archives they run.
    programs: &'static [&'static str],
}

impl Program {
    fn names(&self) -> Names {
        if self.0 == ClientKind::Vuze {
            Names {
                folder: "Azureus",
                hidden: ".azureus",
                settings: "azureus.config",
                programs: &[
                    "azureus",
                    "vuze",
                    "azureus2.jar",
                    "org.gudy.azureus2.ui.swt.main",
                    "org.gudy.azureus2.ui.common.main",
                    "com.aelitis.azureus.ui.main",
                ],
            }
        } else {
            Names {
                folder: "BiglyBT",
                hidden: ".biglybt",
                settings: "biglybt.config",
                programs: &["biglybt", "biglybt.jar", "com.biglybt.ui.main"],
            }
        }
    }
}

impl Client for Program {
    fn kind(&self) -> ClientKind {
        self.0
    }

    fn is_program(&self, name: &str) -> bool {
        let name = name.to_ascii_lowercase();
        self.names()
            .programs
            .contains(&name.strip_suffix(".exe").unwrap_or(&name))
    }

    fn uses(&self, files: &Files, run: &Invocation) -> Uses {
        let given = ["-Dbiglybt.config.path", "-Dazureus.config.path"]
            .iter()
            .find_map(|o| run.option(None, o));
        if let Some(p) = given {
            return run.resolve(p).map_or(Uses::Unknown, Uses::This);
        }
        let names = self.names();
        let home = run
            .option(None, "-Duser.home")
            .map(PathBuf::from)
            .or_else(|| run.account_home.clone())
            .or_else(|| run.home.clone());
        let dir = if files.on_windows() {
            run.var("APPDATA")
                .map(PathBuf::from)
                .or_else(|| home.map(|h| h.join("AppData/Roaming")))
                .map(|d| d.join(names.folder))
        } else if files.on_mac() {
            home.map(|h| h.join("Library/Application Support").join(names.folder))
        } else {
            home.map(|h| h.join(names.hidden))
        };
        // Its own program sets the property itself on some systems, from a file.
        dir.map_or(Uses::Unknown, Uses::Likely)
    }

    fn in_home(&self, files: &Files) -> &[&str] {
        match (files.on_mac(), self.0) {
            _ if files.on_windows() => &[],
            (true, ClientKind::Vuze) => &["Library/Application Support/Azureus"],
            (true, _) => &["Library/Application Support/BiglyBT"],
            (false, ClientKind::Vuze) => &[".azureus"],
            (false, _) => &[".biglybt"],
        }
    }

    fn plain_names(&self) -> &[&str] {
        &[
            "BiglyBT",
            "Azureus",
            ".biglybt",
            ".azureus",
            "Roaming",
            "AppData",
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
            let names = self.names();
            return dir
                .file_name()
                .is_some_and(|n| {
                    n.eq_ignore_ascii_case(names.folder) || n.eq_ignore_ascii_case(names.hidden)
                })
                .then(|| system::blank(files, self.0, dir, Some(system::unreadable(self.0))));
        }
        let install = Install::at(self.0, files, dir)?;
        let mut f = system::blank(files, self.0, dir, None);
        f.running = system::lock_held(files, &dir.join(".azlock")) == Some(true);
        f.control_port = Settings::read(&install)
            .ok()
            .and_then(|s| install.listens(&s).ok())
            .and_then(|l| l.port());
        match super::listed(&install) {
            Ok(ids) => f.torrents = Some(u32::try_from(ids.len()).unwrap_or(u32::MAX)),
            Err(Error::Io { source, .. }) if denied(&source) => {
                f.problem = Some(system::unreadable(self.0));
            }
            Err(e) => f.problem = Some(Text::from(e)),
        }
        Some(f)
    }
}
