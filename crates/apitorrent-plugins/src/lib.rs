//! apitorrent's plugin host: TypeScript plugins (bundled to one ES module) on embedded V8.
//!
//! - **One isolate per plugin**, each on its own thread, with a JavaScript heap limit and a
//!   separate budget for `ArrayBuffer` memory (which the heap limit doesn't cover).
//! - **A watchdog** terminates code that runs too long without yielding, and the heap-limit
//!   callback terminates a plugin that runs out of memory. Both record why, in the plugin's
//!   log and its `error`.
//! - **Every privileged call is an op checked against the plugin's grants.** The grants are
//!   what an admin approved from the manifest; an upgrade that asks for more waits for
//!   approval while the old version keeps running.
//! - **Globals are a curated web subset**: `fetch` (host-checked, strict TLS), `URL`,
//!   `TextEncoder`/`TextDecoder`, timers, `structuredClone`, `AbortController`,
//!   `Headers`/`Request`/`Response`, `crypto`, `console` (to the plugin's log). No
//!   filesystem, process, environment, sockets, WebAssembly or `Deno`.
//! - **The `apitorrent` API** reaches the app through [`AppApi`], implemented by the core.
//!
//! [`PluginHost`] implements [`PluginService`], which the HTTP server uses for the
//! management endpoints and for plugin routes. Roles connect plugins to the rest of the
//! daemon: [`dns::PluginDnsProvider`] makes a `dns-provider` plugin ACME's DNS-01
//! provider, [`tracker::PluginTrackerAdapters`] gives the core its `tracker-adapter`
//! plugins, and [`search::PluginSearch`] its `search` plugins.

// The helpers in `tests/common` name this crate as the tests outside it do.
#[cfg(test)]
extern crate self as apitorrent_plugins;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

mod alloc;
pub mod dns;
mod fetch;
mod logs;
mod ops;
mod runtime;
pub mod search;
mod secrets;
mod smtp;
mod store;
pub mod tracker;
mod watchdog;

use apitorrent_text::{Text, text};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use deno_core::v8;
use tokio::sync::{mpsc, oneshot, watch};

use apitorrent_plugin_api::mail::MailServers;
use apitorrent_plugin_api::network::NetworkGrants;
use apitorrent_plugin_api::{
    AppApi, BoxFuture, Credentials, InstallPluginResponse, InstanceMemory, PLUGIN_BUNDLE_FORMAT,
    PendingPlugin, PluginApiScope, PluginBackup, PluginBundle, PluginCapabilities, PluginData,
    PluginError, PluginHttpRequest, PluginHttpResponse, PluginInfo, PluginLogEntry, PluginLogLevel,
    PluginManifest, PluginRole, PluginRouteAuth, PluginService, PluginSettings, PluginStatus,
    capabilities, schema, validate,
};

pub use fetch::{CurrentProxy, FetchConfig};

use apitorrent_types::spaces::{DEFAULT_SPACE, SpaceId};

use crate::logs::LogRing;
use crate::ops::PluginCtx;
use crate::runtime::{HostMsg, Limits, RunShared, STOP_GRACE};
use crate::store::{PluginRow, Store, StoreError};
use crate::watchdog::Watchdog;

/// How the host runs plugins.
#[derive(Clone)]
pub struct HostConfig {
    /// Where plugins live: `<data dir>/plugins`.
    pub dir: PathBuf,
    /// Each plugin's JavaScript heap limit.
    pub heap_limit: usize,
    /// Each plugin's `ArrayBuffer` memory limit (outside the heap).
    pub buffer_limit: usize,
    /// The longest a plugin may run without yielding before the watchdog stops it.
    pub max_turn: Duration,
    /// The shortest interval a scheduled job may ask for.
    pub min_schedule_interval: Duration,
    /// Each plugin's key-value storage limit, keys plus values.
    pub kv_quota: usize,
    /// Log lines kept per plugin.
    pub log_capacity: usize,
    /// How long a plugin route may take to answer.
    pub http_timeout: Duration,
    pub fetch: FetchConfig,
    /// Checks the API tokens that clients of `tokens:verify` plugins sign in with. `None`
    /// when authentication is off: such plugins then can't sign anyone in themselves.
    pub credentials: Option<Arc<dyn Credentials>>,
    /// How long a plugin's login session lasts unused.
    pub session_idle: Duration,
    /// What mail servers' certificates are checked with, in place of the system's trust.
    #[cfg(test)]
    pub(crate) mail_tls: Option<Arc<tokio_rustls::rustls::ClientConfig>>,
}

impl std::fmt::Debug for HostConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostConfig")
            .field("dir", &self.dir)
            .field("heap_limit", &self.heap_limit)
            .field("buffer_limit", &self.buffer_limit)
            .field("max_turn", &self.max_turn)
            .field("min_schedule_interval", &self.min_schedule_interval)
            .field("kv_quota", &self.kv_quota)
            .field("log_capacity", &self.log_capacity)
            .field("http_timeout", &self.http_timeout)
            .field("fetch", &self.fetch)
            .field("credentials", &self.credentials.is_some())
            .field("session_idle", &self.session_idle)
            .finish_non_exhaustive()
    }
}

impl HostConfig {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            heap_limit: 64 * 1024 * 1024,
            buffer_limit: 64 * 1024 * 1024,
            max_turn: Duration::from_secs(2),
            min_schedule_interval: Duration::from_secs(60),
            kv_quota: 16 * 1024 * 1024,
            log_capacity: 1000,
            http_timeout: Duration::from_secs(30),
            fetch: FetchConfig::default(),
            credentials: None,
            // qBittorrent's own default.
            session_idle: Duration::from_secs(3600),
            #[cfg(test)]
            mail_tls: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("the plugin store failed: {0}")]
    Store(String),
    #[error("{0}")]
    Startup(String),
}

impl From<StoreError> for PluginError {
    fn from(e: StoreError) -> Self {
        tracing::error!(error = %e, "plugin store error");
        Self::Internal(text!("the plugin store failed"))
    }
}

/// The plugin host. Cheap to clone.
#[derive(Clone)]
pub struct PluginHost {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for PluginHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginHost")
            .field("dir", &self.inner.config.dir)
            .finish_non_exhaustive()
    }
}

struct Inner {
    config: Arc<HostConfig>,
    store: Arc<Store>,
    app: Arc<dyn AppApi>,
    main: tokio::runtime::Handle,
    fetcher: Arc<fetch::Fetcher>,
    mailer: Arc<smtp::Mailer>,
    watchdog: Watchdog,
    handles: secrets::Handles,
    slots: Mutex<HashMap<String, Slot>>,
    /// Serialises installs, approvals, starts and stops.
    lifecycle: tokio::sync::Mutex<()>,
    generation: AtomicU64,
}

