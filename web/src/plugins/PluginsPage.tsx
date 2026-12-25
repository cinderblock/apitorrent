// The Plugins page (/plugins): installed plugins, approving what they ask for, enabling
// and disabling them, their logs, and a settings form drawn from each plugin's schema.
//
// Server admins manage everything. A space's admins see the same list, and manage the
// settings and logs of the space-aware plugins' instances in their space; shared plugins
// (one instance for the whole server) are read-only to them.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useMemo, useRef, useState, type ChangeEvent, type FormEvent } from "react";

import { said } from "../i18n/said";
import { ApiRequestError } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { PluginInfo } from "../api/generated/PluginInfo";
import type { PluginLogEntry } from "../api/generated/PluginLogEntry";
import type { PluginManifest } from "../api/generated/PluginManifest";
import type { PluginSettings } from "../api/generated/PluginSettings";
import { Cancelled, describeError, withReauth } from "../auth/flow";
import { ReauthDialog } from "../auth/ReauthDialog";
import { IconSearch, IconSettings } from "../components/Icons";
import { Tip } from "../components/Tip";
import { isDesktop } from "../desktop/bridge";
import { formatDateTime, formatUtc } from "../format";
import { navigate } from "../router";
import { useSpaceContext } from "../spaces/context";
import { useWindowTitle } from "../windowTitle";
import {
  countByFilter,
  formatShortDate,
  groupPlugins,
  hasDistinctUpdateTime,
  type PluginFilter,
} from "./pluginsModel";
import { pluginsApi, readBundle, sendsTests, type TestReport } from "./api";
import { SchemaForm } from "./SchemaForm";
import {
  describeCapabilities,
  secretNames,
  toRequest,
  type JsonSchema,
  type SecretEdit,
  type Values,
} from "./settingsSchema";
import "./plugins.css";
import { formatLocale } from "../i18n/format";

type Change = (action: () => Promise<unknown>) => Promise<boolean>;

const STATUS_TEXT: Record<PluginInfo["status"], string> = {
  awaitingApproval: t`Needs approval`,
  disabled: t`Disabled`,
  starting: t`Starting`,
  running: t`Running`,
  failed: t`Error`,
};

