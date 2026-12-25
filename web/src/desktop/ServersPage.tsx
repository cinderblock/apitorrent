// The Servers page (/servers) in the desktop app. Mirrors SpacesPage: a full-page list of
// saved servers with inline add/edit forms and actions, replacing the old Connections modal.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState } from "react";

import { said } from "../i18n/said";
import { CopyableValue } from "../components/CopyableValue";
import { IconComputer, IconServer } from "../components/Icons";
import { navigate } from "../router";
import { refreshDesktopTarget, useWindowTitle } from "../windowTitle";
import { desktop, type DesktopState, type ProfileView } from "./bridge";
import { newLocal, newRemote, ProfileEditor } from "./ProfileEditor";
import { serverActivity, serverHost, serverMetaParts, serverTone } from "./serverSwitcherModel";
import { describe } from "./util";
import "../spaces/spaces.css";
import "../spaces/spaceSwitcher.css";
import "./desktop.css";

interface PageProps {
  /** Override the toolbar back action (used when opened inline from DesktopProblem). */
  onBack?: () => void;
  /** Label for the toolbar back link. */
  backLabel?: string;
}

export function ServersPage({ onBack = () => navigate("/"), backLabel = t`← Torrents` }: PageProps = {}) {
  useWindowTitle(t`Servers`);
  const [state, setState] = useState<DesktopState | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    desktop.state().then(
      (s) => {
        setState(s);
        refreshDesktopTarget();
      },
      (e: unknown) => setError(describe(e)),
    );
  }, []);

  useEffect(load, [load]);

  return (
    <ServersPageView
      state={state}
      loadError={error}
      onChanged={load}
      onBack={onBack}
      backLabel={backLabel}
    />
  );
}

interface ViewProps {
  state: DesktopState | null;
  loadError?: string | null;
  onChanged: () => void;
  onBack: () => void;
  backLabel: string;
  /** Test hook: open the inline editor on initial mount. */
  initialEditing?: ProfileView | null;
}

