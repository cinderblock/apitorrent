// Settings → Transfers → Usenet servers: the accounts that posts are downloaded with. Each is
// saved on its own, not with the page's Save bar. A password is never shown again.

import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { NewsServer } from "../api/generated/NewsServer";
import type { SaveNewsServer } from "../api/generated/SaveNewsServer";
import { describeError } from "../auth/flow";
import { AmountInput, Empty, SettingCard, ToggleRow } from "./controls";
import { NEW_NEWS_SERVER, needsPassword, newsServerDraft, withTls, type NewsServerDraft } from "./newsServers";

/** How often to look whether a server has a problem, while the card is open. */
const STATUS_MS = 10_000;

const address = (s: NewsServer) => `${s.host.includes(":") ? `[${s.host}]` : s.host}:${s.port}`;

export function NewsServersCard() {
  // `null` until the server said. One from before Usenet has no such page.
  const [servers, setServers] = useState<NewsServer[] | null>(null);
  /** The one being edited, `"new"` for one being added. */
  const [editing, setEditing] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    const load = () =>
      void api.newsServers().then(
        (all) => alive && setServers(all),
        () => {},
      );
    load();
    const timer = setInterval(load, STATUS_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, []);
  if (servers === null) return null;

  async function act(f: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await f();
      setServers(await api.newsServers());
      setEditing(null);
      setRemoving(null);
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <NewsServersView
      servers={servers}
      editing={editing}
      removing={removing}
      busy={busy}
      error={error}
      onEdit={(id) => {
        setError(null);
        setRemoving(null);
        setEditing(id);
      }}
      onRemoving={setRemoving}
      onRemove={(id) => void act(() => api.removeNewsServer(id))}
      onSave={(id, server) => void act(() => (id === null ? api.addNewsServer(server) : api.saveNewsServer(id, server)))}
    />
  );
}

/** The card itself, from what the server said. */
export function NewsServersView({
  servers,
  editing,
  removing,
  busy,
  error,
  onEdit,
  onRemoving,
  onRemove,
  onSave,
}: {
  servers: readonly NewsServer[];
  editing: string | null;
  removing: string | null;
  busy: boolean;
  error: string | null;
  onEdit: (id: string | null) => void;
  onRemoving: (id: string | null) => void;
  onRemove: (id: string) => void;
  /** `null` adds one. */
  onSave: (id: string | null, server: SaveNewsServer) => void;
}) {
  const editor = (server: NewsServer | null) => (
    <Editor key={server?.id ?? "new"} server={server} busy={busy} error={error} onSave={(s) => onSave(server?.id ?? null, s)} onCancel={() => onEdit(null)} />
  );
  return (
    <SettingCard title={t`Usenet servers`} description={t`NZB files list what to download from these servers. Your Usenet provider gives you the server address, username, and password.`}>
      {servers.length === 0 && editing !== "new" && <Empty><Trans>None yet. Add one to download from Usenet.</Trans></Empty>}
      {servers.length > 0 && (
        <ul className="s-list">
          {servers.map((s) => (
            <li key={s.id}>
              {editing === s.id ? (
                editor(s)
              ) : (
                <>
                  <span className="s-list-main">
                    <span>{address(s)}</span>
                    <span className="muted">
                      {[
                        plural({ count: s.connections }, { one: "# connection", other: "# connections" }),
                        ...(s.tls ? [] : [t`not encrypted`]),
                        ...(s.priority > 0 ? [t`backup`] : []),
                        ...(s.enabled ? [] : [t`off`]),
                      ].join(" · ")}
                    </span>
                    {s.enabled && s.problem && <span className="error-text">{said(s.problem)}</span>}
                  </span>
                  <span className="s-list-actions">
                    {removing === s.id ? (
                      <>
                        <button type="button" className="danger" disabled={busy} onClick={() => onRemove(s.id)}>
                          <Trans>Remove server</Trans>
                        </button>
                        <button type="button" disabled={busy} onClick={() => onRemoving(null)}>
                          <Trans>Cancel</Trans>
                        </button>
                      </>
                    ) : (
                      <>
                        <button type="button" disabled={busy} aria-label={t`Edit ${{ server: s.host }}`} onClick={() => onEdit(s.id)}>
                          <Trans>Edit</Trans>
                        </button>
                        <button type="button" disabled={busy} aria-label={t`Remove ${{ server: s.host }}`} onClick={() => onRemoving(s.id)}>
                          <Trans>Remove</Trans>
                        </button>
                      </>
                    )}
                  </span>
                </>
              )}
            </li>
          ))}
        </ul>
      )}
      {editing === "new" ? (
        <div className="s-news-new">{editor(null)}</div>
      ) : (
        <div className="s-card-foot">
          <button type="button" disabled={busy} onClick={() => onEdit("new")}>
            <Trans>Add server…</Trans>
          </button>
        </div>
      )}
      {error && editing === null && <p className="error-text" role="alert">{said(error)}</p>}
    </SettingCard>
  );
}

