//! Finding a client's installations on this machine, so the import wizard can list them, and
//! telling whether one of them is running.
//!
//! Three places say where a client's config directory is:
//!
//! - **Running processes**: the arguments and environment it was started with, or its user's
//!   home directory when they don't say.
//! - **systemd units** that start it, the same way. These find one that is stopped too.
//! - **The usual places**: each home directory's, and the ones packages use.
//!
//! A candidate counts only if it holds the client's files. One that is there but can't be
//! read (another user's, mode 0700) is still listed, with why: the fix is usually to run
//! apitorrent as that client's user.
//!
//! Nothing here writes anything, starts anything or talks to a client. What is particular to
//! one client is behind [`Client`].

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use apitorrent_types::ClientKind;

use crate::Found;

/// Where to look: the real machine, or a fake one in tests.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// `/proc`, or `None` where there is none.
    pub proc: Option<PathBuf>,
    /// Without a `/proc`: ask the operating system for its processes.
    pub ask_system: bool,
    /// `/etc/passwd`: users' home directories, by uid and by name.
    pub passwd: Option<PathBuf>,
    /// Directories holding systemd unit files.
    pub unit_dirs: Vec<PathBuf>,
    /// Directories holding home directories (`/home`).
    pub home_parents: Vec<PathBuf>,
    /// Config directories to try as they are.
    pub candidates: Vec<PathBuf>,
}

impl Places {
    /// This machine's, with one client's usual config directories to try.
    #[must_use]
    pub fn system(candidates: Vec<PathBuf>) -> Self {
        let unix = cfg!(unix);
        let linux = cfg!(target_os = "linux");
        Self {
            proc: linux.then(|| PathBuf::from("/proc")),
            ask_system: !linux,
            passwd: unix.then(|| PathBuf::from("/etc/passwd")),
            unit_dirs: if linux {
                [
                    "/etc/systemd/system",
                    "/usr/lib/systemd/system",
                    "/lib/systemd/system",
                ]
                .into_iter()
                .map(PathBuf::from)
                .collect()
            } else {
                Vec::new()
            },
            home_parents: if cfg!(target_os = "macos") {
                vec![PathBuf::from("/Users")]
            } else if unix {
                vec![PathBuf::from("/home")]
            } else {
                Vec::new()
            },
            candidates,
        }
    }
}

/// How a client was started: by a process or a unit.
#[derive(Debug, Clone, Default)]
pub struct Invocation {
    /// The arguments after the program.
    pub args: Vec<String>,
    /// Its environment; `None` when it can't be read (another user's process).
    pub env: Option<HashMap<String, String>>,
    /// Its user's home directory.
    pub home: Option<PathBuf>,
    /// The home directory of the account it runs as, where its `HOME` can be another. A Java
    /// program goes by this one.
    pub account_home: Option<PathBuf>,
    /// Its working directory.
    pub cwd: Option<PathBuf>,
    /// The program itself, as it was started.
    pub program: PathBuf,
}

impl Invocation {
    /// An environment variable of its, when the environment could be read.
    #[must_use]
    pub fn var(&self, name: &str) -> Option<&str> {
        self.env
            .as_ref()?
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// `path` as it meant it: `~/` is its home, and a relative path is under its working
    /// directory. `None` when that isn't known. One from a Unix machine stays as it is on
    /// Windows too, for the user to say where that is now.
    #[must_use]
    pub fn resolve(&self, path: &str) -> Option<PathBuf> {
        let p = match (path.strip_prefix("~/"), &self.home) {
            (Some(rest), Some(h)) => h.join(rest),
            _ => PathBuf::from(path),
        };
        if p.has_root() {
            Some(p)
        } else {
            self.cwd.as_ref().map(|c| c.join(p))
        }
    }

    /// An option's value in the arguments: `-x V`, `-xV`, `--long V` or `--long=V`. The
    /// last one wins.
    #[must_use]
    pub fn option(&self, short: Option<&str>, long: &str) -> Option<&str> {
        option_value(&self.args, short, long)
    }
}

/// See [`Invocation::option`].
#[must_use]
pub fn option_value<'a>(args: &'a [String], short: Option<&str>, long: &str) -> Option<&'a str> {
    let mut it = args.iter();
    let mut given = None;
    while let Some(a) = it.next() {
        if Some(a.as_str()) == short || a == long {
            given = it.next().map(String::as_str);
        } else if let Some(v) = a.strip_prefix(long).and_then(|v| v.strip_prefix('=')) {
            given = Some(v);
        } else if let Some(v) = short.and_then(|s| a.strip_prefix(s))
            && !v.is_empty()
            && !a.starts_with("--")
        {
            given = Some(v);
        }
    }
    given
}