export function PluginsPage({ status, onStatus }: { status: AuthStatus; onStatus: (s: AuthStatus) => void }) {
  useWindowTitle(t`Plugins`);
  const ctx = useSpaceContext();
  const serverAdmin = ctx ? ctx.serverAdmin : status.authDisabled || status.user?.role === "admin";
  // With several spaces, a space-aware plugin's settings are this space's.
  const spaceName = ctx && ctx.spaces.length > 1 ? ctx.current.name : null;
  const [plugins, setPlugins] = useState<PluginInfo[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [unavailable, setUnavailable] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [reauth, setReauth] = useState<{ resolve: () => void; reject: (e: unknown) => void } | null>(null);
  const [approving, setApproving] = useState<PluginInfo | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [filter, setFilter] = useState<PluginFilter>("all");
  const [query, setQuery] = useState("");

  const load = useCallback(async () => {
    try {
      setPlugins(await pluginsApi.list());
      setUnavailable(null);
    } catch (e) {
      if (e instanceof ApiRequestError && (e.code === "plugins_disabled" || e.code === "admin_only")) {
        setUnavailable(e.message);
      } else {
        setError(describeError(e));
      }
    }
  }, []);

  // Statuses change on their own (starting, failing), so keep the list fresh.
  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), 3000);
    return () => clearInterval(timer);
  }, [load]);

  const confirmIdentity = useCallback(
    () => new Promise<void>((resolve, reject) => setReauth({ resolve, reject })),
    [],
  );

  const change: Change = async (action) => {
    setBusy(true);
    setError(null);
    try {
      await withReauth(action, confirmIdentity);
      await load();
      return true;
    } catch (e) {
      if (!(e instanceof Cancelled)) setError(describeError(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  async function install(e: ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    let installed: PluginInfo | null = null;
    let needsApproval = false;
    const ok = await change(async () => {
      const r = await pluginsApi.install(await readBundle(file));
      installed = r.plugin;
      needsApproval = r.needsApproval;
    });
    if (ok && installed) {
      const p: PluginInfo = installed;
      if (needsApproval) setApproving(p);
      else setNotice(t`${{ name: p.active?.name ?? p.id }} was updated; it asked for nothing new.`);
    }
  }

  const scrolled = useRef(false);
  useEffect(() => {
    // Once: the list loads again every few seconds.
    if (!plugins || scrolled.current) return;
    scrolled.current = true;
    if (!location.hash.startsWith("#plugin-")) return;
    const el = document.getElementById(location.hash.slice(1));
    el?.scrollIntoView({ behavior: "smooth", block: "start" });
  }, [plugins]);

  const counts = useMemo(() => countByFilter(plugins ?? []), [plugins]);
  const groups = useMemo(() => groupPlugins(plugins ?? [], filter, query), [plugins, filter, query]);

  // If the user was viewing "Errors" and the last error clears, return to "All".
  useEffect(() => {
    if (filter === "failed" && counts.failed === 0) setFilter("all");
  }, [filter, counts.failed]);

  const filterTabs: { id: PluginFilter; label: string; count: number; dot?: string; show?: boolean }[] = [
    { id: "all", label: t`All`, count: counts.all, show: true },
    { id: "active", label: t({ message: "Active", context: "plugins that run" }), count: counts.active, dot: "active", show: true },
    { id: "pending", label: t`Needs approval`, count: counts.pending, dot: "awaitingApproval", show: true },
    { id: "disabled", label: t`Disabled`, count: counts.disabled, dot: "disabled", show: true },
    { id: "failed", label: t`Errors`, count: counts.failed, dot: "failed", show: counts.failed > 0 },
  ];

  return (
    <div className="account plugins-page">
      <header className="toolbar account-toolbar">
        {!isDesktop() && <h1 className="brand">apitorrent</h1>}
        <button type="button" className="link" onClick={() => navigate("/")}>
          <Trans>← Torrents</Trans>
        </button>
        <span className="spacer" />
        {!unavailable && serverAdmin && (
          <label className="button-like">
            <Trans>Install a plugin…</Trans>
            <input type="file" accept=".json,application/json" hidden onChange={(e) => void install(e)} disabled={busy} />
          </label>
        )}
      </header>

      <div className="plugins-container">
        <header className="plugins-header">
          <div className="plugins-title-row">
            <h2><Trans>Plugins</Trans></h2>
            {spaceName && <span className="plugin-space-pill" dir="auto">{spaceName}</span>}
          </div>
          {serverAdmin ? (
            <div className="plugins-intro">
              <p className="muted">
                <Trans>Plugins run inside apitorrent, each in its own sandbox. A plugin can do only what you approve.</Trans>
              </p>
              <details className="plugins-more-info">
                <summary><Trans>How installing and approving works</Trans></summary>
                <p className="muted">
                  <Trans>
                    You approve which addresses a plugin can contact, what it can do with torrents, and anything else it
                    asks for. If an update asks for new permissions, it waits for your approval while the current version
                    keeps running. Plugin files are <code>*.plugin.json</code>, built with <code>apitorrent-plugin-build</code>.
                  </Trans>
                </p>
              </details>
            </div>
          ) : (
            <p className="muted plugins-intro-text">
              <Trans>
                Plugins marked <em>Per space</em> run separately in each space, with settings and logs you manage here.
                Those marked <em>Shared</em> run once for the whole server, and a server admin manages them.
              </Trans>
            </p>
          )}
        </header>

        {unavailable && <p className="banner-warn plugins-banner">{unavailable}</p>}
        {error && (
          <p className="error-text plugins-banner" role="alert">
            {said(error)}
          </p>
        )}
        {notice && (
          <p className="plugin-notice plugins-banner" role="status">
            <span>{notice}</span>
            <button type="button" className="link" onClick={() => setNotice(null)}>
              <Trans>Dismiss</Trans>
            </button>
          </p>
        )}

        {plugins && plugins.length === 0 && (
          <div className="plugins-empty">
            <p className="muted"><Trans>No plugins installed.</Trans></p>
          </div>
        )}

        {plugins && plugins.length > 0 && (
          <>
            <div className="plugins-controls">
              <div className="plugins-filters" role="group" aria-label={t`Filter plugins by status`}>
                {filterTabs
                  .filter((tab) => tab.show)
                  .map((tab) => (
                    <button
                      key={tab.id}
                      type="button"
                      className={`plugins-filter-btn${filter === tab.id ? " is-active" : ""}${
                        tab.id === "pending" && tab.count > 0 ? " has-attention" : ""
                      }`}
                      aria-pressed={filter === tab.id}
                      onClick={() => setFilter(tab.id)}
                    >
                      {tab.dot && <span className={`plugin-dot plugin-dot-${tab.dot}`} aria-hidden="true" />}
                      <span>{tab.label}</span>
                      <span className="plugins-filter-count">{tab.count}</span>
                    </button>
                  ))}
              </div>
              <label className="plugins-search">
                <IconSearch size={14} className="plugins-search-icon" />
                <input
                  type="search"
                  placeholder={t`Filter plugins…`}
                  aria-label={t`Filter plugins`}
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                />
              </label>
            </div>

            {groups.length === 0 ? (
              <div className="plugins-empty">
                <p className="muted"><Trans>No plugins match this filter.</Trans></p>
                <button
                  type="button"
                  className="link"
                  onClick={() => {
                    setFilter("all");
                    setQuery("");
                  }}
                >
                  <Trans>Clear filters</Trans>
                </button>
              </div>
            ) : (
              <div className="plugins-groups">
                {groups.map((group) => (
                  <section key={group.key} className="plugin-group">
                    {group.label && (
                      <div className="plugin-group-head">
                        <span className={`plugin-dot plugin-dot-${group.key}`} aria-hidden="true" />
                        <h3 className="plugin-group-title">{group.label}</h3>
                        <span className="plugin-group-count">{group.plugins.length}</span>
                      </div>
                    )}
                    <div className="plugin-list">
                      {group.plugins.map((p) => (
                        <PluginCard
                          key={p.id}
                          plugin={p}
                          busy={busy}
                          change={change}
                          onApprove={() => setApproving(p)}
                          serverAdmin={serverAdmin}
                          spaceName={spaceName}
                        />
                      ))}
                    </div>
                  </section>
                ))}
              </div>
            )}
          </>
        )}
      </div>

      {approving && (
        <ApproveDialog
          plugin={approving}
          onCancel={() => setApproving(null)}
          onApprove={async (enable) => {
            const p = approving;
            const version = p.pending!.manifest.version;
            const ok = await change(async () => {
              await pluginsApi.approve(p.id, version);
              if (enable && !p.enabled) await pluginsApi.enable(p.id);
            });
            if (ok) setApproving(null);
          }}
        />
      )}
      {reauth && (
        <ReauthDialog
          status={status}
          reason={t`Installing, approving and removing plugins needs a fresh sign-in.`}
          onDone={(next) => {
            onStatus(next);
            reauth.resolve();
            setReauth(null);
          }}
          onCancel={() => {
            reauth.reject(new Cancelled());
            setReauth(null);
          }}
        />
      )}
    </div>
  );
}

function When({ ms }: { ms: number }) {
  return (
    <>
      <time>{formatDateTime(ms)}</time> <small className="muted">{formatUtc(ms)}</small>
    </>
  );
}

function ManifestSummary({ m }: { m: PluginManifest }) {
  return (
    <>
      <strong dir="auto">{m.name}</strong> <span className="muted">v{m.version}</span>
      {m.author && <span className="muted"> <Trans>by {ph({ author: m.author })}</Trans></span>}
      {m.description && <p className="plugin-description" dir="auto">{m.description}</p>}
    </>
  );
}

function PluginCard({
  plugin: p,
  busy,
  change,
  onApprove,
  serverAdmin,
  spaceName,
}: {
  plugin: PluginInfo;
  busy: boolean;
  change: Change;
  onApprove: () => void;
  serverAdmin: boolean;
  spaceName: string | null;
}) {
  const [open, setOpen] = useState<"settings" | "logs" | "grants" | null>(null);
  const [showPendingCaps, setShowPendingCaps] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);

  const manifest = p.active ?? p.pending?.manifest;
  const displayName = manifest?.name ?? p.id;
  const perSpace = manifest?.spaceAware === true;
  // A space's admin manages a per-space plugin's instance here; a shared one is read-only.
  const mine = serverAdmin || perSpace;
  const hasSettings = Boolean(manifest?.settings) && mine;
  const toggleDrawer = (section: typeof open) => setOpen((cur) => (cur === section ? null : section));
  const distinctUpdate = hasDistinctUpdateTime(p.installedAt, p.updatedAt);
  const pendingCapCount = p.pending?.newCapabilities.length ?? 0;

  return (
    <article id={`plugin-${p.id}`} className={`plugin-card plugin-card-${p.status}`}>
      <div className="plugin-card-main">
        <div className="plugin-card-head">
          <div className="plugin-identity">
            <div className="plugin-title-row">
              <h3 className="plugin-name" dir="auto">{displayName}</h3>
              {manifest && <span className="plugin-version">v{manifest.version}</span>}
              {manifest?.author && <span className="plugin-author"><Trans>by {ph({ author: manifest.author })}</Trans></span>}
              <span className="plugin-scope">{perSpace ? t`Per space` : t`Shared`}</span>
            </div>
            {manifest?.description && <p className="plugin-description" dir="auto">{manifest.description}</p>}
          </div>

          <div className="plugin-header-controls">
            <span className={`plugin-status-pill plugin-status-${p.status}`}>
              <span className="plugin-dot" aria-hidden="true" />
              {STATUS_TEXT[p.status]}
            </span>
            {p.active && serverAdmin && (
              <button
                type="button"
                role="switch"
                aria-checked={p.enabled}
                aria-label={t`Enable ${{ name: displayName }}`}
                className={`plugin-switch${p.enabled ? " is-on" : ""}`}
                disabled={busy}
                onClick={() => void change(() => (p.enabled ? pluginsApi.disable(p.id) : pluginsApi.enable(p.id)))}
              >
                <span className="plugin-switch-thumb" />
              </button>
            )}
          </div>
        </div>

        {!mine && <p className="muted plugin-readonly-note"><Trans>Shared by every space; a server admin manages it.</Trans></p>}

        {p.error && (
          <div className="plugin-callout plugin-callout-error" role="alert">
            <div className="plugin-callout-row">
              <p className="plugin-callout-text">{p.error}</p>
              {p.enabled && serverAdmin && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void change(() => pluginsApi.enable(p.id))}
                >
                  <Trans>Restart</Trans>
                </button>
              )}
            </div>
          </div>
        )}

        {p.pending && serverAdmin && (
          <div className="plugin-callout plugin-callout-warn">
            <div className="plugin-callout-row">
              <div className="plugin-callout-copy">
                <strong>
                  {p.active
                    ? t`Version ${{ version: p.pending.manifest.version }} is waiting for approval.`
                    : t`Waiting for your approval.`}
                </strong>
                {" "}
                <span className="muted">
                  {pendingCapCount === 0
                    ? t`It asks for nothing beyond what it has.`
                    : plural({ count: pendingCapCount }, { one: "This plugin asks for # new permission.", other: "This plugin asks for # new permissions." })}
                </span>
              </div>
              <div className="plugin-callout-actions">
                {pendingCapCount > 0 && (
                  <button
                    type="button"
                    className="link plugin-caps-toggle"
                    aria-expanded={showPendingCaps}
                    onClick={() => setShowPendingCaps((v) => !v)}
                  >
                    {showPendingCaps ? t`Hide details` : t`Details`}
                  </button>
                )}
                <button type="button" className="primary" disabled={busy} onClick={onApprove}>
                  <Trans>Review and approve…</Trans>
                </button>
              </div>
            </div>
            {showPendingCaps && pendingCapCount > 0 && (
              <ul className="plugin-pending-caps">
                {p.pending.newCapabilities.map((cap) => (
                  <li key={cap}>{cap}</li>
                ))}
              </ul>
            )}
          </div>
        )}

        <div className="plugin-card-footer">
          <div className="plugin-card-tools">
            {hasSettings && (
              <button
                type="button"
                className={`plugin-tool-btn${open === "settings" ? " is-open" : ""}`}
                aria-expanded={open === "settings"}
                onClick={() => toggleDrawer("settings")}
              >
                <IconSettings size={13} />
                <span><Trans>Settings</Trans></span>
              </button>
            )}
            {mine && (
              <button
                type="button"
                className={`plugin-tool-btn${open === "logs" ? " is-open" : ""}`}
                aria-expanded={open === "logs"}
                onClick={() => toggleDrawer("logs")}
              >
                <Trans>Logs</Trans>
              </button>
            )}
            {p.active && (
              <button
                type="button"
                className={`plugin-tool-btn${open === "grants" ? " is-open" : ""}`}
                aria-expanded={open === "grants"}
                onClick={() => toggleDrawer("grants")}
              >
                <Trans>Permissions</Trans>
              </button>
            )}
          </div>

          <div className="plugin-card-meta-actions">
            <Tip
              label={t`When it was installed and updated`}
              buttonClassName="plugin-date"
              trigger={
                distinctUpdate
                  ? t`Updated ${{ date: formatShortDate(p.updatedAt) }}`
                  : t`Installed ${{ date: formatShortDate(p.installedAt) }}`
              }
            >
              <Trans>Installed</Trans> <When ms={p.installedAt} />
              {distinctUpdate && (
                <>
                  <br />
                  <Trans>Updated</Trans> <When ms={p.updatedAt} />
                </>
              )}
            </Tip>
            {serverAdmin &&
              (confirmRemove ? (
                <span className="plugin-remove-confirm">
                  <span className="muted"><Trans>Remove it, with its settings and data?</Trans></span>
                  <button
                    type="button"
                    className="danger"
                    disabled={busy}
                    onClick={() => void change(() => pluginsApi.uninstall(p.id))}
                  >
                    <Trans>Remove</Trans>
                  </button>
                  <button type="button" onClick={() => setConfirmRemove(false)}>
                    <Trans>Keep</Trans>
                  </button>
                </span>
              ) : (
                <button type="button" className="link plugin-remove-btn" onClick={() => setConfirmRemove(true)}>
                  <Trans>Remove…</Trans>
                </button>
              ))}
          </div>
        </div>
      </div>

      {open && (
        <div className="plugin-drawer">
          <div className="plugin-drawer-head">
            <span className="plugin-drawer-title">
              {open === "settings"
                ? perSpace && spaceName
                  ? t`Settings in ${{ space: spaceName }}`
                  : t`Settings`
                : open === "logs"
                  ? t`Logs`
                  : t`Permissions granted`}
            </span>
            <button type="button" className="link" onClick={() => setOpen(null)}>
              <Trans>Close</Trans>
            </button>
          </div>
          {open === "grants" && (
            <ul className="plugin-grants">
              {describeCapabilities(p.granted).map((g) => (
                <li key={g}>{g}</li>
              ))}
              {describeCapabilities(p.granted).length === 0 && <li><Trans>Nothing: it only computes.</Trans></li>}
            </ul>
          )}
          {open === "settings" && (
            <>
              {perSpace && spaceName && (
                <p className="muted plugin-drawer-hint"><Trans>Settings for {spaceName}; other spaces have their own.</Trans></p>
              )}
              <SettingsPanel id={p.id} testable={sendsTests(p)} running={p.status === "running"} />
            </>
          )}
          {open === "logs" && <LogsPanel id={p.id} />}
        </div>
      )}
    </article>
  );
}

