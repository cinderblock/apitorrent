//! rTorrent's configuration: a file of commands it runs when it starts, `rtorrent.rc`.
//!
//! Only as much of the language is understood as says where things are and what the limits
//! are: plain values, values set earlier in the file (`(cat,(cfg.basedir),".session/")`),
//! and the environment. Nothing is run. A value that needs more than that is left unknown.

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use apitorrent_types::{SeedLimitAction, SeedLimits};
use url::Url;

use crate::files::Files;
use crate::system::Invocation;
use crate::{ClientEncryption, ClientProxy, ClientProxyKind, ClientSettings};

/// Files may include others, and those themselves.
const MAX_DEPTH: u8 = 8;

/// Where the program looks for its file in a home directory, in its order.
const IN_HOME: [&str; 2] = [".config/rtorrent/rtorrent.rc", ".rtorrent.rc"];

/// What a configuration says.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// Commands by their current names, with what they were last given.
    given: HashMap<String, Vec<Option<String>>>,
    /// Values the file defined or set, by name.
    values: HashMap<String, String>,
    home: Option<PathBuf>,
    cwd: Option<PathBuf>,
    env: Option<HashMap<String, String>>,
    /// Settings in it that only have to be told about.
    notes: Vec<Text>,
    /// The machine it is on.
    files: Files,
}

impl Config {
    /// The configuration in `file`, as its user's rTorrent reads it.
    ///
    /// # Errors
    ///
    /// The file can't be read.
    pub fn read(files: &Files, file: &Path) -> std::io::Result<Self> {
        let mut c = Self {
            home: home_of(file),
            cwd: file.parent().map(Path::to_path_buf),
            files: files.clone(),
            ..Self::default()
        };
        c.include(file, 0)?;
        Ok(c)
    }

    /// The configuration of a process: its file, then its command line. `None` when there
    /// is no telling, because its file can't be read.
    #[must_use]
    pub fn of(files: &Files, run: &Invocation) -> Option<Self> {
        let mut c = Self {
            home: run.home.clone(),
            cwd: run.cwd.clone(),
            env: run.env.clone(),
            files: files.clone(),
            ..Self::default()
        };
        if !run.args.iter().any(|a| a == "-n")
            && let Some(file) = file_of(files, run)
        {
            c.include(&file, 0).ok()?;
        }
        let mut args = run.args.iter().map(String::as_str);
        while let Some(a) = args.next() {
            let Some((option, value)) = ["-s", "-d", "-o", "-O"]
                .iter()
                .find_map(|o| Some((*o, a.strip_prefix(o)?)))
            else {
                continue;
            };
            let value = if value.is_empty() {
                args.next().unwrap_or_default()
            } else {
                value
            };
            match option {
                "-s" => c.set("session", vec![Some(value.to_owned())], 0),
                "-d" => c.set("directory", vec![Some(value.to_owned())], 0),
                "-O" => c.statement(value, 0),
                // Several, with commas between them.
                _ => value.split(',').for_each(|s| c.statement(s, 0)),
            }
        }
        Some(c)
    }

    fn include(&mut self, file: &Path, depth: u8) -> std::io::Result<()> {
        let text = String::from_utf8_lossy(&self.files.read(file)?).into_owned();
        self.run(&text, depth);
        Ok(())
    }

    fn run(&mut self, text: &str, depth: u8) {
        let mut line = String::new();
        for part in text.lines() {
            if line.is_empty() && part.trim_start().starts_with('#') {
                continue;
            }
            if let Some(more) = part.strip_suffix('\\') {
                line.push_str(more);
                continue;
            }
            line.push_str(part);
            self.statement(&line, depth);
            line.clear();
        }
        self.statement(&line, depth);
    }