/// The config directory an invocation uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Uses {
    /// Its arguments or environment say so, or it is certain to use the default.
    This(PathBuf),
    /// Probably its user's default one, but something that can't be read could say
    /// otherwise.
    Likely(PathBuf),
    /// There is no telling.
    Unknown,
}

impl Uses {
    fn dir(&self) -> Option<&Path> {
        match self {
            Self::This(d) | Self::Likely(d) => Some(d),
            Self::Unknown => None,
        }
    }
}

/// What finding a client's installations needs to know about it.
pub trait Client {
    fn kind(&self) -> ClientKind;

    /// Whether this is the client's program, by its file name.
    fn is_program(&self, file_name: &str) -> bool;

    /// The config directory it uses when started like this.
    fn uses(&self, run: &Invocation) -> Uses;

    /// Where its config directory is in a home directory.
    fn in_home(&self) -> &[&str];

    /// Directory names that say nothing about whose it is (`config`, the client's own name),
    /// skipped when naming an installation after its directory.
    fn plain_names(&self) -> &[&str];

    /// The installation in `dir`, or `None` if it isn't one.
    fn inspect(&self, dir: &Path) -> Option<Found>;
}

/// An installation at `dir` about which nothing is known yet.
#[must_use]
pub fn blank(client: ClientKind, dir: &Path, problem: Option<String>) -> Found {
    Found {
        client,
        config_dir: canonical(dir),
        name: String::new(),
        running: false,
        units: Vec::new(),
        control_port: None,
        torrents: None,
        problem,
    }
}

/// Why an installation that belongs to another user can't be read.
#[must_use]
pub fn unreadable(client: ClientKind) -> String {
    format!("apitorrent can't read it: run apitorrent as the user {client} runs as")
}

/// The path with links resolved, or as it is when it can't be reached.
#[must_use]
pub fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).map_or_else(|_| p.to_path_buf(), usual)
}

/// Windows resolves a path to its `\\?\C:\…` form. This is the one people know.
fn usual(p: PathBuf) -> PathBuf {
    let Some(rest) = p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) else {
        return p;
    };
    match rest.strip_prefix(r"UNC\") {
        Some(share) => PathBuf::from(format!(r"\\{share}")),
        None if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        None => p,
    }
}

#[derive(Debug, Default)]
struct Hint {
    running: bool,
    user: Option<String>,
    unit: Option<String>,
}

