//! Finding the Deluge installations on this machine (see `apitorrent_import::system`).
//!
//! A config directory is `deluged`'s `-c`/`--config` argument, or its user's
//! `~/.config/deluge` when it has none; `%APPDATA%\deluge` on Windows. It is Deluge's if it
//! holds `core.conf` or a `state` directory.

use std::path::{Path, PathBuf};

use apitorrent_import::Found;
use apitorrent_import::files::Files;
use apitorrent_import::system::{self, Client, Invocation, There, Uses};
use apitorrent_types::ClientKind;

pub use apitorrent_import::system::Places;

/// The places Deluge's packages use.
const USUAL: [&str; 4] = [
    "/var/lib/deluged/config",
    "/var/lib/deluged",
    "/var/lib/deluge/.config/deluge",
    "/root/.config/deluge",
];

/// Another machine, with the places Deluge's packages use.
#[must_use]
pub fn places_there(there: &There) -> Places {
    Places::there(there, USUAL.map(PathBuf::from).to_vec())
}

/// This machine, with the places Deluge's packages use.
#[must_use]
pub fn places() -> Places {
    let mut candidates = USUAL.map(PathBuf::from).to_vec();
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".config/deluge"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        candidates.push(PathBuf::from(appdata).join("deluge"));
    }
    Places::system(candidates)
}

/// The Deluge installations in `places`, running ones first, then by name.
#[must_use]
pub fn discover(places: &Places) -> Vec<Found> {
    system::discover(places, &Deluge)
}

struct Deluge;

impl Client for Deluge {
    fn kind(&self) -> ClientKind {
        ClientKind::Deluge
    }

    fn is_program(&self, name: &str) -> bool {
        matches!(name, "deluged" | "deluged.exe" | "deluged-script.py")
    }

    fn uses(&self, files: &Files, run: &Invocation) -> Uses {
        let dir = match run.option(Some("-c"), "--config") {
            Some(given) => run.resolve(given),
            None if files.on_windows() => {
                run.var("APPDATA").map(|a| PathBuf::from(a).join("deluge"))
            }
            None => run.home.as_ref().map(|h| h.join(".config/deluge")),
        };
        dir.map_or(Uses::Unknown, Uses::This)
    }

    fn in_home(&self, _: &Files) -> &[&str] {
        &[".config/deluge"]
    }

    fn plain_names(&self) -> &[&str] {
        &["deluge"]
    }

    fn inspect(&self, places: &Places, dir: &Path) -> Option<Found> {
        inspect(&places.files, dir)
    }
}

/// A Deluge config directory, or `None` if `dir` isn't one (or doesn't exist).
fn inspect(files: &Files, dir: &Path) -> Option<Found> {
    let core = dir.join("core.conf");
    let state = dir.join("state");
    let blank = |problem| system::blank(files, ClientKind::Deluge, dir, problem);
    let unreadable = || system::unreadable(ClientKind::Deluge);
    if !files.is_dir(dir) {
        return None;
    }
    // A directory we can't list: Deluge's or not, we can't tell, unless it is named like it.
    match files.read_dir(dir) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let looks = dir.ends_with(".config/deluge")
                || dir.ends_with("deluged")
                || dir.ends_with("deluged/config");
            return looks.then(|| blank(Some(unreadable())));
        }
        Err(_) => return None,
    }
    let has_core = files.is_file(&core);
    if !has_core && !files.is_dir(&state) {
        return None;
    }
    let mut f = blank(None);
    match crate::read_config(files, &core) {
        Ok(c) => {
            f.control_port = c
                .get("daemon_port")
                .and_then(serde_json::Value::as_u64)
                .and_then(|p| u16::try_from(p).ok());
        }
        Err(e) if has_core && e.kind() == std::io::ErrorKind::PermissionDenied => {
            f.problem = Some(unreadable());
        }
        Err(_) => {}
    }
    match crate::count(files, &state) {
        Ok(n) => f.torrents = Some(u32::try_from(n).unwrap_or(u32::MAX)),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            f.problem = Some(unreadable());
        }
        Err(_) => {}
    }
    Some(f)
}

/// A `deluged` process running with a given config directory, and where its command line
/// told it to listen for clients.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Running {
    /// `-p`/`--port`: overrides `core.conf`'s `daemon_port`.
    pub port: Option<u16>,
    /// `-u`/`--ui-interface`: the address its RPC listens on.
    pub interface: Option<String>,
}

