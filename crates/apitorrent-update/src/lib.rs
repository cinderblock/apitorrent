//! Signed self-updates for `apitorrentd`.
//!
//! - [`key`]: the minisign public key compiled in from `release/update-signing.pub`. A
//!   build without that file reports new versions but never installs one.
//! - [`github`]: the latest *published* release of the repository.
//! - [`manifest`]: the signed list of binaries in a release, with their SHA-256.
//! - [`install`]: download, verify and swap the binary.
//! - [`restart`]: start the new binary once the daemon has shut down.
//!
//! An installed update starts at a quiet moment ([`Updater::restart_when`]): the caller says when
//! that is. An admin can ask for it now, and an urgent release doesn't wait.
//!
//! An install needs, in order: a valid signature over the manifest by the compiled-in key,
//! a manifest version newer than the running one (no downgrades), an entry for this
//! build's target, and a download whose size and SHA-256 match. There is no way to skip
//! any of them.

pub mod github;
pub mod install;
pub mod key;
pub mod manifest;
pub mod restart;

use apitorrent_text::{Text, text};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apitorrent_types::update::{
    UpdatePhase, UpdateRelease, UpdateSettings, UpdateStatus, UpdateWaiting,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

pub use github::{Release, Source};
pub use key::{KeyError, UpdateKey};
pub use manifest::{Manifest, ManifestAsset, ManifestError};
pub use semver;

/// The target triple this binary was built for, as the manifest names it.
pub const TARGET: &str = env!("APITORRENT_UPDATE_TARGET");

/// How often the daily check runs.
const CHECK_EVERY: Duration = Duration::from_hours(24);
/// The first check after start waits this long, so a crash loop doesn't hammer GitHub.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(60);
/// Before a restart, for the API's answer to reach the admin who asked.
const ANSWER: Duration = Duration::from_millis(500);

#[derive(Debug, thiserror::Error)]
#[error("{}", self.text())]
pub enum UpdateError {
    Disabled(Text),
    Network(String),
    NoRelease,
    MissingAsset(&'static str),
    Signature(#[from] KeyError),
    Manifest(#[from] ManifestError),
    NotNewer { current: String, offered: String },
    Mismatch(Text),
    Io(Text),
    Busy,
    NothingWaiting,
}

impl UpdateError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Disabled(why) => text!("installing updates is turned off in this build"; why),
            Self::Network(why) => text!("couldn't reach the release server"; why),
            Self::NoRelease => text!("there is no published release yet"),
            Self::MissingAsset(file) => text!("the release has no {file}", file),
            Self::Signature(why) => text!("the update's signature is not valid"; why),
            Self::Manifest(why) => why.text(),
            Self::NotNewer { current, offered } => text!(
                "{offered} is not newer than the running {current}; refusing to downgrade",
                offered,
                current
            ),
            Self::Mismatch(why) => text!("the download doesn't match the signed manifest"; why),
            Self::Io(why) => why.clone(),
            Self::Busy => text!("an update is already being checked or installed"),
            Self::NothingWaiting => text!("no installed update is waiting for a restart"),
        }
    }
}

apitorrent_text::told!(UpdateError);

impl UpdateError {
    /// A short machine-readable code for API errors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Disabled(_) => "update_disabled",
            Self::Network(_) => "update_network",
            Self::NoRelease => "no_release",
            Self::MissingAsset(_) => "update_missing_asset",
            Self::Signature(_) => "update_bad_signature",
            Self::Manifest(_) => "update_bad_manifest",
            Self::NotNewer { .. } => "update_not_newer",
            Self::Mismatch(_) => "update_mismatch",
            Self::Io(_) => "update_io",
            Self::Busy => "update_busy",
            Self::NothingWaiting => "no_update_waiting",
        }
    }
}

