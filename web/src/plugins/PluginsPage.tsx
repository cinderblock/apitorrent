// The Plugins page (/plugins): installed plugins, approving what they ask for, enabling
// and disabling them, their logs, and a settings form drawn from each plugin's schema.
//
// Server admins manage everything. A space's admins see the same list, and manage the
// settings and logs of the space-aware plugins' instances in their space; shared plugins
// (one instance for the whole server) are read-only to them.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState, type ChangeEvent, type FormEvent } from "react";

import { ApiRequestError } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { PluginInfo } from "../api/generated/PluginInfo";
import type { PluginLogEntry } from "../api/generated/PluginLogEntry";
import type { PluginManifest } from "../api/generated/PluginManifest";
import type { PluginSettings } from "../api/generated/PluginSettings";
import { Cancelled, describeError, withReauth } from "../auth/flow";
import { ReauthDialog } from "../auth/ReauthDialog";
import { isDesktop } from "../desktop/bridge";
import { formatDateTime, formatUtc } from "../format";
import { navigate } from "../router";
import { useWindowTitle } from "../windowTitle";
import { useSpaceContext } from "../spaces/context";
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
  awaitingApproval: t`Waiting for approval`,
  disabled: t`Disabled`,
  starting: t`Starting`,
  running: t`Running`,
  failed: t`Stopped on an error`,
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

  useEffect(() => {
    if (!plugins || !location.hash.startsWith("#plugin-")) return;
    const el = document.getElementById(location.hash.slice(1));
    el?.scrollIntoView({ behavior: "smooth", block: "start" });
  }, [plugins]);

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
      <section className="account-section">
        <h2>
          <Trans>Plugins</Trans>
          {spaceName && (
            <span className="muted">
              {" "}
              <Trans>in {spaceName}</Trans>
            </span>
          )}
        </h2>
        {serverAdmin ? (
          <p className="muted">
            <Trans>
              Plugins run inside apitorrent, each in its own sandbox. A plugin can do only what you approve: the hosts
              it may reach, what it may do with torrents, and the rest. An update that asks for more waits for your
              approval while the current version keeps running. Install files are <code>*.plugin.json</code>, made by{" "}
              <code>apitorrent-plugin-build</code>.
            </Trans>
          </p>
        ) : (
          <p className="muted">
            <Trans>
              A plugin marked <em>per space</em> runs separately in each space, with its own settings and data: you manage this space&apos;s settings here and can
              read its logs. A <em>shared</em> plugin runs once for the whole server; only a server admin installs, approves, enables or configures plugins.
            </Trans>
          </p>
        )}
      </section>
      {(unavailable || error || notice || plugins?.length === 0) && (
        // In the page's column, like everything else on it.
        <section className="account-section">
          {unavailable && <p className="banner-warn">{unavailable}</p>}
          {error && (
            <p className="error-text" role="alert">
              {error}
            </p>
          )}
          {notice && (
            <p className="plugin-notice" role="status">
              {notice}{" "}
              <button type="button" className="link" onClick={() => setNotice(null)}>
                <Trans>Dismiss</Trans>
              </button>
            </p>
          )}
          {plugins?.length === 0 && <p className="muted"><Trans>No plugins installed.</Trans></p>}
        </section>
      )}
      {plugins?.map((p) => (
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
      <strong>{m.name}</strong> <span className="muted">{m.version}</span>
      {m.author && <span className="muted"> <Trans>by {ph({ author: m.author })}</Trans></span>}
      {m.description && <p className="plugin-description">{m.description}</p>}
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
  const [confirmRemove, setConfirmRemove] = useState(false);
  const manifest = p.active ?? p.pending?.manifest;
  const perSpace = manifest?.spaceAware === true;
  // A space's admin manages a per-space plugin's instance here; a shared one is read-only.
  const mine = serverAdmin || perSpace;
  const hasSettings = Boolean(manifest?.settings) && mine;
  const toggle = (section: typeof open) => setOpen(open === section ? null : section);

  return (
    <section id={`plugin-${p.id}`} className="account-section plugin-card">
      <div className="plugin-head">
        <div className="plugin-title">
          {manifest ? <ManifestSummary m={manifest} /> : <strong>{p.id}</strong>}
        </div>
        <span className="plugin-badges">
          <span className="badge">
            {perSpace ? t`per space` : t`shared`}
          </span>
          <span className={`badge plugin-status plugin-status-${p.status}`}>{STATUS_TEXT[p.status]}</span>
        </span>
      </div>
      {!mine && <p className="muted"><Trans>Shared by every space; a server admin manages it.</Trans></p>}
      {p.error && (
        <p className="error-text">
          {p.error}
          {p.enabled && ` ${t`Enable it again to restart it.`}`}
        </p>
      )}
      {p.pending && serverAdmin && (
        <p className="banner-warn">
          {p.active ? t`Version ${{ version: p.pending.manifest.version }} is waiting for approval.` : t`Waiting for your approval.`}{" "}
          {p.pending.newCapabilities.length > 0 ? (
            <Trans>It asks to: {ph({ capabilities: p.pending.newCapabilities.join("; ") })}.</Trans>
          ) : (
            <Trans>It asks for nothing beyond what it has.</Trans>
          )}
        </p>
      )}
      <div className="actions start">
        {p.pending && serverAdmin && (
          <button type="button" className="primary" disabled={busy} onClick={onApprove}>
            <Trans>Review and approve…</Trans>
          </button>
        )}
        {p.active &&
          serverAdmin &&
          (p.enabled && p.status !== "failed" ? (
            <button type="button" disabled={busy} onClick={() => void change(() => pluginsApi.disable(p.id))}>
              <Trans>Disable</Trans>
            </button>
          ) : (
            <button type="button" disabled={busy} onClick={() => void change(() => pluginsApi.enable(p.id))}>
              {p.enabled ? t`Restart` : t`Enable`}
            </button>
          ))}
        {hasSettings && (
          <button type="button" aria-expanded={open === "settings"} onClick={() => toggle("settings")}>
            <Trans>Settings</Trans>
          </button>
        )}
        {mine && (
          <button type="button" aria-expanded={open === "logs"} onClick={() => toggle("logs")}>
            <Trans>Logs</Trans>
          </button>
        )}
        {p.active && (
          <button type="button" aria-expanded={open === "grants"} onClick={() => toggle("grants")}>
            <Trans>Permissions</Trans>
          </button>
        )}
        {!serverAdmin ? null : confirmRemove ? (
          <>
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
          </>
        ) : (
          <button type="button" className="link" onClick={() => setConfirmRemove(true)}>
            <Trans>Remove…</Trans>
          </button>
        )}
      </div>
      <p className="muted plugin-meta">
        <Trans>Installed</Trans> <When ms={p.installedAt} /> · <Trans>Changed</Trans> <When ms={p.updatedAt} />
      </p>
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
          {perSpace && spaceName && <p className="muted"><Trans>Settings for {spaceName}; other spaces have their own.</Trans></p>}
          <SettingsPanel id={p.id} testable={sendsTests(p)} running={p.status === "running"} />
        </>
      )}
      {open === "logs" && <LogsPanel id={p.id} />}
    </section>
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

  if (!loaded) return error ? <p className="error-text">{error}</p> : <p className="muted"><Trans>Loading…</Trans></p>;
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
          {error}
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
          {error && <p className="error-text">{error}</p>}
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
      {error && <p className="error-text">{error}</p>}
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