/// A client's installations in `places`, running ones first, then by name.
#[must_use]
pub fn discover(places: &Places, client: &dyn Client) -> Vec<Found> {
    let users = users(places);
    // Each candidate, with what it learned from where it was found.
    let mut seen: Vec<(PathBuf, Hint)> = Vec::new();
    for p in running_with(places, client, &users).unwrap_or_default() {
        if let Some(dir) = p.uses.dir() {
            seen.push((
                dir.to_path_buf(),
                Hint {
                    running: true,
                    user: p.user,
                    unit: None,
                },
            ));
        }
    }
    for dir in &places.unit_dirs {
        for (unit, run, user) in units(dir, client, &users) {
            if let Some(config) = client.uses(&run).dir() {
                seen.push((
                    config.to_path_buf(),
                    Hint {
                        running: false,
                        user,
                        unit: Some(unit),
                    },
                ));
            }
        }
    }
    for parent in &places.home_parents {
        if let Ok(entries) = std::fs::read_dir(parent) {
            for e in entries.flatten() {
                let user = e.file_name().to_string_lossy().into_owned();
                for rel in client.in_home() {
                    seen.push((
                        e.path().join(rel),
                        Hint {
                            user: Some(user.clone()),
                            ..Hint::default()
                        },
                    ));
                }
            }
        }
    }
    for c in &places.candidates {
        seen.push((c.clone(), Hint::default()));
    }

    let mut found: BTreeMap<PathBuf, Found> = BTreeMap::new();
    for (dir, hint) in seen {
        let inspected = client.inspect(&dir).or_else(|| {
            // A process's or a unit's directory that we can't even reach is still worth
            // listing: it is this client's, and the reason is the fix.
            let named = hint.running || hint.unit.is_some();
            let denied = std::fs::metadata(&dir)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
            (named && denied).then(|| blank(client.kind(), &dir, Some(unreadable(client.kind()))))
        });
        let Some(mut f) = inspected else { continue };
        let key = f.config_dir.clone();
        if let Some(existing) = found.get_mut(&key) {
            existing.running |= hint.running;
            if existing.name.is_empty() {
                existing.name = hint.user.unwrap_or_default();
            }
            if let Some(u) = hint.unit
                && !existing.units.contains(&u)
            {
                existing.units.push(u);
            }
            continue;
        }
        f.running |= hint.running;
        f.units.extend(hint.unit);
        f.name = hint.user.unwrap_or_default();
        found.insert(key, f);
    }
    let mut out: Vec<Found> = found
        .into_values()
        .map(|mut f| {
            f.name = name_for(&f, client);
            f
        })
        .collect();
    out.sort_by(|a, b| b.running.cmp(&a.running).then_with(|| a.name.cmp(&b.name)));
    out
}

/// The unit's name, else the user's, else the directory's (skipping those that say
/// nothing).
fn name_for(f: &Found, client: &dyn Client) -> String {
    if let Some(u) = f.units.first() {
        return u.trim_end_matches(".service").to_owned();
    }
    if !f.name.is_empty() && f.name != "root" {
        return f.name.clone();
    }
    f.config_dir
        .ancestors()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .find(|n| {
            !matches!(n.as_str(), "config" | ".config") && !client.plain_names().contains(&&**n)
        })
        .unwrap_or_else(|| client.kind().slug().to_owned())
}

/// A running process of a client's.
#[derive(Debug, Clone)]
pub struct Process {
    pub uses: Uses,
    pub user: Option<String>,
    pub run: Invocation,
}

/// Whether a client runs with a config directory, as far as its processes tell.
#[derive(Debug, Clone)]
pub enum Running {
    /// This process does.
    Yes(Box<Process>),
    /// A process of that client runs, and there is no telling which directory it uses.
    Maybe,
    No,
}

/// Whether one of the client's processes runs with `config_dir`.
#[must_use]
pub fn running(places: &Places, client: &dyn Client, config_dir: &Path) -> Running {
    let want = canonical(config_dir);
    let mut maybe = false;
    let Some(all) = running_with(places, client, &users(places)) else {
        return Running::Maybe;
    };
    for p in all {
        match &p.uses {
            Uses::This(d) | Uses::Likely(d) if canonical(d) == want => {
                return Running::Yes(Box::new(p));
            }
            Uses::This(_) => {}
            Uses::Likely(_) | Uses::Unknown => maybe = true,
        }
    }
    if maybe { Running::Maybe } else { Running::No }
}

/// The client's processes, or `None` when the system wouldn't list any.
fn running_with(places: &Places, client: &dyn Client, users: &Users) -> Option<Vec<Process>> {
    let all = match &places.proc {
        Some(proc) => processes_in_proc(proc, users),
        None if places.ask_system => processes_of_system()?,
        None => Vec::new(),
    };
    let its = all.into_iter().filter_map(|(command, user, mut run)| {
        let (program, args) = after_program(&command, client)?;
        run.program = program;
        run.args = args;
        Some(Process {
            uses: client.uses(&run),
            user,
            run,
        })
    });
    Some(its.collect())
}