function Editor({
  server,
  busy,
  error,
  onSave,
  onCancel,
}: {
  server: NewsServer | null;
  busy: boolean;
  error: string | null;
  onSave: (server: SaveNewsServer) => void;
  onCancel: () => void;
}) {
  const [draft, setDraft] = useState<NewsServerDraft>(() => (server ? newsServerDraft(server) : NEW_NEWS_SERVER));
  const [testing, setTesting] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);
  const set = (patch: Partial<NewsServerDraft>) => {
    setDraft((d) => ({ ...d, ...patch }));
    setResult(null);
  };
  const again = server !== null && needsPassword(server, draft);
  const ready = draft.host.trim() !== "" && draft.port > 0 && draft.connections > 0 && !(again && draft.password === "");
  const request = (): SaveNewsServer => {
    const { password, ...rest } = draft;
    const username = draft.username.trim();
    // Left empty, the server keeps the one it has. Without a username there is none to keep.
    const change = password !== "" || username === "" ? { password: username === "" ? "" : password } : {};
    return { ...rest, host: draft.host.trim(), username, ...change };
  };
  async function test() {
    setTesting(true);
    setResult(null);
    try {
      const { problem } = await api.testNewsServer({ ...(server ? { id: server.id } : {}), server: request() });
      setResult(problem === null ? { ok: true, text: t`Connection succeeded.` } : { ok: false, text: problem });
    } catch (e) {
      setResult({ ok: false, text: describeError(e) ?? "" });
    } finally {
      setTesting(false);
    }
  }
  const p = `s-news-${server?.id ?? "new"}`;
  return (
    <div className="s-news-edit">
      <div className="s-login-form s-list-edit">
        <div className="field-row">
          <label className="field grow">
            <span><Trans>Server address</Trans></span>
            <input value={draft.host} disabled={busy} placeholder="news.example.com" autoCapitalize="off" autoComplete="off" spellCheck={false} onChange={(e) => set({ host: e.target.value })} />
          </label>
          <label className="field" htmlFor={`${p}-port`}>
            <span><Trans>Port</Trans></span>
            <AmountInput id={`${p}-port`} value={draft.port} max={65535} onChange={(port) => set({ port })} />
          </label>
          <label className="field" htmlFor={`${p}-connections`}>
            <span><Trans>Connections</Trans></span>
            <AmountInput id={`${p}-connections`} value={draft.connections} max={200} onChange={(connections) => set({ connections })} />
          </label>
        </div>
        <div className="field-row">
          <label className="field grow">
            <span><Trans>Username</Trans></span>
            <input value={draft.username} disabled={busy} autoCapitalize="off" autoComplete="off" spellCheck={false} onChange={(e) => set({ username: e.target.value })} />
          </label>
          <label className="field grow">
            <span><Trans>Password</Trans></span>
            <input
              type="password"
              value={draft.password}
              disabled={busy}
              autoComplete="off"
              placeholder={server?.passwordSet && !again ? t`Saved` : ""}
              onChange={(e) => set({ password: e.target.value })}
            />
          </label>
        </div>
        {again && <p className="hint"><Trans>Enter the password again. The saved password can't be reused after changing the address, port, or encryption.</Trans></p>}
      </div>
      <ToggleRow
        label={t`Encrypted connection`}
        description={draft.tls ? t`Uses TLS and checks the server's certificate.` : t`Others on the network can read your password and what you download.`}
        checked={draft.tls}
        disabled={busy}
        onChange={(tls) => set(withTls(draft, tls))}
      />
      <ToggleRow
        label={t`Backup server`}
        description={t`Only used for parts other servers don't have. Good for an account with a data limit.`}
        checked={draft.priority > 0}
        disabled={busy}
        onChange={(backup) => set({ priority: backup ? 1 : 0 })}
      />
      <ToggleRow label={t`Use this server`} checked={draft.enabled} disabled={busy} onChange={(enabled) => set({ enabled })} />
      <div className="s-login-form s-list-actions">
        <button type="button" className="primary" disabled={busy || testing || !ready} onClick={() => onSave(request())}>
          {server ? <Trans>Save</Trans> : <Trans>Add server</Trans>}
        </button>
        <button type="button" disabled={busy || testing || !ready} onClick={() => void test()}>
          {testing ? <Trans>Testing…</Trans> : <Trans>Test connection</Trans>}
        </button>
        <button type="button" disabled={busy} onClick={onCancel}>
          <Trans>Cancel</Trans>
        </button>
        {result && <span className={result.ok ? "ok-text" : "error-text"} role="status">{said(result.text)}</span>}
        {error && <span className="error-text" role="alert">{said(error)}</span>}
      </div>
    </div>
  );
}