    /// One command: `name = arguments`.
    fn statement(&mut self, line: &str, depth: u8) {
        let Some((name, rest)) = line.split_once('=') else {
            return;
        };
        let name = name.trim();
        if name.starts_with("schedule") && rest.contains("load") {
            self.note(text!("folders it watches for .torrent files"));
        }
        if name.starts_with("method.set") && rest.contains("event.download.finished") {
            self.note(text!("what it runs when a torrent finishes"));
        }
        if name.starts_with("method.set") && rest.contains("ratio.command") {
            self.note(text!("what it does with a torrent that reaches its ratio"));
        }
        let args = self.arguments(rest);
        self.set(name, args, depth);
    }

    fn note(&mut self, what: Text) {
        if !self.notes.contains(&what) {
            self.notes.push(what);
        }
    }

    fn set(&mut self, name: &str, args: Vec<Option<String>>, depth: u8) {
        match name {
            "import" | "try_import" => {
                if depth < MAX_DEPTH
                    && let Some(Some(file)) = args.first()
                    && let Some(file) = self.resolve(file)
                {
                    // One that can't be read stops rTorrent, or is skipped.
                    let _ = self.include(&file, depth + 1);
                }
            }
            "method.insert" => {
                let mut args = args.into_iter();
                // Its name, its type, and its first value.
                if let (Some(Some(name)), Some(_), Some(Some(value))) =
                    (args.next(), args.next(), args.next())
                {
                    self.values.insert(name, value);
                }
            }
            "ratio.disable" | "group.seeding.ratio.disable" => {
                self.given.remove("group.seeding.ratio.enable");
            }
            _ => {
                let name = current_name(name);
                let plain = name.strip_suffix(".set").unwrap_or(name);
                match args.first().cloned().flatten() {
                    Some(v) => self.values.insert(plain.to_owned(), v),
                    None => self.values.remove(plain),
                };
                self.given.insert(name.to_owned(), args);
            }
        }
    }

    /// A command's arguments; `None` for one that isn't known.
    fn arguments(&self, text: &str) -> Vec<Option<String>> {
        let text = text.trim();
        if let Some(command) = text.strip_prefix('$') {
            return vec![self.command(command)];
        }
        let mut p = Parser {
            config: self,
            rest: text,
        };
        p.list(&[])
    }

    /// What a command given as `name=arguments` returns.
    fn command(&self, text: &str) -> Option<String> {
        let (name, rest) = text.split_once('=').unwrap_or((text, ""));
        let args = if name.trim() == "cat" {
            let mut p = Parser {
                config: self,
                rest: rest.trim(),
            };
            p.list(&[])
        } else {
            Vec::new()
        };
        self.call(name.trim(), args)
    }

    fn call(&self, name: &str, args: Vec<Option<String>>) -> Option<String> {
        match name {
            "cat" => args.into_iter().collect(),
            "system.env" => {
                let name = args.into_iter().next()??;
                if let Some(v) = self.env.as_ref().and_then(|e| e.get(&name)) {
                    return Some(v.clone());
                }
                (name == "HOME")
                    .then(|| self.home.as_ref().map(|h| h.display().to_string()))
                    .flatten()
            }
            // It puts a `/` after it.
            "session.path" => {
                let p = self.values.get(name)?;
                Some(format!("{}/", p.trim_end_matches('/')))
            }
            _ => self.values.get(name).cloned(),
        }
    }

    /// A path as rTorrent means it: `~` is its user's home, and a relative one is under its
    /// working directory.
    fn resolve(&self, path: &str) -> Option<PathBuf> {
        let path = path.trim();
        if path.is_empty() {
            return None;
        }
        if path == "~" {
            return self.home.clone();
        }
        Invocation {
            home: self.home.clone(),
            cwd: self.cwd.clone(),
            ..Invocation::default()
        }
        .resolve(path.strip_prefix("./").unwrap_or(path))
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values
            .get(name)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
    }

    /// Where it keeps its torrents.
    #[must_use]
    pub fn session(&self) -> Option<PathBuf> {
        self.resolve(self.value("session.path")?)
    }

