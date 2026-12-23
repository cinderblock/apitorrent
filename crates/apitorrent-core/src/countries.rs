//! Which country a peer is in, from a database on this machine. No address is ever sent
//! anywhere to find out.
//!
//! By default the database is DB-IP's IP to Country Lite (CC BY 4.0, which asks for a link to
//! DB-IP where the countries show). A new one comes out each month. It is downloaded only
//! while someone looks at peers, and held in memory (some 8 MB) only until ten minutes after.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use maxminddb::Reader;
use tokio::sync::Notify;

use apitorrent_types::countries::{CountriesFrom, PeerCountriesSettings, PeerCountriesStatus};

use crate::{Core, now_ms};

const DOWNLOADS: &str = "https://download.db-ip.com/free";
/// Of a downloaded file's name, before its month.
const NAME: &str = "dbip-country-lite-";
/// How long the database stays in memory after it was last needed.
const KEEP: Duration = Duration::from_mins(10);
const CHECK_EVERY: Duration = Duration::from_secs(60);
/// After a file couldn't be read or downloaded, or this month's isn't out yet.
const RETRY_FILE: Duration = Duration::from_secs(60);
const RETRY_DOWNLOAD: Duration = Duration::from_hours(1);
const RETRY_NEWER: Duration = Duration::from_hours(12);

#[derive(Debug, Default)]
pub(crate) struct CountriesState {
    /// Someone looks at peers, or the settings changed.
    wake: Notify,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    database: Option<Arc<Countries>>,
    /// The file it is, or that couldn't be read, as it was then.
    file: Option<(PathBuf, SystemTime)>,
    /// What [`PeerCountriesStatus`] says of it, also once it left memory.
    about: Option<(String, i64)>,
    used: Option<Instant>,
    retry: Option<Instant>,
    downloading: bool,
    error: Option<String>,
}

impl State {
    fn may_try(&self) -> bool {
        self.retry.is_none_or(|at| Instant::now() >= at)
    }

    fn failed(&mut self, error: String, retry: Duration) {
        tracing::warn!(%error, "peers' countries can't be looked up");
        self.error = Some(error);
        self.retry = Some(Instant::now() + retry);
    }
}

#[derive(serde::Deserialize)]
struct Record<'a> {
    #[serde(borrow)]
    country: Option<Country<'a>>,
}

#[derive(serde::Deserialize)]
struct Country<'a> {
    iso_code: Option<&'a str>,
}

/// A database with countries in it, in memory.
pub(crate) struct Countries(Reader<Vec<u8>>);

impl std::fmt::Debug for Countries {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Countries")
            .field(&self.0.metadata().database_type)
            .finish()
    }
}

impl Countries {
    fn new(bytes: Vec<u8>) -> Result<Self, String> {
        Reader::from_source(bytes)
            .map(Self)
            .map_err(|e| format!("the file isn't a MaxMind database: {e}"))
    }

    /// The two-letter code of the country an address is in.
    pub fn of(&self, ip: IpAddr) -> Option<String> {
        let found = self.0.lookup(ip.to_canonical()).ok()?;
        let code = found.decode::<Record>().ok()??.country?.iso_code?;
        // DB-IP's code for "unknown" is ZZ.
        (code.len() == 2 && code != "ZZ").then(|| code.to_ascii_uppercase())
    }

    pub fn from(&self) -> CountriesFrom {
        let name = &self.0.metadata().database_type;
        if name.starts_with("DBIP") {
            CountriesFrom::DbIp
        } else if name.starts_with("GeoLite") {
            CountriesFrom::MaxMind
        } else {
            CountriesFrom::Other
        }
    }
}

pub(crate) fn validate(s: &PeerCountriesSettings) -> Result<(), String> {
    let file = s.file.trim();
    if s.enabled && !file.is_empty() && !Path::new(file).is_absolute() {
        return Err("the file with countries must be a full path on the server".into());
    }
    Ok(())
}

/// The month a downloaded file is of (`2026-12`), from its name.
fn month_of(name: &str) -> Option<&str> {
    name.strip_prefix(NAME)?.strip_suffix(".mmdb")
}

/// The files downloaded before, newest first.
fn downloaded(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(month_of)
                .is_some()
        })
        .collect();
    all.sort_unstable_by(|a, b| b.cmp(a));
    all
}