/// The `deluged` process running with `config_dir` as its config directory, if any.
#[must_use]
pub fn running_daemon(places: &Places, config_dir: &Path) -> Option<Running> {
    match system::running(places, &Deluge, config_dir) {
        system::Running::Yes(p) => Some(Running {
            port: p
                .run
                .option(Some("-p"), "--port")
                .and_then(|p| p.parse().ok()),
            interface: p
                .run
                .option(Some("-u"), "--ui-interface")
                .map(str::to_owned),
        }),
        system::Running::Maybe | system::Running::No => None,
    }
}

/// Whether a daemon may run with `config_dir`: false only when that is certain.
#[must_use]
pub fn may_run(places: &Places, config_dir: &Path) -> bool {
    !matches!(
        system::running(places, &Deluge, config_dir),
        system::Running::No
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deluge_dir(at: &Path, torrents: usize, port: u16) {
        std::fs::create_dir_all(at.join("state")).unwrap();
        std::fs::write(
            at.join("core.conf"),
            format!("{{\"file\": 1, \"format\": 1}}{{\"daemon_port\": {port}}}"),
        )
        .unwrap();
        for i in 0..torrents {
            std::fs::write(
                at.join(format!("state/{i:040}.torrent")),
                b"d4:infod4:name1:xee",
            )
            .unwrap();
        }
    }

    fn places(root: &Path) -> Places {
        Places {
            ask_system: false,
            proc: Some(root.join("proc")),
            passwd: Some(root.join("etc/passwd")),
            unit_dirs: vec![root.join("etc/systemd/system")],
            home_parents: vec![root.join("home")],
            candidates: vec![root.join("var/lib/deluged/config"), root.join("nowhere")],
            ..Places::default()
        }
    }

    fn process(root: &Path, pid: u32, uid: u32, args: &[&str]) {
        let p = root.join(format!("proc/{pid}"));
        std::fs::create_dir_all(&p).unwrap();
        let mut raw = args.join("\0").into_bytes();
        raw.push(0);
        std::fs::write(p.join("cmdline"), raw).unwrap();
        std::fs::write(
            p.join("status"),
            format!("Name:\tx\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n"),
        )
        .unwrap();
    }

    /// The seedbox's layout: two daemons under one package user, each with `--config`, each
    /// with its own unit; one more in a home directory, not running.
    // The fake machine is Linux: its `/proc`, `/etc/passwd` and units hold Linux paths,
    // which only parse as such on Unix. Elsewhere `Places::system()` leaves them out.
    #[cfg(unix)]
    #[test]
    fn finds_daemons_units_and_homes() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let lib = r.join("var/lib");
        deluge_dir(&lib.join("deluged"), 3, 58846);
        deluge_dir(&lib.join("delugex"), 2, 58847);
        deluge_dir(&r.join("home/alice/.config/deluge"), 1, 58848);
        std::fs::create_dir_all(r.join("home/bob")).unwrap();
        std::fs::create_dir_all(r.join("etc/systemd/system")).unwrap();
        std::fs::write(
            r.join("etc/passwd"),
            format!(
                "root:x:0:0::/root:/bin/sh\ndebian-deluged:x:108:113::{}:/usr/sbin/nologin\nalice:x:1000:1000::{}:/bin/sh\n",
                lib.join("deluged").display(),
                r.join("home/alice").display()
            ),
        )
        .unwrap();
        let d = lib.join("deluged").display().to_string();
        let x = lib.join("delugex").display().to_string();
        process(
            r,
            100,
            108,
            &[
                "/usr/bin/python3",
                "/usr/bin/deluged",
                "--do-not-daemonize",
                "--config",
                &d,
            ],
        );
        process(
            r,
            101,
            108,
            &[
                "/usr/bin/python3",
                "/usr/bin/deluged",
                &format!("--config={x}"),
            ],
        );
        process(r, 102, 1000, &["/usr/bin/python3", "/usr/bin/deluge-web"]);
        std::fs::write(
            r.join("etc/systemd/system/delugex.service"),
            format!("[Service]\nUser=debian-deluged\nExecStart=/usr/bin/deluged --do-not-daemonize --config {x} --ui-interface ::\n"),
        )
        .unwrap();
        std::fs::write(
            r.join("etc/systemd/system/other.service"),
            "[Service]\nExecStart=/bin/true\n",
        )
        .unwrap();

        let found = discover(&places(r));
        let summary: Vec<(String, bool, Option<u32>, Option<u16>)> = found
            .iter()
            .map(|f| (f.name.clone(), f.running, f.torrents, f.control_port))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("debian-deluged".to_owned(), true, Some(3), Some(58846)),
                ("delugex".to_owned(), true, Some(2), Some(58847)),
                ("alice".to_owned(), false, Some(1), Some(58848)),
            ]
        );
        assert_eq!(found[1].units, vec!["delugex.service".to_owned()]);
        assert!(found.iter().all(|f| f.problem.is_none()));
    }

    #[test]
    fn a_running_daemon_says_where_it_listens() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let d = r.join("var/lib/deluged");
        let x = r.join("var/lib/delugex");
        deluge_dir(&d, 0, 58846);
        deluge_dir(&x, 0, 58847);
        std::fs::create_dir_all(r.join("etc")).unwrap();
        std::fs::write(r.join("etc/passwd"), "").unwrap();
        let ds = d.display().to_string();
        process(r, 5, 0, &["/usr/bin/deluged", "-d", "-c", &ds]);
        let xs = format!("--config={}", x.display());
        process(
            r,
            6,
            0,
            &["/usr/bin/deluged", &xs, "--ui-interface", "::", "-p58900"],
        );
        let p = places(r);
        assert_eq!(running_daemon(&p, &d), Some(Running::default()));
        assert_eq!(
            running_daemon(&p, &x),
            Some(Running {
                port: Some(58900),
                interface: Some("::".to_owned()),
            })
        );
        assert_eq!(
            running_daemon(&p, &r.join("home/alice/.config/deluge")),
            None
        );
    }

    // The fake machine is Linux: its `/proc`, `/etc/passwd` and units hold Linux paths,
    // which only parse as such on Unix. Elsewhere `Places::system()` leaves them out.
    #[cfg(unix)]
    #[test]
    fn a_daemon_without_config_uses_its_users_home() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        deluge_dir(&r.join("home/alice/.config/deluge"), 0, 58846);
        std::fs::create_dir_all(r.join("etc")).unwrap();
        std::fs::write(
            r.join("etc/passwd"),
            format!(
                "alice:x:1000:1000::{}:/bin/sh\n",
                r.join("home/alice").display()
            ),
        )
        .unwrap();
        process(r, 7, 1000, &["deluged", "-d"]);
        let mut p = places(r);
        p.home_parents.clear();
        let found = discover(&p);
        assert_eq!(found.len(), 1);
        assert!(found[0].running);
        assert_eq!(found[0].name, "alice");
        assert_eq!(found[0].torrents, Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn config_arguments() {
        let uses = |args: &[&str], home: Option<&str>, cwd: Option<&str>| {
            Deluge.uses(
                &Files::here(),
                &Invocation {
                    args: args.iter().map(|s| (*s).to_owned()).collect(),
                    home: home.map(PathBuf::from),
                    cwd: cwd.map(PathBuf::from),
                    ..Invocation::default()
                },
            )
        };
        let this = |p: &str| Uses::This(PathBuf::from(p));
        let home = Some("/home/u");
        assert_eq!(uses(&["-c", "/x"], home, None), this("/x"));
        assert_eq!(uses(&["-c/x"], home, None), this("/x"));
        assert_eq!(uses(&["--config=~/d"], home, None), this("/home/u/d"));
        assert_eq!(uses(&["-c", "rel"], None, Some("/w")), this("/w/rel"));
        assert_eq!(uses(&["-d"], home, None), this("/home/u/.config/deluge"));
        assert_eq!(uses(&["-d"], None, None), Uses::Unknown);
        assert!(!Deluge.is_program("deluge-web"));
    }

    #[test]
    fn a_folder_without_deluge_files_is_not_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        std::fs::create_dir_all(r.join("var/lib/deluged/config/other")).unwrap();
        assert!(discover(&places(r)).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_one_says_why() {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let r = tmp.path();
        let dir = r.join("var/lib/deluged/config");
        deluge_dir(&dir, 1, 58846);
        std::fs::set_permissions(dir.join("state"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let found = discover(&places(r));
        std::fs::set_permissions(dir.join("state"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        // Root reads anything: then there's no problem to report.
        if std::fs::read_dir("/root").is_ok() {
            return;
        }
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].torrents, None);
        assert!(found[0].problem.is_some());
    }

    /// Windows has no `/proc`, `/etc/passwd`, systemd units or `/home`: only the usual
    /// places, `%APPDATA%\deluge` among them.
    #[cfg(windows)]
    #[test]
    fn windows_looks_only_in_the_usual_places() {
        let p = super::places();
        assert_eq!(p.proc, None);
        assert_eq!(p.passwd, None);
        assert!(p.unit_dirs.is_empty());
        assert!(p.home_parents.is_empty());
        let appdata = std::env::var_os("APPDATA").expect("APPDATA is set on Windows");
        let deluge = PathBuf::from(appdata).join("deluge");
        assert!(p.candidates.contains(&deluge));
        assert_eq!(running_daemon(&p, Path::new(r"C:\x")), None);
    }
}