    /// The socket its remote control listens on.
    #[must_use]
    pub fn socket(&self) -> Option<PathBuf> {
        self.resolve(self.value("network.scgi.open_local")?)
    }

    /// The address its remote control listens on, as `host:port`.
    #[must_use]
    pub fn address(&self) -> Option<(String, u16)> {
        let given = self.value("network.scgi.open_port")?;
        let (host, port) = given.rsplit_once(':').unwrap_or(("", given));
        Some((crate::remote::host_for(host), port.trim().parse().ok()?))
    }

    /// Bytes a second, from the setting in KiB or the one in bytes.
    fn rate(&self, way: &str) -> Option<u64> {
        let kib = self.value(&format!("throttle.global_{way}.max_rate.set_kb"));
        let bytes = self.value(&format!("throttle.global_{way}.max_rate"));
        kib.and_then(size)
            .map(|n| n.saturating_mul(1024))
            .or_else(|| bytes.and_then(size))
            .filter(|&n| n > 0)
    }

    /// When torrents stop seeding by its ratio rule.
    #[must_use]
    pub fn seed_limits(&self) -> Option<SeedLimits> {
        if !self.given.contains_key("group.seeding.ratio.enable") {
            return None;
        }
        let percent = |name: &str, default: u32| {
            self.value(&format!("group.seeding.ratio.{name}"))
                .and_then(|v| v.parse().ok())
                .unwrap_or(default)
        };
        let percent = Some(percent("min", 200))
            .filter(|&p| p > 0)
            .unwrap_or_else(|| percent("max", 300));
        (percent > 0).then(|| SeedLimits {
            ratio: f64::from(percent) / 100.0,
            seed_minutes: 0,
            idle_minutes: 0,
            action: SeedLimitAction::Pause,
        })
    }

    /// What apitorrent can use of it.
    #[must_use]
    pub fn neutral(&self) -> ClientSettings {
        ClientSettings {
            download_location: self
                .value("directory.default")
                .and_then(|d| self.resolve(d))
                .map(|d| d.display().to_string()),
            max_download_rate: self.rate("down"),
            max_upload_rate: self.rate("up"),
            // Its limits are on open sockets and on each torrent.
            max_connections: None,
            max_active_downloading: None,
            max_active_seeding: None,
            max_active_limit: None,
            dont_count_slow: false,
            seed_limits: self.seed_limits(),
            encryption: self.encryption(),
            // It has no setting for the others, so they are as they are here.
            discovery: [
                matches!(self.value("dht.mode"), Some("auto" | "on")),
                true,
                true,
                true,
            ],
            proxy: self.proxy().and_then(Result::ok),
            // Its scripts can move them, in their own way.
            move_completed: None,
        }
    }

    fn encryption(&self) -> ClientEncryption {
        let words: Vec<&str> = self
            .given
            .get("protocol.encryption.set")
            .into_iter()
            .flatten()
            .flatten()
            .map(|w| w.trim())
            .collect();
        let has = |w: &str| words.contains(&w);
        let level = if has("require_RC4") || has("require_rc4") || has("stream_require") {
            1
        } else if has("stream_deny") {
            0
        } else {
            2
        };
        let policy = if level == 1 || has("require") || has("handshake_require") {
            0
        } else if has("none") || has("deny") || has("handshake_deny") {
            2
        } else {
            1
        };
        ClientEncryption {
            in_policy: policy,
            out_policy: policy,
            level,
        }
    }