function ApproveDialog({
  plugin,
  onApprove,
  onCancel,
}: {
  plugin: PluginInfo;
  onApprove: (enable: boolean) => Promise<void>;
  onCancel: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [enable, setEnable] = useState(true);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const pending = plugin.pending!;
  const all = describeCapabilities(pending.manifest.capabilities);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      await onApprove(enable);
    } finally {
      setBusy(false);
    }
  }

  return (
    <dialog ref={dialog} className="dialog wide" onClose={onCancel} aria-labelledby="approve-title">
      <form onSubmit={(e) => void submit(e)}>
        <h2 id="approve-title"><Trans>Approve {ph({ name: pending.manifest.name })}?</Trans></h2>
        <div>
          <ManifestSummary m={pending.manifest} />
        </div>
        {plugin.active ? (
          <>
            <p><Trans>Compared with version {ph({ version: plugin.active.version })}, it asks to:</Trans></p>
            <ul className="plugin-grants">
              {pending.newCapabilities.map((c) => (
                <li key={c}>
                  <strong>{c}</strong>
                </li>
              ))}
            </ul>
          </>
        ) : (
          <p><Trans>It asks to:</Trans></p>
        )}
        <ul className="plugin-grants">
          {all.map((c) => (
            <li key={c}>{c}</li>
          ))}
          {all.length === 0 && <li><Trans>Nothing: it only computes.</Trans></li>}
        </ul>
        <p className="muted">
          <Trans>Approving grants exactly these. It never gets files, programs or other network access.</Trans>
        </p>
        {!plugin.enabled && (
          <label className="plugin-check">
            <input type="checkbox" checked={enable} onChange={(e) => setEnable(e.target.checked)} />
            <span><Trans>Enable it now</Trans></span>
          </label>
        )}
        <div className="actions">
          <button type="button" onClick={onCancel}>
            <Trans>Cancel</Trans>
          </button>
          <button type="submit" className="primary" disabled={busy}>
            <Trans>Approve</Trans>
          </button>
        </div>
      </form>
    </dialog>
  );
}