/// The program and the arguments after it in a command line (`deluged -c x`, or `python3
/// /usr/bin/deluged -c x`), or `None` if it doesn't run the client. A command that only
/// mentions it (`man rtorrent`, `apitorrentd import rtorrent`) doesn't.
///
/// For a Java program, the arguments include those for Java before it: they can say where
/// its files are.
fn after_program(command: &[String], client: &dyn Client) -> Option<(PathBuf, Vec<String>)> {
    let mut i = 0;
    let mut java = Vec::new();
    loop {
        let name = file_name(command.get(i)?);
        if client.is_program(name) {
            java.extend_from_slice(&command[i + 1..]);
            return Some((PathBuf::from(&command[i]), java));
        }
        if is_java(name) {
            let at = i + 1 + java_options(&command[i + 1..]);
            java = command[i + 1..at.min(command.len())].to_vec();
            i = at;
            continue;
        }
        if !is_interpreter(name) {
            return None;
        }
        // What it runs is its first argument that isn't an option.
        i += 1 + command[i + 1..].iter().position(|a| !a.starts_with('-'))?;
    }
}

/// [`after_program`] for what a unit starts, which is often a terminal for the client to
/// run in (`screen -dmS rt rtorrent`).
fn started_by_unit(command: &[String], client: &dyn Client) -> Option<(PathBuf, Vec<String>)> {
    after_program(command, client).or_else(|| {
        if !matches!(file_name(command.first()?), "env" | "screen" | "tmux") {
            return None;
        }
        // The last one: the session can be called the same.
        let i = command
            .iter()
            .rposition(|a| client.is_program(file_name(a)))?;
        Some((PathBuf::from(&command[i]), command[i + 1..].to_vec()))
    })
}

fn is_java(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.strip_suffix(".exe").unwrap_or(&name), "java" | "javaw")
}

/// How many of these arguments are options for Java, before the class or file it runs.
fn java_options(args: &[String]) -> usize {
    let mut i = 0;
    while let Some(a) = args.get(i).filter(|a| a.starts_with('-')) {
        // These have their value in the next argument, unless it comes after a `=`.
        let apart = matches!(
            a.as_str(),
            "-cp"
                | "-classpath"
                | "--class-path"
                | "-p"
                | "--module-path"
                | "--upgrade-module-path"
                | "--add-modules"
                | "--limit-modules"
                | "--add-opens"
                | "--add-exports"
                | "--add-reads"
                | "--patch-module"
                | "--enable-native-access"
        );
        i += if apart { 2 } else { 1 };
    }
    i
}

/// The file name of a program, which under Wine can be a Windows path.
fn file_name(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// Whether a program is one that runs others given by path.
fn is_interpreter(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "dash" | "perl")
        || ["python", "pypy", "wine", "ld-linux", "ld-musl"]
            .iter()
            .any(|p| name.starts_with(p))
}

/// Home directories on this machine, and the config directories to try.
pub(crate) fn homes(places: &Places) -> Vec<PathBuf> {
    let in_parents = places
        .home_parents
        .iter()
        .filter_map(|p| std::fs::read_dir(p).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path()));
    places
        .candidates
        .iter()
        .cloned()
        .chain(in_parents)
        .chain(users(places).by_uid.into_values().map(|(_, home)| home))
        .collect()
}

/// A process: its command line, its user and where it runs (without its program and
/// arguments, which [`after_program`] finds).
type RawProcess = (Vec<String>, Option<String>, Invocation);