/// What the daemon passes in.
#[derive(Debug, Clone)]
pub struct UpdaterConfig {
    /// Settings and the last check are kept in `<data_dir>/update.json`.
    pub data_dir: PathBuf,
    pub current_version: semver::Version,
    /// The executable to replace.
    pub exe: PathBuf,
    /// `None` switches installs off ([`UpdateKey::embedded`] in production).
    pub key: Option<UpdateKey>,
    pub source: Source,
    /// The manifest entry to install ([`TARGET`] in production).
    pub target: String,
}

impl UpdaterConfig {
    /// The running daemon's configuration: this binary, the compiled-in key, GitHub.
    pub fn for_this_binary(data_dir: PathBuf) -> Result<Self, UpdateError> {
        let exe = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .map_err(|e| UpdateError::Io(text!("couldn't find the running executable"; e)))?;
        Ok(Self {
            data_dir,
            current_version: semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("semver"),
            exe,
            key: UpdateKey::embedded(),
            source: Source::github(),
            target: TARGET.to_owned(),
        })
    }
}

/// `<data_dir>/update.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    #[serde(default)]
    settings: UpdateSettings,
    #[serde(default)]
    checked_ms: Option<i64>,
}

#[derive(Debug, Default)]
struct State {
    saved: Saved,
    latest: Option<Release>,
    last_error: Option<Text>,
    phase: UpdatePhase,
}

/// A finished install: the new binary is in place, waiting for a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub from: semver::Version,
    pub to: semver::Version,
    /// It is an urgent security fix, which doesn't wait for a quiet moment.
    pub urgent: bool,
    /// When the first of the updates that haven't started was installed.
    pub since_ms: i64,
}