function SettingsPanel({ id, testable, running }: { id: string; testable: boolean; running: boolean }) {
  const [loaded, setLoaded] = useState<PluginSettings | null>(null);
  const [values, setValues] = useState<Values>({});
  const [secrets, setSecrets] = useState<Record<string, SecretEdit>>({});
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);
  /** Counts what was loaded and saved, so a test's result goes away with the settings it tried. */
  const [revision, setRevision] = useState(0);

  const apply = useCallback((s: PluginSettings) => {
    setLoaded(s);
    setRevision((n) => n + 1);
    setValues(s.values as Values);
    setSecrets(Object.fromEntries(secretNames(s.schema as JsonSchema | null).map((k) => [k, { kind: "keep" }])));
  }, []);

  useEffect(() => {
    pluginsApi.settings(id).then(apply, (e) => setError(describeError(e)));
  }, [id, apply]);

  if (!loaded) return error ? <p className="error-text">{said(error)}</p> : <p className="muted"><Trans>Loading…</Trans></p>;
  const schema = loaded.schema as JsonSchema | null;
  if (!schema) return <p className="muted"><Trans>This plugin has no settings.</Trans></p>;

  async function save(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setSaved(false);
    try {
      apply(await pluginsApi.saveSettings(id, toRequest(schema!, values, secrets)));
      setSaved(true);
    } catch (err) {
      setError(describeError(err));
    } finally {
      setBusy(false);
    }
  }

  const unsaved = JSON.stringify(values) !== JSON.stringify(loaded.values) || Object.values(secrets).some((s) => s.kind !== "keep");
  return (
    <form className="plugin-settings" onSubmit={(e) => void save(e)}>
      <SchemaForm
        schema={schema}
        values={values}
        onChange={(v) => {
          setValues(v);
          setSaved(false);
        }}
        secrets={secrets}
        secretsSet={loaded.secretsSet}
        onSecret={(k, edit) => setSecrets({ ...secrets, [k]: edit })}
      />
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      <div className="actions start">
        <button type="submit" className="primary" disabled={busy}>
          <Trans>Save settings</Trans>
        </button>
        {saved && <span className="muted"><Trans>Settings saved.</Trans></span>}
      </div>
      {testable && (
        <SendTest
          key={revision}
          id={id}
          blocked={unsaved ? t`Save first: a test uses the saved settings.` : running ? null : t`The plugin isn't running.`}
        />
      )}
    </form>
  );
}