struct Slot {
    logs: Arc<LogRing>,
    run: Option<Run>,
}

#[derive(Clone)]
struct Run {
    /// The space of a space-aware plugin's instance.
    space: Option<SpaceId>,
    shared: Arc<RunShared>,
    tx: mpsc::UnboundedSender<HostMsg>,
    isolate: v8::IsolateHandle,
    exited: watch::Receiver<bool>,
    manifest: Arc<PluginManifest>,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    reach: Arc<std::sync::RwLock<Reach>>,
}

/// What a plugin may connect to: its manifest's grants, plus those from settings.
#[derive(Debug, Clone)]
pub(crate) struct Reach {
    /// For `fetch`.
    pub net: NetworkGrants,
    /// For `api.email.send`.
    pub mail: MailServers,
}

impl PluginHost {
    /// Open the plugin directory and start every enabled plugin. Call it inside the tokio
    /// runtime that should run app calls and HTTP requests (the daemon's).
    pub fn start(config: HostConfig, app: Arc<dyn AppApi>) -> Result<Self, HostError> {
        let main = tokio::runtime::Handle::try_current()
            .map_err(|_| HostError::Startup("the plugin host needs a tokio runtime".into()))?;
        let store = Store::open(&config.dir).map_err(|e| HostError::Store(e.to_string()))?;
        let fetcher = fetch::Fetcher::new(config.fetch.clone())
            .map_err(|e| HostError::Startup(e.to_string()))?;
        let mailer = smtp::Mailer::new(&config.fetch);
        #[cfg(test)]
        let mailer = match &config.mail_tls {
            Some(tls) => smtp::Mailer::trusting(&config.fetch, tls),
            None => mailer,
        };
        let watchdog = Watchdog::start(config.max_turn)
            .map_err(|e| HostError::Startup(format!("could not start the watchdog: {e}")))?;
        let host = Self {
            inner: Arc::new(Inner {
                config: Arc::new(config),
                store: Arc::new(store),
                app,
                main,
                fetcher: Arc::new(fetcher),
                mailer: Arc::new(mailer),
                watchdog,
                handles: secrets::Handles::new(),
                slots: Mutex::new(HashMap::new()),
                lifecycle: tokio::sync::Mutex::new(()),
                generation: AtomicU64::new(0),
            }),
        };
        let rows = host
            .inner
            .store
            .plugins()
            .map_err(|e| HostError::Store(e.to_string()))?;
        if let Err(e) = host.inner.store.collect_garbage() {
            tracing::warn!(error = %e, "could not clean up old plugin bundles");
        }
        host.sync_blocklists();
        for row in rows {
            if row.enabled
                && row.active_version.is_some()
                && let Err(e) = host.start_run(&row.id)
            {
                tracing::warn!(plugin = %row.id, error = %e, "could not start a plugin");
            }
        }
        Ok(host)
    }