    /// The proxy its trackers go through, or why it can't come over.
    fn proxy(&self) -> Option<Result<ClientProxy, Text>> {
        let given = self
            .value("network.proxy.http")
            .or_else(|| self.value("network.proxy.global"))?;
        let with_scheme = if given.contains("://") {
            given.to_owned()
        } else {
            format!("http://{given}")
        };
        // Nothing of the address: it can hold a password.
        let wrong = text!("its proxy");
        let Ok(url) = Url::parse(&with_scheme) else {
            return Some(Err(wrong));
        };
        let (kind, names) = match url.scheme() {
            "http" => (ClientProxyKind::Http, true),
            "socks4" => (ClientProxyKind::Socks4, false),
            "socks4a" => (ClientProxyKind::Socks4, true),
            "socks5" => (ClientProxyKind::Socks5, false),
            "socks5h" => (ClientProxyKind::Socks5, true),
            _ => return Some(Err(wrong)),
        };
        let Some(host) = url.host_str() else {
            return Some(Err(wrong));
        };
        let text = |s: &str| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .into_owned()
        };
        Some(Ok(ClientProxy {
            kind,
            hostname: host.trim_matches(['[', ']']).to_owned(),
            port: url.port().unwrap_or(1080),
            username: text(url.username()),
            password: text(url.password().unwrap_or_default()),
            proxy_hostnames: names,
            proxy_peer_connections: false,
            proxy_tracker_connections: true,
            force_proxy: false,
        }))
    }

    /// Settings that have no equivalent here, in plain words.
    #[must_use]
    pub fn notes(&self) -> Vec<Text> {
        let mut notes = self.notes.clone();
        if self.seed_limits().is_some() {
            let least = self
                .value("group.seeding.ratio.upload")
                .and_then(size)
                .unwrap_or(20 << 20);
            if least > 0 {
                notes.push(text!(
                    "uploading at least {least} MiB before its ratio counts",
                    least = least >> 20
                ));
            }
        }
        let most = |name: &str| self.value(name).and_then(size).filter(|&n| n > 0);
        if let Some(n) = most("throttle.max_peers.normal") {
            notes.push(text!("at most {n} peers for each unfinished torrent", n));
        }
        if let Some(n) = most("throttle.max_peers.seed") {
            notes.push(text!("at most {n} peers for each finished torrent", n));
        }
        if let Some(n) = most("throttle.max_uploads") {
            notes.push(text!("at most {n} upload slots for each torrent", n));
        }
        if let Some(a) = self
            .value("network.bind_address")
            .filter(|a| *a != "0.0.0.0")
        {
            notes.push(text!("using only the address {address}", address = a));
        }
        if let Some(Err(why)) = self.proxy() {
            notes.push(why);
        }
        notes
    }
}

