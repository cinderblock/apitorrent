//! The blocklist from the settings: loaded from a file or a URL, and refreshed while running.
//!
//! - The last list that loaded is kept in `<data dir>/blocklist.cache` and is in force again
//!   from the next start, before any torrent connects. A refresh that fails changes nothing
//!   but the status.
//! - A source without a single readable range is a failure: a sign-in page or an empty file
//!   must not replace a good list.
//! - The daemon's `--blocklist` is a list of its own ([`BlocklistSource::Fixed`]), in force
//!   beside this one. So are the lists plugins supply (see [`plugins`]).

mod plugins;

use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use apitorrent_engine::ban::{Blocklist, BlocklistSource};
use apitorrent_engine::netif::Net;
use apitorrent_tracker::{Http, RequestError, Strict};
use apitorrent_types::blocklist::{BlocklistSettings, BlocklistStatus};

use crate::{Core, CoreError, now_ms};

/// The most that is read from a source, and the most it may unpack to. The largest
/// published lists are some 20 MiB of text.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TEXT: u64 = 256 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// After a failed refresh: the first retry, doubling up to the last.
const FIRST_RETRY_MS: i64 = 5 * 60 * 1000;
const LAST_RETRY_MS: i64 = 60 * 60 * 1000;
const HOUR_MS: i64 = 60 * 60 * 1000;
/// The longest the loop sleeps, so a clock that was set forward is noticed.
const CHECK_EVERY: Duration = Duration::from_secs(15 * 60);
/// What the cache file starts with, before its [`Loaded`] as JSON.
const CACHE_HEADER: &str = "# apitorrent blocklist ";

#[derive(Debug, Default)]
pub(crate) struct BlocklistState {
    /// Wakes the loop: the settings changed, or a refresh was asked for.
    wake: Notify,
    state: Mutex<State>,
    plugins: plugins::PluginLists,
}

#[derive(Debug, Default)]
struct State {
    /// The list in force from the settings' source.
    loaded: Option<Loaded>,
    /// Load the source as soon as possible, whatever the interval says.
    requested: bool,
    refreshing: bool,
    failure: Option<Failure>,
}

/// About a list that loaded; also the first line of the cache file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Loaded {
    source: String,
    updated_at: i64,
    skipped: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Failure {
    message: String,
    at: i64,
    /// Failures in a row.
    count: u32,
}

/// Reject a blocklist setting that can't be used. Anything goes while it is off.
pub(crate) fn validate(s: &BlocklistSettings) -> Result<(), String> {
    if !s.enabled {
        return Ok(());
    }
    let source = s.source.trim();
    if source.is_empty() {
        return Err("the blocklist needs a file or a URL".into());
    }
    if s.is_url() {
        return url::Url::parse(source)
            .map(|_| ())
            .map_err(|e| format!("the blocklist's URL can't be used: {e}"));
    }
    if !Path::new(source).is_absolute() {
        return Err(
            "the blocklist must be an http:// or https:// URL, or the full path of a file on \
             the server"
                .into(),
        );
    }
    Ok(())
}

impl State {
    /// When the next refresh is due; `None` when none is planned.
    fn due_at(&self, s: &BlocklistSettings, now: i64) -> Option<i64> {
        if !s.enabled {
            return None;
        }
        if self.requested {
            return Some(now);
        }
        if s.refresh_hours == 0 {
            return None;
        }
        let interval = i64::from(s.refresh_hours) * HOUR_MS;
        if let Some(f) = &self.failure {
            let retry = FIRST_RETRY_MS << (f.count.saturating_sub(1)).min(8);
            return Some(f.at.min(now) + retry.min(LAST_RETRY_MS).min(interval));
        }
        // A time in the future comes from a clock that was wrong then.
        let last = self.loaded.as_ref().map_or(0, |l| l.updated_at.min(now));
        Some(last + interval)
    }
}

/// A source's list, with the number of lines left out.
#[derive(Debug)]
struct Parsed {
    list: Blocklist,
    skipped: u32,
}

