// Settings → Transfers → Saved sign-ins: the servers this space has credentials for. They are
// saved while adding a link, or here. What was saved is never shown.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { SavedLogin } from "../api/generated/SavedLogin";
import { describeError } from "../auth/flow";
import { LOGIN_KINDS, NO_SERVER_LOGIN, ServerLoginFields, serverLoginOf } from "../components/ServerLoginFields";
import { Empty, SettingCard } from "./controls";

const kindName = (saved: SavedLogin) => LOGIN_KINDS.find((k) => k.kind === saved.kind)?.label ?? saved.kind;

export function ServerLoginsCard() {
  // `null` until the server said. One from before saved sign-ins has no such page.
  const [saved, setSaved] = useState<SavedLogin[] | null>(null);
  const [adding, setAdding] = useState(false);
  const [server, setServer] = useState("");
  const [draft, setDraft] = useState(NO_SERVER_LOGIN);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    api.serverLogins().then(
      (all) => alive && setSaved(all),
      () => {},
    );
    return () => {
      alive = false;
    };
  }, []);
  if (saved === null) return null;

  const login = serverLoginOf(draft);
  async function act(f: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await f();
      setSaved(await api.serverLogins());
      return true;
    } catch (e) {
      setError(describeError(e));
      return false;
    } finally {
      setBusy(false);
    }
  }
  async function add() {
    if (!login) return;
    if (!(await act(() => api.saveServerLogin({ server: server.trim(), login })))) return;
    setAdding(false);
    setServer("");
    setDraft(NO_SERVER_LOGIN);
  }

  return (
    <SettingCard title={t`Saved credentials`} description={t`Used for downloads in this space from matching servers and sent nowhere else.`}>
      {saved.length === 0 && !adding && <Empty><Trans>None saved.</Trans></Empty>}
      {saved.length > 0 && (
        <ul className="s-list">
          {saved.map((s) => (
            <li key={s.server}>
              <span className="s-list-main">
                {s.server} <span className="muted">{kindName(s)}</span>
              </span>
              <button type="button" disabled={busy} aria-label={t`Remove the credentials for ${{ server: s.server }}`} onClick={() => void act(() => api.forgetServerLogin(s.server))}>
                <Trans>Remove</Trans>
              </button>
            </li>
          ))}
        </ul>
      )}
      {adding ? (
        <div className="s-list-edit s-login-form">
          <label className="field">
            <span><Trans>Server</Trans></span>
            <input value={server} disabled={busy} placeholder="https://files.example" autoCapitalize="off" autoComplete="off" spellCheck={false} onChange={(e) => setServer(e.target.value)} />
          </label>
          <ServerLoginFields draft={draft} onChange={setDraft} disabled={busy} />
          <div className="s-list-actions">
            <button type="button" className="primary" disabled={busy || login === null || server.trim() === ""} onClick={() => void add()}>
              <Trans>Save credentials</Trans>
            </button>
            <button type="button" disabled={busy} onClick={() => setAdding(false)}>
              <Trans>Cancel</Trans>
            </button>
          </div>
        </div>
      ) : (
        <div className="s-card-foot">
          <button type="button" onClick={() => setAdding(true)}>
            <Trans>Add credentials…</Trans>
          </button>
        </div>
      )}
      {error && <p className="error-text" role="alert">{said(error)}</p>}
    </SettingCard>
  );
}