/// The file a process reads: the first of these that is there.
pub(super) fn file_of(files: &Files, run: &Invocation) -> Option<PathBuf> {
    let there = |p: &PathBuf| {
        // One that can't be reached may well be there.
        !matches!(files.metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    };
    run.var("XDG_CONFIG_HOME")
        .map(|d| Path::new(d).join("rtorrent/rtorrent.rc"))
        .filter(there)
        .or_else(|| {
            let home = run.home.as_ref()?;
            IN_HOME.iter().map(|f| home.join(f)).find(there)
        })
}

/// The configuration files that `dir` holds: a home directory, a config directory, or
/// rTorrent's own folder.
pub(super) fn files_in(files: &Files, dir: &Path) -> impl Iterator<Item = PathBuf> {
    IN_HOME
        .iter()
        .chain(&["rtorrent/rtorrent.rc", "rtorrent.rc"])
        .map(|f| dir.join(f))
        .filter(|f| files.is_file(f))
}

/// The home directory a file is in, by where rTorrent looks for it.
fn home_of(file: &Path) -> Option<PathBuf> {
    let dir = file.parent()?;
    let home = if dir.ends_with(".config/rtorrent") {
        dir.parent()?.parent()?
    } else {
        dir
    };
    Some(home.to_path_buf())
}

/// What a command is called since 0.9, given any of its names.
fn current_name(name: &str) -> &str {
    match name {
        "session" => "session.path.set",
        "directory" => "directory.default.set",
        "scgi_local" => "network.scgi.open_local",
        "scgi_port" => "network.scgi.open_port",
        "upload_rate" => "throttle.global_up.max_rate.set_kb",
        "download_rate" => "throttle.global_down.max_rate.set_kb",
        "encryption" => "protocol.encryption.set",
        "dht" => "dht.mode.set",
        "bind" => "network.bind_address.set",
        "max_peers" => "throttle.max_peers.normal.set",
        "max_peers_seed" => "throttle.max_peers.seed.set",
        "max_uploads" => "throttle.max_uploads.set",
        "http_proxy" | "network.http.proxy_address.set" => "network.proxy.http.set",
        "ratio.enable" => "group.seeding.ratio.enable",
        "ratio.min" | "ratio.min.set" => "group.seeding.ratio.min.set",
        "ratio.max" | "ratio.max.set" => "group.seeding.ratio.max.set",
        "ratio.upload" | "ratio.upload.set" => "group.seeding.ratio.upload.set",
        n => n,
    }
}

/// A number with `K`, `M` or `G` after it, in the binary way.
fn size(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let shift = match text[digits.len()..].chars().next() {
        None => 0,
        Some('k' | 'K') => 10,
        Some('m' | 'M') => 20,
        Some('g' | 'G') => 30,
        Some(_) => return None,
    };
    digits.parse::<u64>().ok()?.checked_mul(1 << shift)
}

/// Reads values: plain ones, quoted ones, `(command,arguments)` and `{lists}`.
struct Parser<'c, 't> {
    config: &'c Config,
    rest: &'t str,
}

impl<'t> Parser<'_, 't> {
    fn skip_spaces(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn take(&mut self, c: char) -> bool {
        self.skip_spaces();
        match self.rest.strip_prefix(c) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// Values with commas between them, up to one of `ends` (not taken) or the end.
    fn list(&mut self, ends: &[char]) -> Vec<Option<String>> {
        let mut out = Vec::new();
        loop {
            out.push(self.value(ends));
            // Anything between a value and the comma has no meaning.
            let next = self
                .rest
                .find(|c| c == ',' || ends.contains(&c))
                .unwrap_or(self.rest.len());
            self.rest = &self.rest[next..];
            if !self.take(',') {
                return out;
            }
        }
    }

    fn value(&mut self, ends: &[char]) -> Option<String> {
        self.skip_spaces();
        if self.take('"') {
            let text = self.quoted();
            return match text.strip_prefix('$') {
                Some(command) => self.config.command(command),
                None => Some(text),
            };
        }
        if self.take('(') {
            let value = self.call();
            self.take(')');
            return value;
        }
        if self.take('{') {
            let all = self.list(&['}']);
            self.take('}');
            return all
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .map(|v| v.join(","));
        }
        let word = self.word(ends);
        match word.strip_prefix('$') {
            Some(command) => self.config.command(command),
            None => Some(word.to_owned()),
        }
    }

    /// Inside brackets: a command's name, then its arguments.
    fn call(&mut self) -> Option<String> {
        self.skip_spaces();
        if self.take('(') {
            // One to run later. What it would say now is near enough.
            let value = self.call();
            self.take(')');
            return value;
        }
        let name = self.word(&[')']).to_owned();
        let args = if self.take(',') {
            self.list(&[')'])
        } else {
            Vec::new()
        };
        self.config.call(&name, args)
    }

    fn word(&mut self, ends: &[char]) -> &'t str {
        let end = self
            .rest
            .find(|c| c == ',' || ends.contains(&c))
            .unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        word.trim()
    }

    /// The rest of a quoted value, whose first quote is taken.
    fn quoted(&mut self) -> String {
        let mut out = String::new();
        let mut chars = self.rest.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.rest = &self.rest[i + 1..];
                    return out;
                }
                '\\' => out.extend(chars.next().map(|(_, c)| c)),
                c => out.push(c),
            }
        }
        self.rest = "";
        out
    }
}
