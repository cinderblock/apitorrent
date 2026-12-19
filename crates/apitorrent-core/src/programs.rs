//! Running a program when a torrent is added or finishes.
//!
//! Which program is the daemon's own option and nothing else: no setting and no API call can
//! choose it, or anyone who can reach the web UI could run programs on the server.
//!
//! A torrent's name is whatever a stranger called it. It never reaches a command line or a
//! shell: the program is started directly, with the arguments it was configured with, and
//! learns about the torrent from environment variables ([`variables`]). Batch files are
//! refused, because `cmd` runs what a variable expands to.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::str::FromStr;
use std::sync::Arc;

use tokio::sync::{Semaphore, broadcast};

use apitorrent_plugin_api::AppEvent;
use apitorrent_types::TorrentSummary;
use apitorrent_types::programs::ProgramsStatus;

use crate::{Core, events};

/// How many run at once; more wait their turn.
const AT_ONCE: usize = 4;

/// The longest name passed on. Systems limit a variable's length, and a program that can't
/// start is worse than a cut name.
const MAX_NAME: usize = 4096;

/// A program and its arguments, as the daemon's options give it: a full path, or a JSON list
/// of a full path and arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    path: PathBuf,
    args: Vec<String>,
}

impl FromStr for Program {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let words = if s.starts_with('[') {
            serde_json::from_str::<Vec<String>>(s)
                .map_err(|e| format!("not a JSON list of a program and its arguments: {e}"))?
        } else {
            vec![s.to_owned()]
        };
        let mut words = words.into_iter();
        let path = PathBuf::from(words.next().unwrap_or_default());
        if !path.is_absolute() {
            return Err(format!(
                "`{}` is not a full path. Give the program's full path, or a JSON list such as \
                 [\"/usr/bin/python3\", \"/opt/done.py\"]",
                path.display()
            ));
        }
        if run_by_cmd(&path) {
            return Err(format!(
                "{} runs in cmd, which would run parts of a torrent's name as commands. Use a \
                 program, or a PowerShell script: [\"C:\\\\Program Files\\\\PowerShell\\\\7\\\\pwsh.exe\", \
                 \"-File\", \"C:\\\\done.ps1\"]",
                path.display()
            ));
        }
        Ok(Self {
            path,
            args: words.collect(),
        })
    }
}

/// Batch files, and `cmd` itself.
fn run_by_cmd(path: &std::path::Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    // Windows ignores dots and spaces at the end of a name.
    let name = name.trim_end_matches(['.', ' ']);
    name == "cmd"
        || name == "cmd.exe"
        || std::path::Path::new(name)
            .extension()
            .is_some_and(|e| e == "bat" || e == "cmd")
}

impl Program {
    /// Whether there is a program to run at its path.
    pub fn check(&self) -> Result<(), String> {
        let at = self.path.display();
        let meta = std::fs::metadata(&self.path).map_err(|e| format!("{at}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{at} is not a file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if meta.permissions().mode() & 0o111 == 0 {
                return Err(format!("{at} is not executable (chmod +x)"));
            }
        }
        Ok(())
    }

