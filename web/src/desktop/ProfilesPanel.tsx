// The saved servers while none is chosen (DesktopGate): connect, edit, remove, add. Connecting
// reloads the window, so the whole UI starts fresh. With one chosen, it's ServersPage.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import { said } from "../i18n/said";
import { IconComputer, IconServer } from "../components/Icons";
import { desktop, type DesktopState, type ProfileView } from "./bridge";
import { newLocal, newRemote, ProfileEditor } from "./ProfileEditor";
import { serverActivity, serverTone } from "./serverSwitcherModel";
import { describe } from "./util";
import "../spaces/spaces.css";
import "../spaces/spaceSwitcher.css";

export function ProfilesPanel({ state, onChanged }: { state: DesktopState; onChanged: () => void }) {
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
        connected={false}
        autoConnect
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

  const connectingNew = busy !== null && !state.profiles.some((p) => p.id === busy);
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
            const activity = serverActivity(p, false);
            return (
              <li key={p.id}>
                <div className="profile-main entity-head-main">
                  <span className={`space-avatar space-tone-${serverTone(p)}`} aria-hidden="true">
                    {p.mode === "local" ? <IconComputer size={15} /> : <IconServer size={15} />}
                    {activity !== "idle" && <span className={`space-activity-dot space-activity-${activity}`} />}
                  </span>
                  <div className="entity-head-body">
                    <strong dir="auto">{p.name}</strong>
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
                  </div>
                </div>
                <div className="profile-actions">
                  <button type="button" className="primary" disabled={busy !== null} onClick={() => void act(p.id, () => desktop.activate(p.id), true)}>
                    {busy === p.id ? t`Connecting…` : t`Connect`}
                  </button>
                  <button type="button" disabled={busy !== null} onClick={() => setEditing(p)}>
                    <Trans>Edit</Trans>
                  </button>
                  {confirmRemove === p.id ? (
                    <button type="button" className="danger" onClick={() => void act(p.id, () => desktop.deleteProfile(p.id), false)}>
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
      {error && <p className="error-text">{said(error)}</p>}
      {!connectingNew && (
        <div className="actions actions-start">
          <button type="button" className={state.profiles.length === 0 ? "primary" : undefined} onClick={() => setEditing(newRemote())}>
            <Trans>Add a server</Trans>
          </button>
          <button type="button" onClick={() => setEditing(newLocal())}>
            <Trans>Run on this computer</Trans>
          </button>
        </div>
      )}
    </div>
  );
}