/// Checks for and installs updates. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Updater {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    config: UpdaterConfig,
    client: reqwest::Client,
    state: Mutex<State>,
    /// One check or install at a time.
    busy: tokio::sync::Mutex<()>,
    /// Set once an install has put a new binary in place.
    installed: watch::Sender<Option<Installed>>,
    /// An admin doesn't want to wait for a quiet moment.
    restart_now: watch::Sender<bool>,
    /// Set once the daemon should end, to start the new binary.
    restarting: watch::Sender<bool>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Updater {
    pub fn new(config: UpdaterConfig) -> Result<Self, UpdateError> {
        let client = config.source.client()?;
        let saved = load(&config.data_dir.join("update.json"));
        install::remove_leftover(&config.exe);
        Ok(Self {
            inner: Arc::new(Inner {
                config,
                client,
                state: Mutex::new(State {
                    saved,
                    ..State::default()
                }),
                busy: tokio::sync::Mutex::new(()),
                installed: watch::channel(None).0,
                restart_now: watch::channel(false).0,
                restarting: watch::channel(false).0,
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.state.lock().expect("not poisoned")
    }

    /// The executable an install replaces.
    pub fn exe(&self) -> &Path {
        &self.inner.config.exe
    }

    /// Why installs are off, if they are.
    pub fn installs_disabled_reason(&self) -> Option<Text> {
        self.inner.config.key.is_none().then(|| {
            text!(
                "this build has no update signing key (release/update-signing.pub), so it can only report new versions"
            )
        })
    }

    pub fn status(&self) -> UpdateStatus {
        let s = self.lock();
        let current = &self.inner.config.current_version;
        let reason = self.installs_disabled_reason();
        UpdateStatus {
            current_version: current.to_string(),
            available: s.latest.as_ref().is_some_and(|r| r.version > *current),
            latest: s.latest.as_ref().map(|r| UpdateRelease {
                version: r.version.to_string(),
                url: r.url.clone(),
                notes: r.notes.clone(),
                published_ms: r.published_ms,
            }),
            installs_enabled: reason.is_none(),
            installs_disabled_reason: reason,
            checked_ms: s.saved.checked_ms,
            last_error: s.last_error.clone(),
            phase: s.phase,
            waiting: self.waiting().map(|w| UpdateWaiting {
                version: w.to.to_string(),
                since_ms: w.since_ms,
                in_use: false,
            }),
            settings: s.saved.settings,
        }
    }

    pub fn settings(&self) -> UpdateSettings {
        self.lock().saved.settings
    }

    pub fn set_settings(&self, settings: UpdateSettings) -> Result<UpdateStatus, UpdateError> {
        let saved = {
            let mut s = self.lock();
            s.saved.settings = settings;
            s.saved.clone()
        };
        self.save(&saved)?;
        Ok(self.status())
    }

    fn save(&self, saved: &Saved) -> Result<(), UpdateError> {
        let path = self.inner.config.data_dir.join("update.json");
        let tmp = path.with_extension("json.tmp");
        let json =
            apitorrent_text::storing(|| serde_json::to_vec_pretty(saved)).expect("serializable");
        std::fs::write(&tmp, json)
            .and_then(|()| std::fs::rename(&tmp, &path))
            .map_err(|e| UpdateError::Io(text!("couldn't save {what}", what = path.display(); e)))
    }

    fn set_phase(&self, phase: UpdatePhase) {
        self.lock().phase = phase;
    }

    /// After a check or an install.
    fn settle_phase(&self) {
        let phase = if *self.inner.restarting.borrow() {
            UpdatePhase::Restarting
        } else if self.inner.installed.borrow().is_some() {
            UpdatePhase::Waiting
        } else {
            UpdatePhase::Idle
        };
        self.set_phase(phase);
    }

    /// The installed update, until the restart into it begins.
    fn waiting(&self) -> Option<Installed> {
        let restarting = *self.inner.restarting.borrow();
        (!restarting)
            .then(|| self.inner.installed.borrow().clone())
            .flatten()
    }

    fn record<T>(&self, r: &Result<T, UpdateError>) {
        let mut s = self.lock();
        s.last_error = r.as_ref().err().map(UpdateError::text);
    }

    /// Ask GitHub for the latest published release.
    pub async fn check(&self) -> Result<UpdateStatus, UpdateError> {
        let _busy = self.inner.busy.try_lock().map_err(|_| UpdateError::Busy)?;
        self.set_phase(UpdatePhase::Checking);
        let r = self.check_locked().await;
        self.record(&r);
        self.settle_phase();
        r.map(|_| self.status())
    }

    async fn check_locked(&self) -> Result<Option<Release>, UpdateError> {
        let latest = github::latest(&self.inner.config.source, &self.inner.client).await?;
        let saved = {
            let mut s = self.lock();
            s.latest.clone_from(&latest);
            s.saved.checked_ms = Some(now_ms());
            s.saved.clone()
        };
        if let Err(e) = self.save(&saved) {
            tracing::warn!(error = %e, "couldn't save the update check time");
        }
        if let Some(r) = &latest
            && r.version > self.inner.config.current_version
        {
            tracing::info!(
                current = %self.inner.config.current_version,
                latest = %r.version,
                url = %r.url,
                "a new apitorrent release is available"
            );
        }
        Ok(latest)
    }

    /// Check, then download, verify and swap in the latest release's binary. On success
    /// the new binary is in place, and waits for a restart (see [`Self::restart_when`]).
    pub async fn install(&self) -> Result<Installed, UpdateError> {
        if let Some(reason) = self.installs_disabled_reason() {
            return Err(UpdateError::Disabled(reason));
        }
        let _busy = self.inner.busy.try_lock().map_err(|_| UpdateError::Busy)?;
        self.set_phase(UpdatePhase::Installing);
        let r = self.install_locked().await;
        self.record(&r);
        match &r {
            Ok(done) => {
                tracing::info!(from = %done.from, to = %done.to, "update installed");
                self.inner.installed.send_replace(Some(done.clone()));
            }
            Err(e) => tracing::warn!(error = %e, "update failed"),
        }
        self.settle_phase();
        r
    }

    async fn install_locked(&self) -> Result<Installed, UpdateError> {
        let c = &self.inner.config;
        let key = c.key.as_ref().expect("checked by install");
        let release = self.check_locked().await?.ok_or(UpdateError::NoRelease)?;
        let manifest_url = release
            .asset(manifest::MANIFEST_NAME)
            .ok_or(UpdateError::MissingAsset(manifest::MANIFEST_NAME))?;
        let sig_url = release
            .asset(manifest::SIGNATURE_NAME)
            .ok_or(UpdateError::MissingAsset(manifest::SIGNATURE_NAME))?;
        let source = &c.source;
        let client = &self.inner.client;
        let manifest_bytes = github::fetch_small(source, client, manifest_url).await?;
        let sig = github::fetch_small(source, client, sig_url).await?;
        let manifest = verify_manifest(
            key,
            &manifest_bytes,
            &String::from_utf8_lossy(&sig),
            &c.current_version,
        )?;
        let asset = manifest.asset(&c.target)?;
        let to = manifest.semver()?;
        let before = self.inner.installed.borrow().clone();
        if let Some(b) = before.as_ref().filter(|b| b.to >= to) {
            // It's in place already.
            return Ok(b.clone());
        }
        let dir = c
            .exe
            .parent()
            .ok_or_else(|| UpdateError::Io(text!("the executable has no directory")))?;
        install::check_writable(dir)?;
        tracing::info!(version = %to, url = %asset.url, "downloading the update");
        let staged = install::download(source, client, asset, dir).await?;
        if before.is_some() {
            install::swap_waiting(staged, &c.exe)?;
        } else {
            install::swap(staged, &c.exe)?;
        }
        Ok(Installed {
            from: c.current_version.clone(),
            to,
            urgent: manifest.urgent || before.as_ref().is_some_and(|b| b.urgent),
            since_ms: before.map_or_else(now_ms, |b| b.since_ms),
        })
    }

    /// Resolves to `Some` once an install has put a new binary in place.
    pub fn installed(&self) -> watch::Receiver<Option<Installed>> {
        self.inner.installed.subscribe()
    }

    /// Don't wait for a quiet moment to start the installed update.
    pub fn restart_now(&self) -> Result<UpdateStatus, UpdateError> {
        if self.inner.installed.borrow().is_none() {
            return Err(UpdateError::NothingWaiting);
        }
        self.inner.restart_now.send_replace(true);
        Ok(self.status())
    }

    /// Once an update is installed, wait until `quiet` resolves, an admin asks for the restart,
    /// or the update is urgent. Then [`Self::restarting`] resolves.
    pub async fn restart_when(&self, quiet: impl Future<Output = ()>) {
        let mut installed = self.installed();
        let mut asked = self.inner.restart_now.subscribe();
        // The senders are in `self`, so none of these can fail.
        let _ = installed.wait_for(Option::is_some).await;
        tokio::time::sleep(ANSWER).await;
        // Neither keeps what it saw: that is a lock, which can't be held across an await.
        let urgent = async {
            let _ = installed
                .wait_for(|i| i.as_ref().is_some_and(|i| i.urgent))
                .await;
        };
        let asked = async {
            let _ = asked.wait_for(|a| *a).await;
        };
        let why = tokio::select! {
            biased;
            () = urgent => {
                "it is an urgent security fix"
            }
            () = asked => {
                tokio::time::sleep(ANSWER).await;
                "an admin asked for it"
            }
            () = quiet => "nobody is watching or downloading",
        };
        // Not in the middle of putting a newer one in place.
        let _busy = self.inner.busy.lock().await;
        tracing::info!("restarting into the new version: {why}");
        self.inner.restarting.send_replace(true);
        self.settle_phase();
    }

    /// Resolves when the daemon should end, to start the installed update.
    pub async fn restarting(&self) {
        let _ = self.inner.restarting.subscribe().wait_for(|r| *r).await;
    }

    /// The update to start now that the daemon has ended. `None` if it ended for another reason,
    /// also while an update was waiting: whoever stopped it doesn't want it started again.
    pub fn to_start(&self) -> Option<Installed> {
        let restarting = *self.inner.restarting.borrow();
        restarting
            .then(|| self.inner.installed.borrow().clone())
            .flatten()
    }

    /// The daily check, and the automatic install when the settings allow it. Runs until
    /// the returned task is aborted.
    pub fn spawn_daily(&self) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(FIRST_CHECK_DELAY).await;
            // A failed check counts too: try again tomorrow, not in a tight loop.
            let mut attempted: Option<i64> = None;
            loop {
                let last = this.lock().saved.checked_ms.max(attempted);
                tokio::time::sleep(next_check_in(last, now_ms())).await;
                if !this.settings().check_daily {
                    // Look again in an hour, in case the setting changes.
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    continue;
                }
                attempted = Some(now_ms());
                match this.check().await {
                    Ok(status) => {
                        if status.available
                            && status.settings.auto_install
                            && status.installs_enabled
                        {
                            tracing::info!(
                                "installing the update automatically (autoInstall is on)"
                            );
                            if this.install().await.is_ok() {
                                return;
                            }
                        }
                    }
                    Err(UpdateError::Busy) => {}
                    Err(e) => tracing::warn!(error = %e, "the update check failed"),
                }
            }
        })
    }
}

fn next_check_in(last: Option<i64>, now: i64) -> Duration {
    let Some(last) = last else {
        return Duration::ZERO;
    };
    let due = last.saturating_add(i64::try_from(CHECK_EVERY.as_millis()).unwrap_or(i64::MAX));
    Duration::from_millis(u64::try_from(due.saturating_sub(now)).unwrap_or(0)).min(CHECK_EVERY)
}

/// Verify `manifest` against `signature` with `key`, parse it, and refuse anything not
/// newer than `current`. The signature is checked before the JSON is even parsed.
pub fn verify_manifest(
    key: &UpdateKey,
    manifest: &[u8],
    signature: &str,
    current: &semver::Version,
) -> Result<Manifest, UpdateError> {
    key.verify(manifest, signature)?;
    let m = Manifest::parse(manifest)?;
    let offered = m.semver()?;
    if offered <= *current {
        return Err(UpdateError::NotNewer {
            current: current.to_string(),
            offered: offered.to_string(),
        });
    }
    Ok(m)
}

fn load(path: &Path) -> Saved {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            tracing::warn!(path = %path.display(), error = %e, "ignoring an unreadable update.json");
            Saved::default()
        }),
        Err(_) => Saved::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_schedule() {
        assert_eq!(next_check_in(None, 1_000), Duration::ZERO);
        let day = 24 * 3600 * 1000;
        assert_eq!(next_check_in(Some(0), day + 5), Duration::ZERO);
        assert_eq!(next_check_in(Some(0), day - 1000), Duration::from_secs(1));
        // A clock that went backwards waits at most a day.
        assert_eq!(next_check_in(Some(10 * day), 0), CHECK_EVERY);
    }

    #[test]
    fn downgrades_and_same_version_are_refused() {
        let k = key::tests::TestKey::new();
        let key = UpdateKey::parse(&k.tauri_public()).unwrap();
        let manifest = |v: &str| {
            serde_json::to_vec(&Manifest {
                product: manifest::PRODUCT.into(),
                version: v.into(),
                pub_date: None,
                notes_url: None,
                urgent: false,
                assets: vec![],
            })
            .unwrap()
        };
        let current = semver::Version::parse("1.2.3").unwrap();
        for v in ["1.2.3", "1.2.2", "0.9.0", "1.2.3-rc.1"] {
            let m = manifest(v);
            assert!(
                matches!(
                    verify_manifest(&key, &m, &k.sign(&m), &current),
                    Err(UpdateError::NotNewer { .. })
                ),
                "{v}"
            );
        }
        let m = manifest("1.2.4");
        verify_manifest(&key, &m, &k.sign(&m), &current).unwrap();
        // A signature over other bytes doesn't carry over.
        assert!(matches!(
            verify_manifest(&key, &manifest("9.9.9"), &k.sign(&m), &current),
            Err(UpdateError::Signature(KeyError::Invalid))
        ));
    }
}