export function ServersPageView({
  state,
  loadError = null,
  onChanged,
  onBack,
  backLabel,
  initialEditing = null,
}: ViewProps) {
  const [editing, setEditing] = useState<ProfileView | null>(initialEditing);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const pageRef = useRef<HTMLDivElement>(null);

  function openEditor(profile: ProfileView) {
    setEditing(profile);
    pageRef.current?.scrollTo({ top: 0, behavior: "smooth" });
  }

  async function act(
    id: string,
    action: () => Promise<unknown>,
    after: "none" | "reload" | "home",
    refreshOnError = false,
  ) {
    setBusy(id);
    setError(null);
    try {
      await action();
      if (after === "home") location.assign("/");
      else if (after === "reload") location.reload();
      else onChanged();
    } catch (err) {
      setError(describe(err));
      if (refreshOnError) onChanged();
    } finally {
      setBusy(null);
    }
  }

  const conn = state?.connection ?? null;
  const profiles = state?.profiles ?? [];
  const alertText = error ?? loadError ?? state?.connectError ?? null;

  return (
    <div className="account servers-page" ref={pageRef}>
      <header className="toolbar account-toolbar">
        <button type="button" className="link" onClick={onBack}>
          {backLabel}
        </button>
        <span className="spacer" />
        <button type="button" disabled={busy !== null} onClick={() => openEditor(newLocal())}>
          <Trans>Run on this computer</Trans>
        </button>
        <button type="button" className="primary" disabled={busy !== null} onClick={() => openEditor(newRemote())}>
          <Trans>Add server…</Trans>
        </button>
      </header>

      <section className="account-section">
        <h2><Trans>Servers</Trans></h2>
        <p className="muted">
          <Trans>
            Connect to an apitorrent server, such as one on a seedbox or NAS, or run apitorrent on this computer. Switching
            servers reloads the window.
          </Trans>
        </p>
      </section>

      {alertText && (
        <p className="error-text" role="alert">
          {said(alertText)}
        </p>
      )}

      {editing && (
        <section className="account-section server-editor">
          <ProfileEditor
            key={editing.id || editing.mode}
            initial={editing}
            connected={conn?.profileId === editing.id}
            autoConnect={conn === null}
            onCancel={() => setEditing(null)}
            onSaved={(saved, shouldConnect) => {
              setEditing(null);
              if (saved.id === state?.activeId) location.reload();
              else if (shouldConnect) void act(saved.id, () => desktop.activate(saved.id), "home", true);
              else onChanged();
            }}
          />
        </section>
      )}

      {state === null && !loadError && (
        <section className="account-section">
          <p className="muted"><Trans>Loading…</Trans></p>
        </section>
      )}

      {state !== null && profiles.length === 0 && !editing && (
        <section className="account-section server-card">
          <p className="muted">
            <Trans>No servers saved yet. To get started, add a server, or run apitorrent on this computer.</Trans>
          </p>
        </section>
      )}

      {profiles.map((p) => {
        const active = conn?.profileId === p.id;
        const tone = serverTone(p);
        const activity = serverActivity(p, active);
        const host = serverHost(p);
        const meta = serverMetaParts(p);

        return (
          <section key={p.id} className={`account-section server-card ${active ? "server-card-active" : ""}`}>
            <div className="space-head">
              <div className="entity-head-main">
                <span className={`space-avatar space-tone-${tone}`} aria-hidden="true">
                  {p.mode === "local" ? <IconComputer size={15} /> : <IconServer size={15} />}
                  {activity !== "idle" && <span className={`space-activity-dot space-activity-${activity}`} />}
                </span>
                <div className="entity-head-body">
                  <div className="entity-title-row">
                    <strong dir="auto">{p.name}</strong>
                    {host ? (
                      <code className="muted">{host}</code>
                    ) : (
                      <span className="badge"><Trans>Local</Trans></span>
                    )}
                    {active && <span className="badge badge-current"><Trans>Current</Trans></span>}
                  </div>
                  <p className="muted entity-meta">
                    {p.mode === "remote" ? (
                      <>
                        <CopyableValue value={p.baseUrl} what={t`server URL`} />
                        {!p.hasToken && <span className="error-text"> · <Trans>Not signed in</Trans></span>}
                        {meta.length > 0 && ` · ${meta.join(" · ")}`}
                      </>
                    ) : (
                      meta.join(" · ")
                    )}
                  </p>
                  {active && conn?.lan && <LanInfo lan={conn.lan} />}
                </div>
              </div>

              <div className="actions">
                {!active ? (
                  <button
                    type="button"
                    className="primary"
                    disabled={busy !== null}
                    onClick={() => void act(p.id, () => desktop.activate(p.id), "home")}
                  >
                    {busy === p.id ? t`Connecting…` : t`Connect`}
                  </button>
                ) : (
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => void act("", () => desktop.disconnect(), "home")}
                  >
                    <Trans>Disconnect</Trans>
                  </button>
                )}
                <button type="button" disabled={busy !== null} onClick={() => openEditor(p)}>
                  <Trans>Edit…</Trans>
                </button>
                <RemoveButton
                  name={p.name}
                  busy={busy !== null}
                  onRemove={() => void act(p.id, () => desktop.deleteProfile(p.id), active ? "home" : "none")}
                />
              </div>
            </div>
          </section>
        );
      })}
    </div>
  );
}

function RemoveButton({ name, busy, onRemove }: { name: string; busy: boolean; onRemove: () => void }) {
  const [confirm, setConfirm] = useState(false);
  if (!confirm) {
    return (
      <button type="button" disabled={busy} onClick={() => setConfirm(true)}>
        <Trans>Remove…</Trans>
      </button>
    );
  }
  return (
    <>
      <button type="button" className="danger" disabled={busy} onClick={onRemove}>
        <Trans>Remove {name}</Trans>
      </button>
      <button type="button" onClick={() => setConfirm(false)}>
        <Trans>Keep</Trans>
      </button>
    </>
  );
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