fn processes_in_proc(proc: &Path, users: &Users) -> Vec<RawProcess> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(proc) else {
        return out;
    };
    for e in entries.flatten() {
        let pid = e.path();
        if !e
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let Ok(raw) = std::fs::read(pid.join("cmdline")) else {
            continue;
        };
        let command = nul_separated(&raw);
        if command.is_empty() {
            continue;
        }
        let uid = std::fs::read_to_string(pid.join("status"))
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("Uid:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|u| u.parse::<u32>().ok())
            });
        let user = uid.and_then(|u| users.by_uid.get(&u));
        let env = std::fs::read(pid.join("environ"))
            .ok()
            .map(|raw| variables(&nul_separated(&raw)));
        // The process's own `HOME` is what it looks in; its account's when that can't be read.
        let home = env
            .as_ref()
            .and_then(|e| e.get("HOME"))
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .or_else(|| user.map(|(_, h)| h.clone()));
        out.push((
            command,
            user.map(|(n, _)| n.clone()),
            Invocation {
                env,
                home,
                account_home: user.map(|(_, h)| h.clone()),
                cwd: std::fs::read_link(pid.join("cwd")).ok(),
                ..Invocation::default()
            },
        ));
    }
    out
}

fn nul_separated(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

fn variables(list: &[String]) -> HashMap<String, String> {
    list.iter()
        .filter_map(|v| v.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// The processes where there is no `/proc` (Windows, macOS).
#[cfg(not(target_os = "linux"))]
fn processes_of_system() -> Option<Vec<RawProcess>> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind, Users as Accounts};
    let mut system = System::new().ok()?;
    let listed = system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
            .with_environ(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .with_user(UpdateKind::Always),
    );
    if listed == 0 {
        // This one, at least, is always there.
        return None;
    }
    let accounts = Accounts::new_with_refreshed_list().ok();
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    let all = system.processes().values().map(|p| {
        let mut command: Vec<String> = p.cmd().iter().map(|a| text(a)).collect();
        if command.is_empty() {
            // Another user's: only its name can be read.
            command.push(
                p.exe()
                    .map_or_else(|| text(p.name()), |e| text(e.as_os_str())),
            );
        }
        let list: Vec<String> = p.environ().iter().map(|a| text(a)).collect();
        let env = (!list.is_empty()).then(|| variables(&list));
        let home = env
            .as_ref()
            .and_then(|e| e.get(if cfg!(windows) { "USERPROFILE" } else { "HOME" }))
            .map(PathBuf::from);
        (
            command,
            p.user_id()
                .and_then(|id| accounts.as_ref()?.get_user_by_id(id))
                .map(|u| u.name().to_owned()),
            Invocation {
                env,
                home,
                cwd: p.cwd().map(Path::to_path_buf),
                ..Invocation::default()
            },
        )
    });
    Some(all.collect())
}

/// Linux has `/proc`.
#[cfg(target_os = "linux")]
fn processes_of_system() -> Option<Vec<RawProcess>> {
    None
}

/// Users from `/etc/passwd`: uid and name to home directory.
#[derive(Debug, Default)]
struct Users {
    by_uid: BTreeMap<u32, (String, PathBuf)>,
}

impl Users {
    fn home_of(&self, name: &str) -> Option<&Path> {
        self.by_uid
            .values()
            .find(|(n, _)| n == name)
            .map(|(_, h)| h.as_path())
    }
}

fn users(places: &Places) -> Users {
    let mut users = Users::default();
    let Some(Ok(text)) = places.passwd.as_ref().map(std::fs::read_to_string) else {
        return users;
    };
    for line in text.lines() {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() >= 6
            && let Ok(uid) = f[2].parse::<u32>()
        {
            users
                .by_uid
                .insert(uid, (f[0].to_owned(), PathBuf::from(f[5])));
        }
    }
    users
}

/// systemd units that start the client: name, how they start it, and `User=`.
fn units(
    dir: &Path,
    client: &dyn Client,
    users: &Users,
) -> Vec<(String, Invocation, Option<String>)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".service") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        let mut exec = None;
        let mut user = None;
        let mut env = HashMap::new();
        let mut cwd = None;
        for line in text.lines().map(str::trim) {
            if let Some(v) = line.strip_prefix("ExecStart=") {
                // `-`, `@`, `+`, `!` prefixes change how systemd runs it, not what.
                exec = Some(v.trim_start_matches(['-', '@', '+', '!']).to_owned());
            } else if let Some(v) = line.strip_prefix("User=") {
                user = Some(v.trim().to_owned());
            } else if let Some(v) = line.strip_prefix("Environment=") {
                let quoted: Vec<String> = v
                    .split_whitespace()
                    .map(|a| a.trim_matches('"').to_owned())
                    .collect();
                env.extend(variables(&quoted));
            } else if let Some(v) = line.strip_prefix("WorkingDirectory=") {
                cwd = Some(PathBuf::from(v.trim().trim_start_matches('-')));
            }
        }
        let Some(exec) = exec else { continue };
        let command: Vec<String> = exec
            .split_whitespace()
            .map(|a| a.trim_matches('"').to_owned())
            .collect();
        let Some((program, args)) = started_by_unit(&command, client) else {
            continue;
        };
        // A template's (`User=%i`) names nobody until it is started.
        if user.as_deref().is_some_and(|u| u.contains('%')) {
            continue;
        }
        let account_home = users
            .home_of(user.as_deref().unwrap_or("root"))
            .map(Path::to_path_buf);
        let home = env
            .get("HOME")
            .map(PathBuf::from)
            .or_else(|| account_home.clone());
        out.push((
            name,
            Invocation {
                args,
                env: Some(env),
                home,
                account_home,
                cwd,
                program,
            },
            user,
        ));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Whether another process holds a lock file, without taking it or changing anything:
/// `None` when there is no such file, or it can't be looked at.
#[must_use]
pub fn lock_held(path: &Path) -> Option<bool> {
    held(path)
}

/// Qt's `QLockFile` takes a `flock` and an `fcntl` lock, and Transmission one or the other.
/// Asking about an `fcntl` lock works whoever holds it, in another container too; Linux's
/// list of locks has those of the other kind.
#[cfg(unix)]
fn held(path: &Path) -> Option<bool> {
    use rustix::process::{Flock, FlockType, fcntl_getlk};
    let f = std::fs::File::open(path).ok()?;
    if fcntl_getlk(&f, &Flock::from(FlockType::WriteLock))
        .ok()?
        .is_some()
    {
        return Some(true);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt as _;
        let inode = f.metadata().ok()?.ino();
        // `1: FLOCK  ADVISORY  WRITE 123 fd:01:5678 0 EOF`. The device is left out of the
        // comparison: btrfs and overlay report another one here than `stat` does.
        let locks = std::fs::read_to_string("/proc/locks").ok()?;
        Some(locks.lines().any(|l| {
            l.split_whitespace()
                .find(|w| w.matches(':').count() == 2)
                .and_then(|w| w.rsplit(':').next())
                .is_some_and(|i| i.parse() == Ok(inode))
        }))
    }
    #[cfg(not(target_os = "linux"))]
    Some(false)
}