    /// Call a method of a role the plugin provides (`api.roles.provide`), such as a
    /// `source`'s `candidates`. Returns its result as JSON.
    pub async fn call_role(
        &self,
        id: &str,
        role: apitorrent_plugin_api::PluginRole,
        method: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, PluginError> {
        self.call_role_within(id, role, method, args, self.inner.config.http_timeout)
            .await
    }

    /// [`Self::call_role`], waiting this long for the answer.
    async fn call_role_within(
        &self,
        id: &str,
        role: PluginRole,
        method: &str,
        args: serde_json::Value,
        timeout: Duration,
    ) -> Result<serde_json::Value, PluginError> {
        let run = self.running(id)?;
        if !run.manifest.capabilities.roles.contains(&role) {
            return Err(PluginError::InvalidRequest(text!(
                "plugin {id} doesn't have that role",
                id
            )));
        }
        let role = serde_json::to_value(role)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let (reply, rx) = oneshot::channel();
        run.tx
            .send(HostMsg::Role {
                role,
                method: method.to_owned(),
                args,
                reply,
            })
            .map_err(|_| not_running())?;
        match tokio::time::timeout(timeout, rx).await {
            Err(_) => Err(PluginError::Timeout),
            Ok(Err(_)) => Err(not_running()),
            Ok(Ok(r)) => r.map_err(PluginError::Internal),
        }
    }

    /// Running plugins that provide `role`, each with the plain data of the object it
    /// provided (see `api.roles.provide`). Plugins that declare the role but haven't
    /// provided it yet are left out. A space-aware plugin counts once, by its `default`
    /// instance.
    pub fn providers(&self, role: PluginRole) -> Vec<(String, serde_json::Value)> {
        let name = role_name(role);
        let slots = self.inner.slots.lock().expect("slots lock poisoned");
        let mut out: Vec<(String, serde_json::Value)> = slots
            .iter()
            .filter(|(key, _)| !key.contains('@'))
            .filter_map(|(id, slot)| {
                let run = slot.run.as_ref()?;
                if !run.shared.started.load(Ordering::Acquire) {
                    return None;
                }
                Some((id.clone(), run.shared.role(&name)?))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Wait up to `timeout` for the plugin to be running, for callers that may come before
    /// it has started (the daemon's ACME manager, at startup).
    pub async fn wait_running(&self, id: &str, timeout: Duration) -> Result<(), PluginError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            match self.running(id) {
                Ok(_) => return Ok(()),
                Err(e) => {
                    let info = self.info_by_id(id)?;
                    let hopeless = !info.enabled || info.status == PluginStatus::Failed;
                    if hopeless || tokio::time::Instant::now() >= deadline {
                        return Err(match info.status {
                            PluginStatus::AwaitingApproval => {
                                PluginError::NotRunning(text!("the plugin is waiting for approval"))
                            }
                            PluginStatus::Disabled => {
                                PluginError::NotRunning(text!("the plugin is disabled"))
                            }
                            PluginStatus::Failed => PluginError::NotRunning(text!(
                                "the plugin stopped on an error: {error}",
                                error = info.error.unwrap_or_default()
                            )),
                            _ => e,
                        });
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Offer the first-party plugins that ship with the daemon: each is installed as if an
    /// admin had uploaded it, so a new one waits for approval and an upgrade that asks for
    /// more waits too. A version is offered once; a plugin an admin uninstalled isn't
    /// offered again, and neither is an older version than the one installed.
    pub async fn offer_bundled(&self, bundles: Vec<PluginBundle>) {
        for bundle in bundles {
            let (id, version) = (bundle.manifest.id.clone(), bundle.manifest.version.clone());
            match self.offer_one(bundle).await {
                Ok(Some(r)) => tracing::info!(
                    plugin = %id,
                    %version,
                    needs_approval = r.needs_approval,
                    "offered a first-party plugin"
                ),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(plugin = %id, %version, error = %e, "could not offer a first-party plugin");
                }
            }
        }
    }

    async fn offer_one(
        &self,
        bundle: PluginBundle,
    ) -> Result<Option<InstallPluginResponse>, PluginError> {
        let m = &bundle.manifest;
        let offered = self.inner.store.offered(&m.id)?;
        if offered.as_deref() == Some(m.version.as_str()) {
            return Ok(None);
        }
        let row = self.inner.store.plugin(&m.id)?;
        if row.is_none() && offered.is_some() {
            // An admin uninstalled it; respect that.
            self.inner.store.set_offered(&m.id, &m.version)?;
            return Ok(None);
        }
        if let Some(row) = &row {
            let newest = [&row.active_version, &row.pending_version]
                .into_iter()
                .flatten()
                .any(|v| !version_newer(&m.version, v));
            if newest {
                self.inner.store.set_offered(&m.id, &m.version)?;
                return Ok(None);
            }
        }
        let (id, version) = (m.id.clone(), m.version.clone());
        let r = self.install_inner(bundle).await?;
        self.inner.store.set_offered(&id, &version)?;
        Ok(Some(r))
    }

    fn slot_logs(&self, id: &str) -> Arc<LogRing> {
        let mut slots = self.inner.slots.lock().expect("slots lock poisoned");
        slots
            .entry(id.to_owned())
            .or_insert_with(|| Slot {
                logs: Arc::new(LogRing::new(id, self.inner.config.log_capacity)),
                run: None,
            })
            .logs
            .clone()
    }

    /// Keep the secrets in an instance's settings out of its log and errors.
    fn hide_secrets(
        &self,
        key: &str,
        schema: Option<&serde_json::Value>,
        settings: &serde_json::Value,
    ) {
        let secrets = schema.map_or_else(Vec::new, |s| schema::secret_values(s, settings));
        self.slot_logs(key).hide(&secrets);
    }

    fn current_run(&self, id: &str) -> Option<Run> {
        self.inner
            .slots
            .lock()
            .expect("slots lock poisoned")
            .get(id)
            .and_then(|s| s.run.clone())
    }

    fn running(&self, id: &str) -> Result<Run, PluginError> {
        match self.current_run(id) {
            Some(r) if r.shared.started.load(Ordering::Acquire) => Ok(r),
            Some(_) => Err(PluginError::NotRunning(text!(
                "the plugin is still starting"
            ))),
            None => Err(not_running()),
        }
    }

    fn row(&self, id: &str) -> Result<PluginRow, PluginError> {
        self.inner.store.plugin(id)?.ok_or(PluginError::NotFound)
    }

    fn manifest(&self, id: &str, version: &str) -> Result<PluginManifest, PluginError> {
        Ok(self
            .inner
            .store
            .version(id, version)?
            .ok_or_else(|| PluginError::Internal(text!("version {version} is missing", version)))?
            .manifest)
    }

    /// The schema in force: the active version's, or the pending one's before approval.
    fn settings_schema(&self, row: &PluginRow) -> Result<Option<serde_json::Value>, PluginError> {
        let version = row.active_version.as_ref().or(row.pending_version.as_ref());
        Ok(match version {
            Some(v) => self.manifest(&row.id, v)?.settings,
            None => None,
        })
    }

    fn info(&self, row: &PluginRow) -> Result<PluginInfo, PluginError> {
        let active = match &row.active_version {
            Some(v) => Some(self.manifest(&row.id, v)?),
            None => None,
        };
        let pending = match &row.pending_version {
            Some(v) => {
                let manifest = self.manifest(&row.id, v)?;
                let granted = if active.is_some() {
                    row.granted.clone()
                } else {
                    PluginCapabilities::default()
                };
                Some(PendingPlugin {
                    new_capabilities: capabilities::expansion(&manifest.capabilities, &granted),
                    manifest,
                })
            }
            None => None,
        };
        let run = self.current_run(&row.id);
        let status = if active.is_none() {
            PluginStatus::AwaitingApproval
        } else if !row.enabled {
            PluginStatus::Disabled
        } else {
            match run {
                Some(r) if r.shared.started.load(Ordering::Acquire) => PluginStatus::Running,
                Some(_) => PluginStatus::Starting,
                None if row.error.is_some() => PluginStatus::Failed,
                None => PluginStatus::Starting,
            }
        };
        Ok(PluginInfo {
            id: row.id.clone(),
            status,
            enabled: row.enabled,
            active,
            granted: row.granted.clone(),
            pending,
            error: row.error.clone(),
            installed_at: row.installed_at,
            updated_at: row.updated_at,
        })
    }

    fn info_by_id(&self, id: &str) -> Result<PluginInfo, PluginError> {
        self.info(&self.row(id)?)
    }

    /// The spaces a plugin runs instances in: one per space for a space-aware plugin (when
    /// the app has spaces), else `None`, its single global instance.
    fn instance_spaces(&self, row: &PluginRow) -> Result<Vec<Option<SpaceId>>, PluginError> {
        // Before approval none runs, but it can have settings and data.
        let Some(version) = row.active_version.as_ref().or(row.pending_version.as_ref()) else {
            return Ok(vec![None]);
        };
        if self.manifest(&row.id, version)?.space_aware {
            Ok(self.inner.app.spaces().into_iter().map(Some).collect())
        } else {
            Ok(vec![None])
        }
    }

    /// The instance that serves `space` for plugin `id`: its own there if it is
    /// space-aware, else its only one.
    fn key_for(&self, id: &str, space: SpaceId) -> String {
        if self.space_aware_id(id) {
            instance_key(id, Some(space))
        } else {
            id.to_owned()
        }
    }

    fn space_aware_id(&self, id: &str) -> bool {
        self.row(id).is_ok_and(|row| {
            row.active_version
                .as_ref()
                .or(row.pending_version.as_ref())
                .and_then(|v| self.manifest(id, v).ok())
                .is_some_and(|m| m.space_aware)
        })
    }

    /// The stored settings of one instance (without defaults).
    fn instance_settings(
        &self,
        row: &PluginRow,
        space: Option<SpaceId>,
    ) -> Result<serde_json::Value, PluginError> {
        Ok(match space {
            Some(s) if s != DEFAULT_SPACE => self
                .inner
                .store
                .space_settings(&row.id, s)?
                .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new())),
            _ => row.settings.clone(),
        })
    }

    /// Start every instance of the active version, each on its own thread.
    fn start_run(&self, id: &str) -> Result<(), PluginError> {
        let row = self.row(id)?;
        let mut first_error = None;
        for space in self.instance_spaces(&row)? {
            if let Err(e) = self.start_instance(&row, space) {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Start one instance: the global one (`None`) or a space-aware plugin's in a space.
    fn start_instance(&self, row: &PluginRow, space: Option<SpaceId>) -> Result<(), PluginError> {
        let id = row.id.as_str();
        let key = instance_key(id, space);
        if self.current_run(&key).is_some() {
            return Ok(());
        }
        let row = row.clone();
        let version = row
            .active_version
            .clone()
            .ok_or_else(|| PluginError::Conflict(text!("no version has been approved yet")))?;
        let stored =
            self.inner.store.version(id, &version)?.ok_or_else(|| {
                PluginError::Internal(text!("version {version} is missing", version))
            })?;
        let code = self.inner.store.read_code(&stored.sha256)?;
        let manifest = Arc::new(stored.manifest);
        let raw = self.instance_settings(&row, space)?;
        let settings = match &manifest.settings {
            Some(s) => schema::with_defaults(s, &raw),
            None => raw,
        };
        self.hide_secrets(&key, manifest.settings.as_ref(), &settings);
        let app = match space {
            Some(s) => self
                .inner
                .app
                .for_space(s)
                .unwrap_or_else(|| self.inner.app.clone()),
            None => self.inner.app.clone(),
        };
        if let Some(s) = &manifest.settings
            && let Err(errors) = schema::validate(s, &settings)
        {
            self.slot_logs(&key).host(
                PluginLogLevel::Warn,
                &format!(
                    "its settings don't match its schema; fix them in the settings: {}",
                    apitorrent_text::in_a_row(errors)
                ),
            );
        }
        // The manifest's own capabilities, which approval made a subset of the grants.
        let caps = manifest.capabilities.clone();
        let reach = Arc::new(std::sync::RwLock::new(reach_of(&caps, &settings)));
        let generation = self.inner.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let shared = Arc::new(RunShared::new(generation));
        let (tx, inbox) = mpsc::unbounded_channel();
        let logs = self.slot_logs(&key);
        let ctx = PluginCtx {
            id: id.to_owned(),
            store_key: key.clone(),
            version: version.clone(),
            caps,
            manifest: manifest.clone(),
            reach: reach.clone(),
            settings,
            app,
            main: self.inner.main.clone(),
            store: self.inner.store.clone(),
            logs: logs.clone(),
            fetcher: self.inner.fetcher.clone(),
            mailer: self.inner.mailer.clone(),
            config: self.inner.config.clone(),
            tx: tx.clone(),
            inbox,
            run: shared.clone(),
        };
        let (exit_tx, exited) = watch::channel(false);
        let stopping = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let weak: Weak<Inner> = Arc::downgrade(&self.inner);
        let (exit_id, exit_key, exit_stopping) = (id.to_owned(), key.clone(), stopping.clone());
        // Signal the exit before clearing the slot: `start_run` checks the signal under the
        // slots lock before recording the run, so a run that ends at once is never recorded
        // after `finish_run` has looked for it.
        let on_exit = Box::new(move |result: runtime::Exit| {
            let _ = exit_tx.send(true);
            if let Some(inner) = weak.upgrade() {
                PluginHost { inner }.finish_run(
                    &exit_id,
                    &exit_key,
                    generation,
                    exit_stopping.load(Ordering::Acquire),
                    result,
                );
            }
        });
        logs.host(PluginLogLevel::Info, &format!("starting version {version}"));
        // Cleared before the thread starts, so a failure it records isn't overwritten.
        self.inner.store.set_error(id, None)?;
        let limits = Limits {
            heap: self.inner.config.heap_limit,
            buffers: self.inner.config.buffer_limit,
        };
        let isolate = runtime::spawn(ctx, code, limits, on_exit).map_err(|e| {
            let msg = text!("could not start its thread"; e);
            let _ = self.inner.store.set_error(id, Some(&msg));
            PluginError::Internal(msg)
        })?;
        self.inner.watchdog.watch(&shared, isolate.clone());
        let mut slots = self.inner.slots.lock().expect("slots lock poisoned");
        if let Some(slot) = slots.get_mut(&key) {
            // The run may already have ended (a plugin that fails at once).
            if !*exited.borrow() {
                slot.run = Some(Run {
                    space,
                    shared,
                    tx,
                    isolate,
                    exited,
                    manifest,
                    stopping,
                    reach,
                });
            }
        }
        Ok(())
    }

    /// Called on the plugin's thread when a run (of instance `key`) ends.
    fn finish_run(
        &self,
        id: &str,
        key: &str,
        generation: u64,
        stopping: bool,
        result: runtime::Exit,
    ) {
        let logs = self.slot_logs(key);
        {
            let mut slots = self.inner.slots.lock().expect("slots lock poisoned");
            if let Some(slot) = slots.get_mut(key)
                && slot
                    .run
                    .as_ref()
                    .is_some_and(|r| r.shared.generation == generation)
            {
                slot.run = None;
            }
        }
        match result {
            Ok(()) => logs.host(PluginLogLevel::Info, "stopped"),
            Err(reason) if stopping => {
                logs.host(PluginLogLevel::Warn, &format!("stopped: {reason}"));
            }
            Err(reason) => {
                let reason = reason.map_words(&|s| logs.scrub(s));
                logs.host(PluginLogLevel::Error, &format!("stopped: {reason}"));
                if let Err(e) = self.inner.store.set_error(id, Some(&reason)) {
                    tracing::error!(plugin = id, error = %e, "could not record a plugin failure");
                }
            }
        }
    }

    /// The keys of a plugin's instances that have slots.
    fn instance_keys(&self, id: &str) -> Vec<String> {
        let prefix = format!("{id}@");
        self.inner
            .slots
            .lock()
            .expect("slots lock poisoned")
            .keys()
            .filter(|k| *k == id || k.starts_with(&prefix))
            .cloned()
            .collect()
    }

    /// Stop every instance of the plugin.
    async fn stop_run(&self, id: &str) {
        let keys = self.instance_keys(id);
        futures_join_all(keys.iter().map(|k| self.stop_instance(k))).await;
    }

    /// Start and stop space-aware plugins' instances to match the spaces there are.
    async fn reconcile_spaces(&self) {
        let _lock = self.inner.lifecycle.lock().await;
        let Ok(rows) = self.inner.store.plugins() else {
            return;
        };
        for row in rows
            .iter()
            .filter(|r| r.enabled && r.active_version.is_some())
        {
            let Ok(spaces) = self.instance_spaces(row) else {
                continue;
            };
            let wanted: Vec<String> = spaces.iter().map(|s| instance_key(&row.id, *s)).collect();
            for key in self.instance_keys(&row.id) {
                if !wanted.contains(&key) && self.current_run(&key).is_some() {
                    self.stop_instance(&key).await;
                    self.inner
                        .slots
                        .lock()
                        .expect("slots lock poisoned")
                        .remove(&key);
                }
            }
            for space in spaces {
                if let Err(e) = self.start_instance(row, space) {
                    tracing::warn!(plugin = %row.id, ?space, error = %e, "could not start an instance");
                }
            }
        }
    }

    /// Stop one instance's run, if any: ask it to stop, then end it after a grace period.
    async fn stop_instance(&self, id: &str) {
        let Some(run) = self.current_run(id) else {
            return;
        };
        run.stopping.store(true, Ordering::Release);
        let _ = run.tx.send(HostMsg::Stop);
        let mut exited = run.exited.clone();
        if tokio::time::timeout(STOP_GRACE, exited.wait_for(|e| *e))
            .await
            .is_err()
        {
            run.shared.set_kill_reason(text!(
                "it didn't stop within {seconds} s",
                seconds = STOP_GRACE.as_secs()
            ));
            run.shared.finish_stop();
            run.isolate.terminate_execution();
            let _ = tokio::time::timeout(Duration::from_secs(5), exited.wait_for(|e| *e)).await;
        }
        // If the thread is truly stuck, forget it rather than block the host.
        let mut slots = self.inner.slots.lock().expect("slots lock poisoned");
        if let Some(slot) = slots.get_mut(id)
            && slot
                .run
                .as_ref()
                .is_some_and(|r| r.shared.generation == run.shared.generation)
        {
            slot.run = None;
        }
    }

    /// Tell the app which plugins may have a blocklist: the enabled ones whose active
    /// version has the capability. One that failed keeps its list.
    fn sync_blocklists(&self) {
        let keep = || -> Result<Vec<String>, PluginError> {
            let mut out = Vec::new();
            for row in self.inner.store.plugins()? {
                if let Some(version) = row.active_version.as_deref().filter(|_| row.enabled)
                    && self
                        .manifest(&row.id, version)?
                        .capabilities
                        .api
                        .contains(&PluginApiScope::BlocklistWrite)
                {
                    out.push(row.id);
                }
            }
            Ok(out)
        };
        match keep() {
            Ok(plugins) => self.inner.app.keep_blocklists(&plugins),
            Err(e) => {
                tracing::error!(error = %e, "could not tell which plugins may have a blocklist");
            }
        }
    }

    async fn restart_if_enabled(&self, id: &str) -> Result<(), PluginError> {
        self.stop_run(id).await;
        self.sync_blocklists();
        if self.row(id)?.enabled {
            self.start_run(id)?;
        }
        Ok(())
    }

    async fn install_inner(
        &self,
        bundle: PluginBundle,
    ) -> Result<InstallPluginResponse, PluginError> {
        validate::bundle(&bundle).map_err(|e| {
            PluginError::InvalidRequest(text!("this isn't a valid plugin"; e.0.join("; ")))
        })?;
        let _lock = self.inner.lifecycle.lock().await;
        let m = &bundle.manifest;
        let sha = store::sha256_hex(bundle.code.as_bytes());
        let existing = self.inner.store.plugin(&m.id)?;
        if let Some(row) = &existing {
            for (slot, pending) in [(&row.active_version, false), (&row.pending_version, true)] {
                if slot.as_deref() == Some(m.version.as_str()) {
                    let stored = self.inner.store.version(&m.id, &m.version)?;
                    if stored.is_some_and(|s| s.sha256 == sha && &s.manifest == m) {
                        return Ok(InstallPluginResponse {
                            plugin: self.info(row)?,
                            needs_approval: pending,
                        });
                    }
                    return Err(PluginError::Conflict(text!(
                        "version {version} of {id} is already installed with different contents; give \
                         the new build a new version",
                        version = m.version,
                        id = m.id
                    )));
                }
            }
        }
        self.inner.store.put_code(&bundle.code)?;
        self.inner.store.add_version(m, &sha)?;
        let logs = self.slot_logs(&m.id);
        let needs_approval = match &existing {
            Some(row) if row.active_version.is_some() => {
                let more = capabilities::expansion(&m.capabilities, &row.granted);
                if more.is_empty() {
                    self.inner
                        .store
                        .set_versions(&m.id, Some(&m.version), &row.granted, None)?;
                    logs.host(
                        PluginLogLevel::Info,
                        &format!("upgraded to version {} (no new capabilities)", m.version),
                    );
                    self.restart_if_enabled(&m.id).await?;
                    false
                } else {
                    self.inner.store.set_versions(
                        &m.id,
                        row.active_version.as_deref(),
                        &row.granted,
                        Some(&m.version),
                    )?;
                    logs.host(
                        PluginLogLevel::Info,
                        &format!(
                            "version {} is waiting for approval: it asks for more ({})",
                            m.version,
                            more.iter()
                                .map(Text::to_string)
                                .collect::<Vec<_>>()
                                .join("; ")
                        ),
                    );
                    true
                }
            }
            _ => {
                self.inner.store.set_versions(
                    &m.id,
                    None,
                    &PluginCapabilities::default(),
                    Some(&m.version),
                )?;
                logs.host(
                    PluginLogLevel::Info,
                    &format!("installed version {}; waiting for approval", m.version),
                );
                true
            }
        };
        if let Err(e) = self.inner.store.collect_garbage() {
            tracing::warn!(error = %e, "could not clean up old plugin bundles");
        }
        Ok(InstallPluginResponse {
            plugin: self.info_by_id(&m.id)?,
            needs_approval,
        })
    }

    async fn approve_inner(&self, id: &str, version: &str) -> Result<PluginInfo, PluginError> {
        let _lock = self.inner.lifecycle.lock().await;
        let row = self.row(id)?;
        if row.pending_version.as_deref() != Some(version) {
            return Err(PluginError::Conflict(
                if let Some(p) = &row.pending_version {
                    text!(
                        "version {version} isn't pending; {pending} is",
                        version,
                        pending = p
                    )
                } else {
                    text!("nothing is waiting for approval")
                },
            ));
        }
        let manifest = self.manifest(id, version)?;
        // The grants become exactly what this version declares.
        self.inner
            .store
            .set_versions(id, Some(version), &manifest.capabilities, None)?;
        self.slot_logs(id)
            .host(PluginLogLevel::Info, &format!("version {version} approved"));
        self.restart_if_enabled(id).await?;
        if let Err(e) = self.inner.store.collect_garbage() {
            tracing::warn!(error = %e, "could not clean up old plugin bundles");
        }
        self.info_by_id(id)
    }

    async fn set_enabled_inner(&self, id: &str, enabled: bool) -> Result<PluginInfo, PluginError> {
        let _lock = self.inner.lifecycle.lock().await;
        let row = self.row(id)?;
        if enabled && row.active_version.is_none() {
            return Err(PluginError::Conflict(text!(
                "approve the plugin before enabling it"
            )));
        }
        self.inner.store.set_enabled(id, enabled)?;
        if enabled {
            self.sync_blocklists();
            self.start_run(id)?;
        } else {
            self.stop_run(id).await;
            self.sync_blocklists();
            self.inner.store.set_error(id, None)?;
        }
        self.info_by_id(id)
    }

    async fn uninstall_inner(&self, id: &str) -> Result<(), PluginError> {
        let _lock = self.inner.lifecycle.lock().await;
        self.row(id)?;
        self.stop_run(id).await;
        self.inner.store.remove(id)?;
        self.sync_blocklists();
        let keys = self.instance_keys(id);
        let mut slots = self.inner.slots.lock().expect("slots lock poisoned");
        for k in keys {
            slots.remove(&k);
        }
        drop(slots);
        if let Err(e) = self.inner.store.collect_garbage() {
            tracing::warn!(error = %e, "could not clean up old plugin bundles");
        }
        tracing::info!(plugin = id, "plugin uninstalled");
        Ok(())
    }

    /// The instance (`None`: the global or `default` one) a request in `space` means.
    fn settings_space(&self, id: &str, space: SpaceId) -> Option<SpaceId> {
        (self.space_aware_id(id) && space != DEFAULT_SPACE).then_some(space)
    }

    async fn restore_data_inner(&self, id: &str, data: PluginData) -> Result<bool, PluginError> {
        let _lock = self.inner.lifecycle.lock().await;
        let row = self.row(id)?;
        let space = self.space_aware_id(id).then_some(data.space);
        if space.is_none() && data.space != DEFAULT_SPACE {
            return Err(PluginError::InvalidRequest(text!(
                "it no longer keeps data for each space"
            )));
        }
        let size = data.entries.iter().map(|(k, v)| k.len() + v.len());
        if size.sum::<usize>() > self.inner.config.kv_quota {
            return Err(PluginError::InvalidRequest(text!(
                "its data takes more room than a plugin has"
            )));
        }
        let json = |v: &String| serde_json::from_str::<serde::de::IgnoredAny>(v).is_ok();
        if !data.entries.iter().all(|(_, v)| json(v)) {
            return Err(PluginError::InvalidRequest(text!("its data can't be read")));
        }
        let key = instance_key(id, space);
        if self.inner.store.keeps_data(&key)? {
            return Ok(false);
        }
        // One that runs may have read that there is nothing.
        self.stop_instance(&key).await;
        let kept = (data.entries, data.jobs);
        let restored = self.inner.store.restore_data(&key, &kept);
        if row.enabled && row.active_version.is_some() {
            self.start_instance(&row, space)?;
        }
        Ok(restored?)
    }

    fn settings_inner(&self, id: &str, space: SpaceId) -> Result<PluginSettings, PluginError> {
        let row = self.row(id)?;
        let schema = self.settings_schema(&row)?;
        let raw = self.instance_settings(&row, self.settings_space(id, space))?;
        let mut values = match &schema {
            Some(s) => schema::with_defaults(s, &raw),
            None => raw,
        };
        if let Some(s) = &schema {
            self.inner
                .handles
                .hide(&self.key_for(id, space), s, &mut values);
        }
        let mut secrets_set = Vec::new();
        if let (Some(s), Some(obj)) = (&schema, values.as_object_mut()) {
            for k in schema::secrets(s) {
                if obj
                    .remove(&k)
                    .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
                {
                    secrets_set.push(k);
                }
            }
        }
        Ok(PluginSettings {
            schema,
            values,
            secrets_set,
        })
    }

    async fn set_settings_inner(
        &self,
        id: &str,
        space: SpaceId,
        values: serde_json::Value,
    ) -> Result<PluginSettings, PluginError> {
        let _lock = self.inner.lifecycle.lock().await;
        let row = self.row(id)?;
        let instance = self.settings_space(id, space);
        let stored = self.instance_settings(&row, instance)?;
        let schema = self
            .settings_schema(&row)?
            .ok_or_else(|| PluginError::InvalidRequest(text!("this plugin has no settings")))?;
        let serde_json::Value::Object(mut incoming) = values else {
            return Err(PluginError::InvalidRequest(text!(
                "settings must be an object"
            )));
        };
        // Secrets the client left out keep their value; `null` clears them.
        for k in schema::secrets(&schema) {
            match incoming.get(&k) {
                None => {
                    if let Some(old) = stored.get(&k) {
                        incoming.insert(k, old.clone());
                    }
                }
                Some(serde_json::Value::Null) => {
                    incoming.remove(&k);
                }
                Some(_) => {}
            }
        }
        let key = self.key_for(id, space);
        let mut merged = serde_json::Value::Object(incoming);
        self.inner
            .handles
            .restore(&key, &schema, &stored, &mut merged)
            .map_err(PluginError::InvalidRequest)?;
        if serde_json::to_vec(&merged).map_or(usize::MAX, |v| v.len()) > schema::MAX_SETTINGS_BYTES
        {
            return Err(PluginError::InvalidRequest(text!(
                "settings are limited to {most} bytes",
                most = schema::MAX_SETTINGS_BYTES
            )));
        }
        let effective = schema::with_defaults(&schema, &merged);
        schema::validate(&schema, &effective)
            .map_err(|errors| PluginError::InvalidRequest(apitorrent_text::in_a_row(errors)))?;
        match instance {
            Some(s) => self.inner.store.set_space_settings(id, s, &merged)?,
            None => self.inner.store.set_settings(id, &merged)?,
        }
        self.hide_secrets(&key, Some(&schema), &effective);
        if let Some(run) = self.current_run(&key) {
            *run.reach.write().expect("grants lock poisoned") =
                reach_of(&run.manifest.capabilities, &effective);
            let _ = run.tx.send(HostMsg::Settings(effective));
        }
        self.slot_logs(&key)
            .host(PluginLogLevel::Info, "settings changed");
        self.settings_inner(id, space)
    }

    async fn http_inner(
        &self,
        id: &str,
        req: PluginHttpRequest,
    ) -> Result<PluginHttpResponse, PluginError> {
        let row = self.row(id)?;
        let Some(version) = &row.active_version else {
            return Err(PluginError::NoRoute);
        };
        let manifest = self.manifest(id, version)?;
        let declared = manifest.capabilities.routes.iter().find(|r| {
            validate::route_matches(&r.path, &req.path) && r.methods.contains(&req.method)
        });
        let Some(route) = declared else {
            return Err(PluginError::NoRoute);
        };
        // The server already refuses these; this keeps a plugin's ordinary routes signed-in
        // only whoever calls the host.
        if route.auth == PluginRouteAuth::Api && req.caller.is_none() {
            return Err(PluginError::Unauthenticated);
        }
        let run = self.running(&self.key_for(id, req.space))?;
        let (reply, rx) = oneshot::channel();
        run.tx
            .send(HostMsg::Http(req, apitorrent_text::current(), reply))
            .map_err(|_| not_running())?;
        match tokio::time::timeout(self.inner.config.http_timeout, rx).await {
            Err(_) => Err(PluginError::Timeout),
            Ok(Err(_)) => Err(not_running()),
            Ok(Ok(r)) => r,
        }
    }

    async fn shutdown_inner(&self) {
        let ids: Vec<String> = self
            .inner
            .slots
            .lock()
            .expect("slots lock poisoned")
            .iter()
            .filter(|(_, s)| s.run.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        let stops = ids.iter().map(|id| self.stop_instance(id));
        futures_join_all(stops).await;
    }
}

/// What a plugin may connect to: the hosts in its manifest, plus those named in the
/// settings fields it declared in `networkFromSettings` and the like.
fn reach_of(caps: &PluginCapabilities, settings: &serde_json::Value) -> Reach {
    let named = |paths: &[String]| -> Vec<String> {
        paths
            .iter()
            .flat_map(|path| schema::strings_at(settings, path))
            .collect()
    };
    Reach {
        net: NetworkGrants::combine(&caps.network, &named(&caps.network_from_settings))
            .with_local(&named(&caps.local_network_from_settings)),
        mail: MailServers::new(&named(&caps.smtp_from_settings)),
    }
}

/// A role's name as plugins write it (`dns-provider`).
pub(crate) fn role_name(role: PluginRole) -> String {
    serde_json::to_value(role)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Whether version `a` is newer than `b`, comparing dot-separated numbers (`1.10.0` >
/// `1.9.2`) and falling back to text for anything else. Equal versions aren't newer.
fn version_newer(a: &str, b: &str) -> bool {
    fn parts(v: &str) -> Option<Vec<u64>> {
        let core = v.split(['-', '+']).next().unwrap_or(v);
        core.split('.').map(|p| p.parse().ok()).collect()
    }
    match (parts(a), parts(b)) {
        (Some(x), Some(y)) => x > y,
        _ => a > b,
    }
}

/// A plugin instance's slot: the plugin id for its global (or `default`) instance,
/// `<id>@<space>` for a space-aware plugin's instance in another space.
fn instance_key(id: &str, space: Option<SpaceId>) -> String {
    match space {
        Some(s) if s != DEFAULT_SPACE => format!("{id}@{s}"),
        _ => id.to_owned(),
    }
}

fn not_running() -> PluginError {
    PluginError::NotRunning(text!("the plugin isn't running"))
}

/// Await futures concurrently (a small `join_all`, to avoid a dependency for one call).
async fn futures_join_all<F: Future<Output = ()>>(futs: impl Iterator<Item = F>) {
    let mut set: Vec<std::pin::Pin<Box<F>>> = futs.map(Box::pin).collect();
    std::future::poll_fn(|cx| {
        set.retain_mut(|f| f.as_mut().poll(cx).is_pending());
        if set.is_empty() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
}

/// Rules fetch a `source` plugin's `.torrent` links through here: with that plugin's own
/// network grants, address checks and strict TLS, exactly as its own `fetch` would. The
/// fetch is noted in the plugin's log.
impl apitorrent_plugin_api::SourceFetcher for PluginHost {
    fn fetch_as(
        &self,
        plugin_id: &str,
        space: SpaceId,
        url: &str,
        max_bytes: usize,
    ) -> BoxFuture<Result<Vec<u8>, apitorrent_plugin_api::AppError>> {
        use apitorrent_plugin_api::AppError;
        // A space-aware source's instance in that space, with its own settings' grants.
        let key = self.key_for(plugin_id, space);
        let run = self.running(&key);
        let fetcher = self.inner.fetcher.clone();
        let logs = self.slot_logs(&key);
        let url = url.to_owned();
        // For messages: the rest of a URL may hold a key.
        let from =
            url::Url::parse(&url).map_or_else(|_| "the link".to_owned(), |u| fetch::origin(&u));
        Box::pin(async move {
            let run = run.map_err(|e| AppError::new("not_running", e.text()))?;
            if !run
                .manifest
                .capabilities
                .roles
                .contains(&apitorrent_plugin_api::PluginRole::Source)
            {
                return Err(AppError::new(
                    "not_capable",
                    text!("the plugin isn't a release source"),
                ));
            }
            let net = run.reach.read().expect("grants lock poisoned").net.clone();
            let args = fetch::FetchArgs {
                url,
                method: "GET".to_owned(),
                headers: Vec::new(),
                redirect: fetch::RedirectMode::Follow,
            };
            let (meta, body) = fetcher.fetch(&net, args, None).await.map_err(|e| match e {
                fetch::FetchError::NotCapable(m) => AppError::new("not_capable", m),
                fetch::FetchError::Failed(m) => AppError::new("fetch_failed", m),
            })?;
            if !(200..300).contains(&meta.status) {
                return Err(AppError::new(
                    "fetch_failed",
                    text!(
                        "{from} answered {status} {status_text}",
                        from,
                        status = meta.status,
                        status_text = meta.status_text
                    ),
                ));
            }
            if body.len() > max_bytes {
                return Err(AppError::new(
                    "fetch_failed",
                    text!(
                        "the file from {from} is larger than {max_bytes} bytes",
                        from,
                        max_bytes
                    ),
                ));
            }
            logs.host(
                PluginLogLevel::Info,
                &format!(
                    "fetched a torrent from {from} for a rule ({} bytes)",
                    body.len()
                ),
            );
            Ok(body)
        })
    }
}

impl PluginService for PluginHost {
    fn memory(&self) -> Vec<InstanceMemory> {
        let slots = self.inner.slots.lock().expect("slots lock poisoned");
        slots
            .values()
            .filter_map(|slot| {
                let run = slot.run.as_ref()?;
                Some(InstanceMemory {
                    plugin: run.manifest.id.clone(),
                    name: PluginManifest::clone(&run.manifest).localized().name,
                    space: run.space,
                    engine: run.shared.engine_bytes.load(Ordering::Relaxed),
                    rust: run.shared.buffer_bytes() + slot.logs.heap_bytes(),
                })
            })
            .collect()
    }

    fn list(&self) -> Vec<PluginInfo> {
        match self.inner.store.plugins() {
            Ok(rows) => rows
                .iter()
                .filter_map(|r| match self.info(r) {
                    Ok(i) => Some(i),
                    Err(e) => {
                        tracing::error!(plugin = %r.id, error = %e, "could not describe a plugin");
                        None
                    }
                })
                .collect(),
            Err(e) => {
                tracing::error!(error = %e, "could not list plugins");
                Vec::new()
            }
        }
    }

    fn get(&self, id: &str) -> Result<PluginInfo, PluginError> {
        self.info_by_id(id)
    }

    fn backup(&self) -> Result<Vec<PluginBackup>, PluginError> {
        let mut out = Vec::new();
        for row in self.inner.store.plugins()? {
            let Some(version) = row.active_version.as_ref().or(row.pending_version.as_ref()) else {
                continue;
            };
            let stored = self.inner.store.version(&row.id, version)?.ok_or_else(|| {
                PluginError::Internal(text!("version {version} is missing", version))
            })?;
            let manifest = stored.manifest;
            let bundle = match self.inner.store.read_code(&stored.sha256) {
                Ok(code) => Some(PluginBundle {
                    format: PLUGIN_BUNDLE_FORMAT,
                    manifest: manifest.clone(),
                    code,
                }),
                // It doesn't start here either. That shouldn't cost everything else its backup.
                Err(e) => {
                    tracing::error!(plugin = %row.id, error = %e, "a plugin's code can't be backed up");
                    None
                }
            };
            let (mut spaces, mut data) = (Vec::new(), Vec::new());
            for space in self.instance_spaces(&row)? {
                let (entries, jobs) = self.inner.store.data(&instance_key(&row.id, space))?;
                let space = space.unwrap_or(DEFAULT_SPACE);
                if !(entries.is_empty() && jobs.is_empty()) {
                    data.push(PluginData {
                        space,
                        entries,
                        jobs,
                    });
                }
                if space != DEFAULT_SPACE
                    && let Some(settings) = self.inner.store.space_settings(&row.id, space)?
                {
                    spaces.push((space, settings));
                }
            }
            out.push(PluginBackup {
                name: manifest.name,
                version: manifest.version,
                enabled: row.enabled,
                settings: row.settings,
                spaces,
                bundle,
                data,
                id: row.id,
            });
        }
        Ok(out)
    }

    fn restore_data(&self, id: String, data: PluginData) -> BoxFuture<Result<bool, PluginError>> {
        let host = self.clone();
        Box::pin(async move { host.restore_data_inner(&id, data).await })
    }

    fn route_auth(&self, id: &str, method: &str, path: &str) -> Option<PluginRouteAuth> {
        let run = self.current_run(id)?;
        run.manifest
            .capabilities
            .routes
            .iter()
            .find(|r| {
                validate::route_matches(&r.path, path) && r.methods.iter().any(|m| m == method)
            })
            .map(|r| r.auth)
    }

    fn install(
        &self,
        bundle: PluginBundle,
    ) -> BoxFuture<Result<InstallPluginResponse, PluginError>> {
        let host = self.clone();
        Box::pin(async move { host.install_inner(bundle).await })
    }

    fn approve(&self, id: String, version: String) -> BoxFuture<Result<PluginInfo, PluginError>> {
        let host = self.clone();
        Box::pin(async move { host.approve_inner(&id, &version).await })
    }

    fn set_enabled(&self, id: String, enabled: bool) -> BoxFuture<Result<PluginInfo, PluginError>> {
        let host = self.clone();
        Box::pin(async move { host.set_enabled_inner(&id, enabled).await })
    }

    fn uninstall(&self, id: String) -> BoxFuture<Result<(), PluginError>> {
        let host = self.clone();
        Box::pin(async move { host.uninstall_inner(&id).await })
    }

    fn logs(
        &self,
        id: &str,
        space: SpaceId,
        after: Option<u64>,
    ) -> Result<Vec<PluginLogEntry>, PluginError> {
        self.row(id)?;
        Ok(self.slot_logs(&self.key_for(id, space)).since(after))
    }

    fn settings(&self, id: &str, space: SpaceId) -> Result<PluginSettings, PluginError> {
        self.settings_inner(id, space)
    }

    fn set_settings(
        &self,
        id: String,
        space: SpaceId,
        values: serde_json::Value,
    ) -> BoxFuture<Result<PluginSettings, PluginError>> {
        let host = self.clone();
        Box::pin(async move { host.set_settings_inner(&id, space, values).await })
    }

    fn space_aware(&self, id: &str) -> bool {
        self.space_aware_id(id)
    }

    fn reaches_local_network(&self, id: &str) -> bool {
        self.row(id).is_ok_and(|row| {
            let versions = [&row.active_version, &row.pending_version];
            versions
                .into_iter()
                .flatten()
                .filter_map(|v| self.manifest(id, v).ok())
                .any(|m| !m.capabilities.local_network_from_settings.is_empty())
        })
    }

    fn spaces_changed(&self) -> BoxFuture<()> {
        let host = self.clone();
        Box::pin(async move { host.reconcile_spaces().await })
    }

    fn http(
        &self,
        id: String,
        req: PluginHttpRequest,
    ) -> BoxFuture<Result<PluginHttpResponse, PluginError>> {
        let host = self.clone();
        Box::pin(async move { host.http_inner(&id, req).await })
    }

    fn shutdown(&self) -> BoxFuture<()> {
        let host = self.clone();
        Box::pin(async move { host.shutdown_inner().await })
    }
}