/// This month and the one before, in UTC.
fn months(now_ms: i64) -> [String; 2] {
    let today = jiff::Timestamp::from_millisecond(now_ms)
        .unwrap_or_default()
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .date();
    let before = today.first_of_month().yesterday().unwrap_or(today);
    [today, before].map(|d| format!("{:04}-{:02}", d.year(), d.month()))
}

fn read(path: &Path) -> Result<Countries, String> {
    Countries::new(crate::blocklist::read_file(path)?)
}

/// Unpack a downloaded database, look whether it works, and put it in place of older ones.
fn install(packed: Vec<u8>, dir: &Path, month: &str) -> Result<PathBuf, String> {
    let bytes = crate::blocklist::unpack(packed)?;
    Countries::new(bytes.clone())?;
    let keep = |e: std::io::Error| format!("the download couldn't be saved: {e}");
    std::fs::create_dir_all(dir).map_err(keep)?;
    let old = downloaded(dir);
    let path = dir.join(format!("{NAME}{month}.mmdb"));
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(keep)?;
    std::fs::rename(&tmp, &path).map_err(keep)?;
    for o in old.iter().filter(|o| **o != path) {
        if let Err(e) = std::fs::remove_file(o) {
            tracing::warn!(error = %e, file = %o.display(), "could not delete last month's countries");
        }
    }
    Ok(path)
}