/// Unpack and parse a source. An error when nothing in it is an address range.
fn parse(bytes: Vec<u8>) -> Result<Parsed, String> {
    let text = unpack(bytes)?;
    // Descriptions come in any encoding; the addresses are ASCII.
    let (list, errors) = Blocklist::parse(&String::from_utf8_lossy(&text));
    if list.is_empty() {
        return Err("nothing in it is an address or a range of addresses".into());
    }
    Ok(Parsed {
        list,
        skipped: u32::try_from(errors.len()).unwrap_or(u32::MAX),
    })
}

/// The text of a source: as it is, gzipped, or the first file in a zip.
pub(crate) fn unpack(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return read_all(
            flate2::read::MultiGzDecoder::new(bytes.as_slice()),
            MAX_TEXT,
        )
        .map_err(|e| format!("it couldn't be unpacked: {e}"));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| format!("it couldn't be unpacked: {e}"))?;
        for i in 0..zip.len() {
            let file = zip
                .by_index(i)
                .map_err(|e| format!("it couldn't be unpacked: {e}"))?;
            if file.is_file() {
                return read_all(file, MAX_TEXT)
                    .map_err(|e| format!("it couldn't be unpacked: {e}"));
            }
        }
        return Err("the zip holds no file".into());
    }
    Ok(bytes)
}

/// Everything in `r`, or an error past `max` bytes.
fn read_all(r: impl Read, max: u64) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    r.take(max + 1).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(std::io::Error::other(format!(
            "it is larger than {} MiB",
            max / (1024 * 1024)
        )));
    }
    Ok(out)
}

pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let read = || -> std::io::Result<Vec<u8>> {
        let file = std::fs::File::open(path)?;
        // Reading a pipe or a device could wait for ever.
        if !file.metadata()?.is_file() {
            return Err(std::io::Error::other("it isn't a file"));
        }
        read_all(file, MAX_BYTES)
    };
    read().map_err(|e| format!("the file couldn't be read: {e}"))
}

/// Download a file, through `proxy` if there is one, and through the network interface
/// torrent traffic is bound to.
pub(crate) async fn fetch(
    net: &Net,
    url: &str,
    proxy: Option<apitorrent_engine::Proxy>,
) -> Result<Vec<u8>, String> {
    let strict = Strict {
        user_agent: concat!("apitorrent/", env!("CARGO_PKG_VERSION")),
        timeout: FETCH_TIMEOUT,
        connect_timeout: CONNECT_TIMEOUT,
    };
    let http = Http::new(net.clone(), strict, proxy).map_err(|e| e.to_string())?;
    http.run(|client| get(client, url))
        .await
        .unwrap_or_else(|e| Err(format!("the download failed: {e}")))
}

async fn get(client: apitorrent_tracker::Client, url: &str) -> Result<Vec<u8>, String> {
    let failed = |e: RequestError| format!("the download failed: {}", crate::roots::describe(&e));
    let mut response = client.get(url).await.map_err(failed)?;
    if !response.status().is_success() {
        return Err(format!("the server answered HTTP {}", response.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| failed(e.into()))? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > MAX_BYTES {
            return Err(format!(
                "it is larger than {} MiB",
                MAX_BYTES / (1024 * 1024)
            ));
        }
    }
    Ok(body)
}

/// Write the cache file whole, then move it into place.
fn write_cache(path: &Path, about: &Loaded, list: &Blocklist) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    let about = serde_json::to_string(about).expect("serializes");
    writeln!(out, "{CACHE_HEADER}{about}")?;
    for (first, last) in list.ranges() {
        writeln!(out, "{first}-{last}")?;
    }
    out.into_inner()
        .map_err(std::io::IntoInnerError::into_error)?
        .sync_all()?;
    std::fs::rename(&tmp, path)
}

/// The cached list; `None` without one, or if it can't be read.
fn read_cache(path: &Path) -> Option<(Loaded, Blocklist)> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!(error = %e, "could not read the cached blocklist");
            return None;
        }
    };
    let about = text
        .lines()
        .next()
        .and_then(|l| l.strip_prefix(CACHE_HEADER))
        .and_then(|l| serde_json::from_str(l).ok());
    let Some(about) = about else {
        tracing::warn!("the cached blocklist is damaged; loading it again");
        return None;
    };
    let (list, _) = Blocklist::parse(&text);
    Some((about, list))
}