/** Tries the saved settings, for a plugin that `sendsTests`. `blocked` says why it can't now. */
function SendTest({ id, blocked }: { id: string; blocked: string | null }) {
  const [report, setReport] = useState<TestReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function send() {
    setBusy(true);
    setReport(null);
    setError(null);
    try {
      setReport(await pluginsApi.test(id));
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <div className="actions start">
        <button type="button" disabled={busy || blocked !== null} onClick={() => void send()}>
          {busy ? t`Sending…` : t`Send a test`}
        </button>
        {blocked && <span className="muted">{blocked}</span>}
      </div>
      {!blocked && (
        <div role="status">
          {error && <p className="error-text">{said(error)}</p>}
          {report?.results.length === 0 && <p className="muted"><Trans>There is nowhere to send to yet. Fill in a service and save.</Trans></p>}
          {report?.results.map((r) => (
            <p key={r.name} className={r.ok ? "muted" : "error-text"}>
              {r.ok ? <Trans>{ph({ service: r.name })}: sent.</Trans> : <Trans>{ph({ service: r.name })}: not sent. {ph({ problem: r.problem ?? "" })}</Trans>}
            </p>
          ))}
        </div>
      )}
    </>
  );
}

function LogsPanel({ id }: { id: string }) {
  const [entries, setEntries] = useState<PluginLogEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const last = useRef<number | undefined>(undefined);

  useEffect(() => {
    let stopped = false;
    const poll = async () => {
      try {
        const more = await pluginsApi.logs(id, last.current);
        if (stopped || more.length === 0) return;
        last.current = more[more.length - 1]!.seq;
        setEntries((old) => [...old, ...more].slice(-1000));
      } catch (e) {
        if (!stopped) setError(describeError(e));
      }
    };
    void poll();
    const timer = setInterval(() => void poll(), 2000);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [id]);

  return (
    <div className="plugin-logs" role="log" aria-live="polite">
      {error && <p className="error-text">{said(error)}</p>}
      {entries.length === 0 && <p className="muted"><Trans>Nothing logged yet.</Trans></p>}
      {entries.map((e) => (
        <div key={e.seq} className={`plugin-log plugin-log-${e.level}`}>
          <time>
            {new Date(e.time).toLocaleTimeString(formatLocale())}{" "}
            <small className="muted"><Trans>{ph({ time: new Date(e.time).toISOString().slice(11, 19) })}Z</Trans></small>
          </time>
          <span className="plugin-log-level">{e.host ? t`host ${{ level: e.level }}` : e.level}</span>
          <span className="plugin-log-message">{e.message}</span>
        </div>
      ))}
    </div>
  );
}