    fn shown(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

/// What the daemon runs, and when.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Programs {
    pub on_added: Option<Program>,
    pub on_finished: Option<Program>,
}

/// What a program learns about the torrent.
fn variables(event: &str, space: String, t: &TorrentSummary) -> [(&'static str, String); 11] {
    // Systems can't pass a NUL in a variable.
    let clean = |s: &str| s.replace('\0', "");
    let mut name = clean(&t.name);
    if name.len() > MAX_NAME {
        let cut = (0..=MAX_NAME).rev().find(|&i| name.is_char_boundary(i));
        name.truncate(cut.unwrap_or_default());
    }
    let or_empty = |v: &Option<String>| clean(v.as_deref().unwrap_or_default());
    let path = match t.root.as_ref().unwrap_or(&t.name).as_str() {
        "" => t.save_path.clone(),
        root => Path::new(&t.save_path)
            .join(root)
            .to_string_lossy()
            .into_owned(),
    };
    [
        ("APITORRENT_EVENT", event.to_owned()),
        ("APITORRENT_SPACE", space),
        ("APITORRENT_TORRENT_ID", t.id.clone()),
        ("APITORRENT_TORRENT_NAME", name),
        ("APITORRENT_TORRENT_SAVE_PATH", clean(&t.save_path)),
        ("APITORRENT_TORRENT_PATH", clean(&path)),
        ("APITORRENT_TORRENT_LABEL", or_empty(&t.label)),
        ("APITORRENT_TORRENT_TAGS", clean(&t.tags.join(","))),
        ("APITORRENT_TORRENT_SIZE", t.size.to_string()),
        ("APITORRENT_TORRENT_INFO_HASH_V1", or_empty(&t.info_hash_v1)),
        ("APITORRENT_TORRENT_INFO_HASH_V2", or_empty(&t.info_hash_v2)),
    ]
}

/// Run it for one torrent and wait for it to end. Its output goes to the daemon's.
async fn run(program: Program, event: &'static str, space: String, torrent: TorrentSummary) {
    let mut cmd = tokio::process::Command::new(&program.path);
    // The daemon's own options aren't the program's business.
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("APITORRENT_") {
            cmd.env_remove(key);
        }
    }
    cmd.args(&program.args)
        .envs(variables(event, space, &torrent))
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        /// Don't open a console window for a console program.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let path = program.path.display();
    match cmd.status().await {
        Ok(status) if status.success() => {
            tracing::info!(torrent = %torrent.id, program = %path, "ran the program for a torrent that was {event}");
        }
        Ok(status) => {
            tracing::warn!(torrent = %torrent.id, program = %path, %status, "the program for a torrent that was {event} failed");
        }
        Err(e) => {
            tracing::error!(torrent = %torrent.id, program = %path, error = %e, "could not run the program for a torrent that was {event}");
        }
    }
}

async fn follow(core: Core, programs: Programs, mut events: broadcast::Receiver<AppEvent>) {
    let slots = Arc::new(Semaphore::new(AT_ONCE));
    loop {
        let (program, event, torrent) = match events.recv().await {
            // Torrents brought over from another client aren't news.
            Ok(AppEvent::TorrentAdded { torrent }) if torrent.imported_at.is_none() => {
                (&programs.on_added, "added", torrent)
            }
            Ok(AppEvent::TorrentFinished { torrent }) => {
                (&programs.on_finished, "finished", torrent)
            }
            Ok(_) => continue,
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                tracing::error!(
                    missed,
                    "too much happened at once: no program ran for some torrents"
                );
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Some(program) = program.clone() else {
            continue;
        };
        let space = core
            .spaces()
            .into_iter()
            .find(|s| s.id == torrent.space)
            .map(|s| s.slug)
            .unwrap_or_default();
        let slots = slots.clone();
        tokio::spawn(async move {
            let _slot = slots.acquire_owned().await;
            run(program, event, space, torrent).await;
        });
    }
}

impl Core {
    /// Run these programs from now on. The daemon's options name them, once, at start.
    pub fn run_programs(&self, programs: Programs) {
        if programs == Programs::default() {
            return;
        }
        if self.inner.programs.set(programs.clone()).is_err() {
            tracing::error!("the programs to run are already set");
            return;
        }
        let events = events::stream(self, None).subscribe();
        tokio::spawn(follow(self.clone(), programs, events));
    }

    /// Which programs run, for showing. Their arguments, which may hold a password, are left
    /// out.
    pub fn programs(&self) -> ProgramsStatus {
        let shown = |p: &Option<Program>| p.as_ref().map(Program::shown);
        self.inner
            .programs
            .get()
            .map_or_else(ProgramsStatus::default, |p| ProgramsStatus {
                on_added: shown(&p.on_added),
                on_finished: shown(&p.on_finished),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::tests::summary;
    use apitorrent_types::TorrentState;

    #[cfg(windows)]
    const ROOT: &str = "C:\\";
    #[cfg(not(windows))]
    const ROOT: &str = "/";

    #[test]
    fn a_full_path_or_a_json_list() {
        // Spaces are part of the path: nothing is split.
        let path = format!("{ROOT}my scripts/done --now");
        let p: Program = path.parse().unwrap();
        assert_eq!((p.path, p.args), (PathBuf::from(path), Vec::new()));

        let json = serde_json::json!([format!("{ROOT}bin/python3"), "a b.py", "$HOME"]);
        let p: Program = json.to_string().parse().unwrap();
        assert_eq!(p.path, PathBuf::from(format!("{ROOT}bin/python3")));
        assert_eq!(p.args, ["a b.py", "$HOME"]);

        for bad in [
            "",
            "[]",
            "done.sh",
            "./done.sh",
            "[\"done.sh\"]",
            "[1]",
            "[",
        ] {
            assert!(bad.parse::<Program>().is_err(), "{bad}");
        }
        for cmd in ["done.bat", "DONE.CMD", "done.bat. ", "cmd.exe", "cmd"] {
            let e = format!("{ROOT}{cmd}").parse::<Program>().unwrap_err();
            assert!(e.contains("runs in cmd"), "{cmd}: {e}");
        }
    }

    #[test]
    fn checks_that_it_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| Program {
            path: dir.path().join(name),
            args: Vec::new(),
        };
        assert!(at("missing").check().is_err());
        assert!(at("").check().unwrap_err().contains("not a file"));
        std::fs::write(dir.path().join("file"), "").unwrap();
        assert_eq!(at("file").check().is_ok(), cfg!(windows));
    }

    #[test]
    fn names_are_made_passable_and_nothing_else() {
        let named = |name: &str| {
            let t = TorrentSummary {
                name: name.to_owned(),
                ..summary(TorrentState::Seeding, None)
            };
            variables("added", "default".into(), &t)
                .into_iter()
                .find(|(k, _)| *k == "APITORRENT_TORRENT_NAME")
                .unwrap()
                .1
        };
        assert_eq!(named("$(id); `id` \"%PATH%\""), "$(id); `id` \"%PATH%\"");
        assert_eq!(named("a\0b"), "ab");
        assert_eq!(named(&"é".repeat(MAX_NAME)).len(), MAX_NAME);
    }
}