/// On Windows the holder keeps the file open and lets others only read it, so opening it for
/// writing is refused. Java instead locks what is in the file, so reading it is.
#[cfg(windows)]
fn held(path: &Path) -> Option<bool> {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    let read = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut [0]));
    match read {
        Ok(_) => Some(false),
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
            ) =>
        {
            Some(true)
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_values() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let get = |v: &[&str]| option_value(&a(v), Some("-c"), "--config").map(str::to_owned);
        assert_eq!(get(&["-c", "/x"]).as_deref(), Some("/x"));
        assert_eq!(get(&["-c/x"]).as_deref(), Some("/x"));
        assert_eq!(get(&["--config", "/x"]).as_deref(), Some("/x"));
        assert_eq!(get(&["--config=/x", "--config=/y"]).as_deref(), Some("/y"));
        assert_eq!(get(&["-d", "--configure=/x"]), None);
        // No short form: a lone dash option isn't taken for it.
        assert_eq!(option_value(&a(&["-profile"]), None, "--profile"), None);
    }

    struct Rt;

    impl Client for Rt {
        fn kind(&self) -> ClientKind {
            ClientKind::Rtorrent
        }
        fn is_program(&self, name: &str) -> bool {
            name == "rtorrent"
        }
        fn uses(&self, _: &Invocation) -> Uses {
            Uses::Unknown
        }
        fn in_home(&self) -> &[&str] {
            &[]
        }
        fn plain_names(&self) -> &[&str] {
            &[]
        }
        fn inspect(&self, _: &Path) -> Option<Found> {
            None
        }
    }

    #[test]
    fn the_client_is_told_from_what_mentions_it() {
        type Find = fn(&[String], &dyn Client) -> Option<(PathBuf, Vec<String>)>;
        let args = |find: Find, line: &str| {
            let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
            find(&words, &Rt).map(|(_, args)| args.join(" "))
        };
        for (line, process, unit) in [
            ("rtorrent -n", Some("-n"), Some("-n")),
            ("/usr/bin/rtorrent", Some(""), Some("")),
            ("/bin/sh /usr/bin/rtorrent -n", Some("-n"), Some("-n")),
            ("python3 -O /opt/rtorrent -n", Some("-n"), Some("-n")),
            (
                r"/lib/wine/wine64 wine C:\a\rtorrent x",
                Some("x"),
                Some("x"),
            ),
            ("apitorrentd import rtorrent --config x", None, None),
            ("python3 test.py rtorrent", None, None),
            ("man rtorrent", None, None),
            ("python3 -O", None, None),
            // The terminal's own process isn't it. What runs in it is another.
            (
                "/usr/bin/screen -dmS rtorrent rtorrent -n",
                None,
                Some("-n"),
            ),
            ("/usr/bin/tmux new -d -s rt rtorrent", None, Some("")),
        ] {
            assert_eq!(args(after_program, line).as_deref(), process, "{line}");
            assert_eq!(args(started_by_unit, line).as_deref(), unit, "{line}");
        }
        assert_eq!(after_program(&[], &Rt), None);
    }

    /// Its options come along: they can name its folder.
    #[test]
    fn a_java_program_is_found_by_its_class() {
        let args = |line: &str| {
            let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
            after_program(&words, &Rt).map(|(_, args)| args.join(" "))
        };
        assert_eq!(
            args("/usr/bin/java -Xmx1g -cp a.jar:b.jar -Da=/x rtorrent y").as_deref(),
            Some("-Xmx1g -cp a.jar:b.jar -Da=/x y")
        );
        assert_eq!(args("java -jar rtorrent").as_deref(), Some("-jar"));
        for other in [
            "java -cp rtorrent com.example.Main",
            "java com.example.Main rtorrent",
            "java -cp rtorrent",
            "java",
        ] {
            assert_eq!(args(other), None, "{other}");
        }
    }

    #[test]
    fn a_resolved_windows_path_reads_as_usual() {
        for (resolved, shown) in [
            (r"\\?\C:\Users\me", r"C:\Users\me"),
            (r"\\?\UNC\nas\films", r"\\nas\films"),
            (r"\\?\Volume{1}\x", r"\\?\Volume{1}\x"),
            ("/srv/films", "/srv/films"),
        ] {
            assert_eq!(usual(resolved.into()), PathBuf::from(shown));
        }
    }

    #[test]
    fn a_held_lock_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        assert_eq!(lock_held(&path), None);
        std::fs::write(&path, "").unwrap();
        assert_eq!(lock_held(&path), Some(false));
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::{FlockOperation, flock};
            let f = std::fs::File::open(&path).unwrap();
            flock(&f, FlockOperation::NonBlockingLockExclusive).unwrap();
            assert_eq!(lock_held(&path), Some(true));
            drop(f);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            const FILE_SHARE_READ: u32 = 1;
            let f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(FILE_SHARE_READ)
                .open(&path)
                .unwrap();
            assert_eq!(lock_held(&path), Some(true));
            drop(f);
            // As Java does it.
            let f = std::fs::File::open(&path).unwrap();
            f.lock().unwrap();
            assert_eq!(lock_held(&path), Some(true));
            drop(f);
        }
        assert_eq!(lock_held(&path), Some(false));
    }
}
