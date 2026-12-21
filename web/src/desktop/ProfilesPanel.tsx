// The list of saved profiles: connect, edit, remove, add. Switching profiles reloads the
// window, so the whole UI starts fresh against the new connection.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import type { ConnectionStatus } from "../api/sync";
import { desktop, type DesktopState, type ProfileView } from "./bridge";
import { newLocal, newRemote, ProfileEditor } from "./ProfileEditor";
import { describe } from "./util";

/** `status` is the live connection's, where the page has one. */
export function ProfilesPanel({ state, status, onChanged }: { state: DesktopState; status?: ConnectionStatus; onChanged: () => void }) {
  const [editing, setEditing] = useState<ProfileView | null>(null);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function act(id: string, action: () => Promise<unknown>, reload: boolean, refreshOnError = false) {
    setBusy(id);
    setError(null);
    try {
      await action();
      if (reload) location.reload();
      else onChanged();
    } catch (err) {
      setError(describe(err));
      if (refreshOnError) onChanged();
    } finally {
      setBusy(null);
    }
  }

  if (editing) {
    return (
      <ProfileEditor
        initial={editing}
        connected={state.connection?.profileId === editing.id}
        autoConnect={state.connection === null}
        onCancel={() => setEditing(null)}
        onSaved={(saved, shouldConnect) => {
          setEditing(null);
          // A saved active profile reconnects; reload so the UI uses the new connection.
          if (saved.id === state.activeId) location.reload();
          else if (shouldConnect) void act(saved.id, () => desktop.activate(saved.id), true, true);
          else onChanged();
        }}
      />
    );
  }

  const conn = state.connection;
  const connectingNew = busy !== null && busy !== "" && !state.profiles.some((p) => p.id === busy);
  return (
    <div className="profiles">
      {state.connectError && <p className="error-text"><Trans>Couldn't connect: {ph({ connectError: state.connectError })}</Trans></p>}
      {connectingNew ? (
        <p className="muted"><Trans>Connecting…</Trans></p>
      ) : state.profiles.length === 0 ? (
        <p className="muted">
          <Trans>Connect to an apitorrent server (a seedbox or NAS running the daemon), or run apitorrent right here.</Trans>
        </p>
      ) : (
        <ul className="profile-list">
          {state.profiles.map((p) => {
            const active = conn?.profileId === p.id;
            return (
              <li key={p.id} className={active ? "active" : ""}>
                <div className="profile-main">
                  <strong>{p.name}</strong> {active && <ActiveChip status={status} />}
                  <div className="muted">
                    {p.mode === "remote" ? (
                      <>
                        <code>{p.baseUrl}</code>
                        {!p.hasToken && <span className="error-text"> <Trans>· not signed in</Trans></span>}
                        {p.trust.kind === "pinned" && ` · ${t`pinned key`}`}
                        {p.trust.kind === "privateCa" && ` · ${t`private CA`}`}
                      </>
                    ) : (
                      <><Trans>Runs on this computer</Trans>{p.lan && <> <Trans>· also serves {ph({ listen: p.lan.listen })}</Trans></>}</>
                    )}
                  </div>
                  {active && conn?.lan && <LanInfo lan={conn.lan} />}
                </div>
                <div className="profile-actions">
                  {!active && (
                    <button type="button" className="primary" disabled={busy !== null} onClick={() => void act(p.id, () => desktop.activate(p.id), true)}>
                      {busy === p.id ? t`Connecting…` : t`Connect`}
                    </button>
                  )}
                  <button type="button" disabled={busy !== null} onClick={() => setEditing(p)}>
                    <Trans>Edit</Trans>
                  </button>
                  {confirmRemove === p.id ? (
                    <button type="button" className="danger" onClick={() => void act(p.id, () => desktop.deleteProfile(p.id), active)}>
                      <Trans>Remove {ph({ name: p.name })}?</Trans>
                    </button>
                  ) : (
                    <button type="button" disabled={busy !== null} onClick={() => setConfirmRemove(p.id)}>
                      <Trans>Remove</Trans>
                    </button>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {error && <p className="error-text">{error}</p>}
      {!connectingNew && (
        <div className="actions actions-start">
          <button type="button" className={state.profiles.length === 0 ? "primary" : undefined} onClick={() => setEditing(newRemote())}>
            <Trans>Add a server</Trans>
          </button>
          <button type="button" onClick={() => setEditing(newLocal())}>
            <Trans>Run on this computer</Trans>
          </button>
          {conn && (
            <button type="button" onClick={() => void act("", () => desktop.disconnect(), true)}>
              <Trans>Disconnect</Trans>
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/** How the chosen server is doing. Choosing one contacts nothing, so only a live connection
 * may say "Connected"; without one to ask, the highlight alone marks the server. */
function ActiveChip({ status }: { status?: ConnectionStatus }) {
  if (!status) return null;
  if (status === "live") return <span className="chip chip-held"><Trans>Connected</Trans></span>;
  return <span className="chip">{status === "connecting" ? <Trans>Connecting…</Trans> : <Trans>Reconnecting…</Trans>}</span>;
}

function LanInfo({ lan }: { lan: NonNullable<DesktopState["connection"]>["lan"] & object }) {
  return (
    <div className="lan-info">
      {lan.error ? (
        <p className="error-text"><Trans>Network access failed: {ph({ error: lan.error })}</Trans></p>
      ) : (
        <p className="muted">
          <Trans>Serving the web UI on {ph({ address: `${lan.pairingCode ? "https" : "http"}://${lan.listen}` })}.</Trans>
        </p>
      )}
      {lan.pairingCode && (
        <p>
          <Trans>Server key code for other apps: <code className="key">{ph({ pairingCode: lan.pairingCode })}</code></Trans>
        </p>
      )}
      {lan.setupLink && (
        <p>
          <Trans>
            No one can sign in from the network yet. Open this one-time link in a browser to create the first account:{" "}
            <code className="token-box">{ph({ setupLink: lan.setupLink })}</code></Trans>{" "}
          <button type="button" className="link" onClick={() => void navigator.clipboard.writeText(lan.setupLink!)}>
            <Trans>Copy</Trans>
          </button>
        </p>
      )}
    </div>
  );
}