impl Core {
    fn blocklist_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner
            .blocklist
            .state
            .lock()
            .expect("blocklist state poisoned")
    }

    fn blocklist_cache(&self) -> PathBuf {
        self.inner.config.data_dir.join("blocklist.cache")
    }

    /// Put the cached list in force, and decide whether its source is loaded right away: a
    /// file always is (it costs little), a URL only when it changed or never loaded.
    pub(crate) async fn restore_blocklist(&self) {
        let s = self.settings().blocklist;
        if !s.enabled {
            return;
        }
        let path = self.blocklist_cache();
        let cached = tokio::task::spawn_blocking(move || read_cache(&path))
            .await
            .expect("blocklist task panicked");
        let current = cached
            .as_ref()
            .is_some_and(|(about, _)| about.source == s.source.trim());
        let loaded = cached.map(|(about, list)| {
            tracing::info!(ranges = list.len(), "blocklist restored");
            self.inner
                .session
                .set_blocklist(BlocklistSource::Settings, list);
            about
        });
        let mut state = self.blocklist_state();
        state.loaded = loaded;
        state.requested = !current || (!s.is_url() && s.refresh_hours > 0);
    }

    /// The daemon's `--blocklist`, in force beside the settings' list until the next start.
    pub async fn load_fixed_blocklist(&self, path: &Path) -> Result<(), String> {
        let file = path.to_owned();
        let parsed = tokio::task::spawn_blocking(move || read_file(&file).and_then(parse))
            .await
            .expect("blocklist task panicked")?;
        tracing::info!(
            path = %path.display(),
            ranges = parsed.list.len(),
            skipped = parsed.skipped,
            "blocklist loaded"
        );
        self.inner
            .session
            .set_blocklist(BlocklistSource::Fixed, parsed.list);
        Ok(())
    }

    /// The settings were replaced; `old` is the blocklist's part before.
    pub(crate) fn blocklist_settings_changed(&self, old: &BlocklistSettings) {
        let new = self.settings().blocklist;
        if new == *old {
            return;
        }
        if new.enabled && (!old.enabled || new.source.trim() != old.source.trim()) {
            let mut state = self.blocklist_state();
            state.requested = true;
            state.failure = None;
        }
        self.inner.blocklist.wake.notify_one();
    }

    /// Load the list again now, in the background. Does nothing more while that is already
    /// under way.
    pub fn refresh_blocklist(&self) -> Result<BlocklistStatus, CoreError> {
        if !self.settings().blocklist.enabled {
            return Err(CoreError::InvalidRequest("the blocklist is off".into()));
        }
        {
            let mut state = self.blocklist_state();
            if !state.refreshing && !state.requested {
                state.requested = true;
                self.inner.blocklist.wake.notify_one();
            }
        }
        Ok(self.blocklist_status())
    }

    pub fn blocklist_status(&self) -> BlocklistStatus {
        let s = self.settings().blocklist;
        let ranges =
            |source| u32::try_from(self.inner.session.blocklist_len(&source)).unwrap_or(u32::MAX);
        let now = now_ms();
        let plugins = self.plugin_blocklists();
        let state = self.blocklist_state();
        let loaded = state.loaded.as_ref();
        let refreshing = s.enabled && (state.refreshing || state.requested);
        BlocklistStatus {
            ranges: ranges(BlocklistSource::Settings),
            fixed_ranges: ranges(BlocklistSource::Fixed),
            plugins,
            skipped: loaded.map_or(0, |l| l.skipped),
            updated_at: loaded.map(|l| l.updated_at),
            from_earlier_source: s.enabled && loaded.is_some_and(|l| l.source != s.source.trim()),
            refreshing,
            error: state.failure.as_ref().map(|f| f.message.clone()),
            failed_at: state.failure.as_ref().map(|f| f.at),
            next_refresh_at: if refreshing {
                None
            } else {
                state.due_at(&s, now)
            },
        }
    }

    /// Keep the list up to date with the settings until shutdown.
    pub(crate) async fn blocklist_loop(self) {
        while !self.inner.stopping.load(Ordering::Relaxed) {
            let s = self.settings().blocklist;
            if !s.enabled && self.blocklist_state().loaded.take().is_some() {
                // The cache stays, for when it is turned on again.
                self.inner
                    .session
                    .set_blocklist(BlocklistSource::Settings, Blocklist::default());
                tracing::info!("blocklist off");
            }
            if s.enabled && self.blocklist_state().loaded.is_none() {
                self.reuse_cached_blocklist().await;
            }
            let now = now_ms();
            let wait = match self.blocklist_state().due_at(&s, now) {
                Some(at) if at <= now => None,
                Some(at) => {
                    let ms = u64::try_from(at - now).unwrap_or(0);
                    Some(Duration::from_millis(ms).min(CHECK_EVERY))
                }
                None => Some(CHECK_EVERY),
            };
            if let Some(wait) = wait {
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = self.inner.blocklist.wake.notified() => {}
                    () = self.inner.stop.notified() => return,
                }
                continue;
            }
            {
                let mut state = self.blocklist_state();
                state.requested = false;
                state.refreshing = true;
            }
            // The source of this refresh changed or was turned off: what it brings is of no
            // use any more. Any other wake-up lets it finish.
            let outdated = async {
                loop {
                    self.inner.blocklist.wake.notified().await;
                    let now = self.settings().blocklist;
                    if !now.enabled || now.source != s.source {
                        break;
                    }
                }
            };
            let result = tokio::select! {
                r = self.load_blocklist(&s) => Some(r),
                () = outdated => None,
                () = self.inner.stop.notified() => return,
            };
            self.finish_blocklist_refresh(&s, result).await;
        }
    }

    /// Back on after being off: the cached list protects until the source has loaded.
    async fn reuse_cached_blocklist(&self) {
        let path = self.blocklist_cache();
        let cached = tokio::task::spawn_blocking(move || read_cache(&path))
            .await
            .expect("blocklist task panicked");
        if let Some((about, list)) = cached {
            self.inner
                .session
                .set_blocklist(BlocklistSource::Settings, list);
            self.blocklist_state().loaded = Some(about);
        }
    }

    async fn load_blocklist(&self, s: &BlocklistSettings) -> Result<Parsed, String> {
        let source = s.source.trim().to_owned();
        let bytes = if s.is_url() {
            let proxy = self
                .inner
                .session
                .proxy()
                .filter(apitorrent_engine::ProxySettings::for_trackers);
            let net = self.inner.session.net();
            Some(fetch(&net, &source, proxy.map(|p| p.proxy)).await?)
        } else {
            None
        };
        tokio::task::spawn_blocking(move || match bytes {
            Some(b) => parse(b),
            None => parse(read_file(Path::new(&source))?),
        })
        .await
        .expect("blocklist task panicked")
    }

    /// Take in how a refresh went; `None` when it was given up.
    async fn finish_blocklist_refresh(
        &self,
        s: &BlocklistSettings,
        result: Option<Result<Parsed, String>>,
    ) {
        match result {
            None => {}
            Some(Ok(Parsed { list, skipped })) => {
                tracing::info!(
                    source = %s.public_source(),
                    ranges = list.len(),
                    skipped,
                    "blocklist loaded"
                );
                let about = Loaded {
                    source: s.source.trim().to_owned(),
                    updated_at: now_ms(),
                    skipped,
                };
                let path = self.blocklist_cache();
                let cached = about.clone();
                let (list, written) = tokio::task::spawn_blocking(move || {
                    let written = write_cache(&path, &cached, &list);
                    (list, written)
                })
                .await
                .expect("blocklist task panicked");
                if let Err(e) = written {
                    tracing::warn!(error = %e, "could not keep the blocklist for the next start");
                }
                self.inner
                    .session
                    .set_blocklist(BlocklistSource::Settings, list);
                let mut state = self.blocklist_state();
                state.loaded = Some(about);
                state.failure = None;
            }
            Some(Err(message)) => {
                tracing::warn!(
                    source = %s.public_source(),
                    error = %message,
                    "could not refresh the blocklist; keeping the last one"
                );
                let mut state = self.blocklist_state();
                let count = state.failure.as_ref().map_or(0, |f| f.count) + 1;
                state.failure = Some(Failure {
                    message,
                    at: now_ms(),
                    count,
                });
            }
        }
        self.blocklist_state().refreshing = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn settings(source: &str, refresh_hours: u32) -> BlocklistSettings {
        BlocklistSettings {
            enabled: true,
            source: source.into(),
            refresh_hours,
        }
    }

    #[test]
    fn sources_are_validated_only_while_on() {
        let full_path = if cfg!(windows) {
            r"C:\lists\a.p2p"
        } else {
            "/lists/a.p2p"
        };
        for good in [
            "https://list.example/a.gz",
            " http://[::1]:8080/a ",
            full_path,
        ] {
            assert_eq!(validate(&settings(good, 24)), Ok(()), "{good}");
        }
        for bad in ["", "  ", "lists/a.p2p", "ftp://list.example/a", "https://"] {
            assert!(validate(&settings(bad, 24)).is_err(), "{bad}");
            let off = BlocklistSettings {
                enabled: false,
                ..settings(bad, 24)
            };
            assert_eq!(validate(&off), Ok(()), "{bad}");
        }
    }

    #[test]
    fn refreshes_fall_due() {
        let s = settings("https://list.example/a", 24);
        let mut state = State::default();
        assert!(state.due_at(&s, NOW).unwrap() <= NOW, "never loaded");
        state.loaded = Some(Loaded {
            source: s.source.clone(),
            updated_at: NOW,
            skipped: 0,
        });
        assert_eq!(state.due_at(&s, NOW + 5), Some(NOW + 24 * HOUR_MS));
        // A date from a clock that ran ahead doesn't put the refresh off.
        assert_eq!(state.due_at(&s, NOW - 5), Some(NOW - 5 + 24 * HOUR_MS));
        // Failures are retried sooner, less and less often.
        let mut fail = |count| {
            state.failure = Some(Failure {
                message: String::new(),
                at: NOW,
                count,
            });
            state.due_at(&s, NOW).unwrap() - NOW
        };
        assert_eq!(fail(1), FIRST_RETRY_MS);
        assert_eq!(fail(2), 2 * FIRST_RETRY_MS);
        assert_eq!(fail(5), LAST_RETRY_MS);
        assert_eq!(fail(u32::MAX), LAST_RETRY_MS);
        // By hand only, and off.
        let by_hand = settings("https://list.example/a", 0);
        assert_eq!(state.due_at(&by_hand, NOW), None);
        state.requested = true;
        assert_eq!(state.due_at(&by_hand, NOW), Some(NOW));
        let off = BlocklistSettings {
            enabled: false,
            ..s
        };
        assert_eq!(state.due_at(&off, NOW), None);
    }

    #[test]
    fn packed_lists_are_read() {
        let text = b"Caf\xe9, Inc.:1.2.3.0-1.2.3.255\nnonsense\n";
        let check = |bytes: Vec<u8>| {
            let p = parse(bytes).unwrap();
            assert_eq!((p.list.len(), p.skipped), (1, 1));
        };
        check(text.to_vec());

        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(text).unwrap();
        check(gz.finish().unwrap());

        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.add_directory("lists", options).unwrap();
        zip.start_file("lists/ipfilter.dat", options).unwrap();
        zip.write_all(text).unwrap();
        check(zip.finish().unwrap().into_inner());
    }

    #[test]
    fn a_page_without_addresses_is_an_error() {
        for junk in ["", "<html><body>Sign in, please</body></html>"] {
            assert!(parse(junk.as_bytes().to_vec()).is_err());
        }
        // Damaged archives too, rather than a list cut short.
        assert!(parse(vec![0x1f, 0x8b, 8, 0, 0]).is_err());
        assert!(parse(b"PK\x03\x04junk".to_vec()).is_err());
    }

    #[test]
    fn too_much_is_an_error() {
        assert!(read_all(std::io::repeat(b'x'), 10).is_err());
        assert_eq!(read_all(&b"0123456789"[..], 10).unwrap().len(), 10);
    }

    #[test]
    fn the_cache_reads_back() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("blocklist.cache");
        assert_eq!(read_cache(&path), None);
        let (list, _) = Blocklist::parse("1.2.3.0/24\n2001:db8::/32");
        let about = Loaded {
            source: "https://list.example/a?pin=1".into(),
            updated_at: NOW,
            skipped: 3,
        };
        write_cache(&path, &about, &list).unwrap();
        assert_eq!(read_cache(&path), Some((about, list)));
        std::fs::write(&path, "1.2.3.4\n").unwrap();
        assert_eq!(read_cache(&path), None, "no header");
    }
}