impl Core {
    fn countries_state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner
            .countries
            .state
            .lock()
            .expect("countries lock poisoned")
    }

    /// The database to look these peers up in. Without one that has an IP address there is
    /// nothing to look up, nor to download for it: I2P peers have no country, and looking at
    /// them must not send anything over the ordinary network.
    pub(crate) fn countries_for(
        &self,
        peers: impl IntoIterator<Item = Option<IpAddr>>,
    ) -> Option<Arc<Countries>> {
        peers.into_iter().flatten().next()?;
        self.countries()
    }

    /// The database to look peers up in; `None` when that is off, or until it is there. Asking
    /// is what has it loaded.
    fn countries(&self) -> Option<Arc<Countries>> {
        if !self.settings().peer_countries.enabled {
            return None;
        }
        let mut state = self.countries_state();
        state.used = Some(Instant::now());
        if state.database.is_none() {
            self.inner.countries.wake.notify_one();
        }
        state.database.clone()
    }

    /// The settings were replaced; `old` is this part of them before.
    pub(crate) fn countries_settings_changed(&self, old: &PeerCountriesSettings) {
        if self.settings().peer_countries != *old {
            let mut state = self.countries_state();
            state.database = None;
            state.file = None;
            state.about = None;
            state.error = None;
            state.retry = None;
            drop(state);
            self.inner.countries.wake.notify_one();
        }
    }

    pub fn peer_countries_status(&self) -> PeerCountriesStatus {
        let state = self.countries_state();
        PeerCountriesStatus {
            database: state.about.as_ref().map(|(name, _)| name.clone()),
            built_at: state.about.as_ref().map(|(_, at)| *at),
            downloading: state.downloading,
            error: state.error.clone(),
        }
    }

    /// Have peers' countries looked up from now until shutdown. A core doesn't by itself, as
    /// this can download the database.
    pub fn look_up_countries(&self) {
        tokio::spawn(self.clone().countries_loop());
    }

    async fn countries_loop(self) {
        while !self.inner.stopping.load(Ordering::Relaxed) {
            tokio::select! {
                () = self.inner.countries.wake.notified() => {}
                () = tokio::time::sleep(CHECK_EVERY) => {}
                () = self.inner.stop.notified() => return,
            }
            tokio::select! {
                () = self.tend_countries() => {}
                () = self.inner.stop.notified() => return,
            }
        }
    }

    /// Load, replace, or let go of the database, as is due.
    async fn tend_countries(&self) {
        let settings = self.settings().peer_countries;
        let needed = {
            let mut state = self.countries_state();
            let needed = settings.enabled && state.used.is_some_and(|at| at.elapsed() < KEEP);
            if !needed {
                state.database = None;
                state.file = None;
            }
            needed
        };
        if !needed {
            return;
        }
        let own = settings.file.trim();
        if !own.is_empty() {
            self.load_countries(PathBuf::from(own)).await;
            return;
        }
        let dir = self.inner.config.data_dir.join("countries");
        let have = downloaded(&dir).into_iter().next();
        let [month, before] = months(now_ms());
        let current = have
            .as_ref()
            .and_then(|p| p.file_name()?.to_str())
            .and_then(month_of)
            .is_some_and(|m| m >= month.as_str());
        let had = have.is_some();
        if let Some(path) = have {
            self.load_countries(path).await;
        }
        let current = current && self.countries_state().database.is_some();
        if current || !self.countries_state().may_try() {
            return;
        }
        self.countries_state().downloading = true;
        let mut got = self.download_countries(&dir, &month).await;
        // Early in a month its file may not be out yet; the last one will do until then.
        if got.is_err() && !had {
            got = self.download_countries(&dir, &before).await;
        }
        self.countries_state().downloading = false;
        match got {
            Ok(path) => {
                {
                    let mut state = self.countries_state();
                    // If this was last month's, look for this one's later.
                    state.retry = Some(Instant::now() + RETRY_NEWER);
                    state.error = None;
                }
                self.load_countries(path).await;
            }
            Err(e) if had => {
                tracing::debug!(error = %e, "no newer file with countries yet");
                self.countries_state().retry = Some(Instant::now() + RETRY_NEWER);
            }
            Err(e) => self.countries_state().failed(e, RETRY_DOWNLOAD),
        }
    }

    /// Read a database into memory, unless that very file is already there.
    async fn load_countries(&self, path: PathBuf) {
        let loaded = tokio::task::spawn_blocking({
            let core = self.clone();
            move || {
                // A file that isn't there reads as one from long ago, and fails below.
                let changed = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                let file = (path, changed);
                {
                    let state = core.countries_state();
                    if state.file.as_ref() == Some(&file)
                        && (state.database.is_some() || !state.may_try())
                    {
                        return None;
                    }
                }
                Some((read(&file.0), file))
            }
        })
        .await
        .expect("countries task panicked");
        let Some((read, file)) = loaded else { return };
        let mut state = self.countries_state();
        state.file = Some(file);
        match read {
            Ok(database) => {
                let about = database.0.metadata();
                let built = i64::try_from(about.build_epoch).unwrap_or(0) * 1000;
                state.about = Some((about.database_type.clone(), built));
                state.database = Some(Arc::new(database));
                state.error = None;
            }
            Err(e) => {
                state.database = None;
                state.about = None;
                state.failed(e, RETRY_FILE);
            }
        }
    }

    async fn download_countries(&self, dir: &Path, month: &str) -> Result<PathBuf, String> {
        let session = &self.inner.session;
        let proxy = session
            .proxy()
            .filter(apitorrent_engine::ProxySettings::for_trackers);
        let url = format!("{DOWNLOADS}/{NAME}{month}.mmdb.gz");
        let packed = crate::blocklist::fetch(&session.net(), &url, proxy.map(|p| p.proxy)).await?;
        let (dir, month) = (dir.to_owned(), month.to_owned());
        let path = tokio::task::spawn_blocking(move || install(packed, &dir, &month))
            .await
            .expect("countries task panicked")?;
        tracing::info!(file = %path.display(), "downloaded DB-IP's countries");
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn text(s: &str) -> Vec<u8> {
        let mut out = vec![0x40 | u8::try_from(s.len()).unwrap()];
        out.extend_from_slice(s.as_bytes());
        out
    }

    /// A database that knows only that 81.0.0.0/8 is in `code`.
    fn database(name: &str, code: &str) -> Vec<u8> {
        const NODES: u32 = 8;
        let record = |n: u32| n.to_be_bytes()[1..].to_vec();
        let mut out = Vec::new();
        for bit in 0..NODES {
            // On to the next node, and after the last bit to the data; the other way nothing.
            let on = if bit + 1 == NODES {
                NODES + 16
            } else {
                bit + 1
            };
            let one = 81u8 >> (7 - bit) & 1 == 1;
            for side in [false, true] {
                out.extend(record(if side == one { on } else { NODES }));
            }
        }
        out.extend([0; 16]);
        // {"country": {"iso_code": code}}
        out.push(0xE1);
        out.extend(text("country"));
        out.push(0xE1);
        out.extend(text("iso_code"));
        out.extend(text(code));
        out.extend(b"\xAB\xCD\xEFMaxMind.com");
        out.push(0xE9);
        for (key, value) in [
            ("node_count", vec![0xC1, 8]),
            ("record_size", vec![0xA1, 24]),
            ("ip_version", vec![0xA1, 4]),
            ("database_type", text(name)),
            ("languages", vec![0x00, 0x04]),
            ("binary_format_major_version", vec![0xA1, 2]),
            ("binary_format_minor_version", vec![0xA0]),
            ("build_epoch", vec![0x04, 0x02, 0x65, 0x00, 0x00, 0x00]),
            ("description", vec![0xE0]),
        ] {
            out.extend(text(key));
            out.extend(value);
        }
        out
    }

    #[test]
    fn finds_an_addresss_country() {
        let db = Countries::new(database("DBIP-Country-Lite", "NL")).unwrap();
        let of = |ip: &str| db.of(ip.parse().unwrap());
        assert_eq!(of("81.2.3.4").as_deref(), Some("NL"));
        assert_eq!(of("::ffff:81.2.3.4").as_deref(), Some("NL"));
        assert_eq!(of("10.0.0.1"), None);
        assert_eq!(of("2001:db8::1"), None, "it has no IPv6");
        assert_eq!(db.from(), CountriesFrom::DbIp);
        let unknown = Countries::new(database("GeoLite2-Country", "ZZ")).unwrap();
        assert_eq!(unknown.of("81.2.3.4".parse().unwrap()), None);
        assert_eq!(unknown.from(), CountriesFrom::MaxMind);
        assert!(Countries::new(b"<html>".to_vec()).is_err());
    }

    #[test]
    fn a_download_replaces_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("countries");
        let packed = |code| {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gz.write_all(&database("DBIP-Country-Lite", code)).unwrap();
            gz.finish().unwrap()
        };
        let old = install(packed("NL"), &dir, "2026-11").unwrap();
        std::fs::write(dir.join("mine.mmdb"), b"kept").unwrap();
        assert!(install(b"<html>".to_vec(), &dir, "2026-12").is_err());
        assert_eq!(downloaded(&dir), [old]);
        let new = install(packed("BE"), &dir, "2026-12").unwrap();
        assert_eq!(downloaded(&dir), std::slice::from_ref(&new));
        assert!(dir.join("mine.mmdb").exists());
        let db = read(&new).unwrap();
        assert_eq!(db.of("81.0.0.1".parse().unwrap()).as_deref(), Some("BE"));
    }

    #[test]
    fn this_month_and_the_one_before() {
        // 2027-01-01 00:00 UTC.
        assert_eq!(months(1_798_761_600_000), ["2027-01", "2026-12"]);
        assert_eq!(months(1_798_761_599_999), ["2026-12", "2026-11"]);
    }

    /// With a file of one's own: nothing is downloaded, only what is asked for is loaded, and
    /// switching it off lets go of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_of_ones_own() {
        let root = tempfile::tempdir().unwrap();
        let core = Core::start(crate::CoreConfig {
            data_dir: root.path().join("data"),
            download_dir: root.path().join("downloads"),
            session: apitorrent_engine::SessionConfig {
                listen: vec!["127.0.0.1:0".parse().unwrap()],
                ..apitorrent_engine::SessionConfig::default()
            },
        })
        .await
        .unwrap();
        let file = root.path().join("own.mmdb");
        let mut settings = core.settings();
        assert!(settings.peer_countries.enabled);
        settings.peer_countries.file = file.to_string_lossy().into_owned();
        core.set_settings(settings.clone()).await.unwrap();
        // No peers, and peers on I2P only: the file isn't even looked for.
        assert!(core.countries_for([]).is_none());
        assert!(core.countries_for([None, None]).is_none());
        core.tend_countries().await;
        assert_eq!(core.peer_countries_status(), PeerCountriesStatus::default());

        let address = "81.1.1.1".parse().unwrap();
        assert!(core.countries_for([None, Some(address)]).is_none());
        core.tend_countries().await;
        assert!(core.peer_countries_status().error.is_some(), "no file yet");

        std::fs::write(&file, database("Mine", "NL")).unwrap();
        core.tend_countries().await;
        let status = core.peer_countries_status();
        assert_eq!(status.database.as_deref(), Some("Mine"));
        assert_eq!(
            (status.error, status.built_at),
            (None, Some(0x6500_0000_i64 * 1000))
        );
        let db = core.countries().unwrap();
        assert_eq!(db.of("81.1.1.1".parse().unwrap()).as_deref(), Some("NL"));

        settings.peer_countries.enabled = false;
        core.set_settings(settings.clone()).await.unwrap();
        assert!(core.countries().is_none());
        core.tend_countries().await;
        assert_eq!(core.peer_countries_status(), PeerCountriesStatus::default());
        assert!(!root.path().join("data").join("countries").exists());

        settings.peer_countries.enabled = true;
        settings.peer_countries.file = "own.mmdb".into();
        assert!(core.set_settings(settings).await.is_err(), "a full path");
        core.shutdown().await.unwrap();
    }
}
