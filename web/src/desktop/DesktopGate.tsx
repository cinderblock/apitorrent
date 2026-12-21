// The desktop window's outer layer: choose a profile before anything else, wait while the
// app connects, then show the normal UI (with desktop notices on top).

import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";

import type { ConnectionStatus } from "../api/sync";
import { AuthHeader } from "../auth/AuthHeader";
import { IconServer } from "../components/Icons";
import { refreshDesktopTarget, useDesktopTarget } from "../windowTitle";
import { desktop, type DesktopState } from "./bridge";
import { DesktopNotices } from "./DesktopNotices";
import { addNotice } from "./notices";
import { ProfilesPanel } from "./ProfilesPanel";
import { describe } from "./util";
import "./desktop.css";

export function DesktopGate({ children }: { children: ReactNode }) {
  const [state, setState] = useState<DesktopState | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    desktop.state().then((s) => {
      // The app reports a damaged profiles file once; keep it visible past the gate.
      if (s.notice) addNotice(s.notice);
      setState(s);
    }, (e: unknown) => setError(describe(e)));
  }, []);
  useEffect(load, [load]);

  // At launch the app reconnects with the last profile in the background; wait for it.
  const connecting = state !== null && state.activeId !== null && state.connection === null && state.connectError === null;
  useEffect(() => {
    if (!connecting) return;
    const t = setTimeout(load, 250);
    return () => clearTimeout(t);
  }, [connecting, state, load]);

  if (error) {
    return (
      <div className="auth-page">
        <section className="auth-card">
          <AuthHeader />
          <p className="error-text">{error}</p>
        </section>
      </div>
    );
  }
  if (state === null || connecting) {
    const name = state?.profiles.find((p) => p.id === state.activeId)?.name;
    return (
      <div className="auth-page">
        <p className="muted">{name ? tr`Connecting to ${name}…` : tr`Loading…`}</p>
      </div>
    );
  }
  if (state.connection === null) {
    return (
      <div className="auth-page">
        <section className="auth-card profiles-card">
          <AuthHeader />
          <ProfilesPanel state={state} onChanged={load} />
        </section>
        <DesktopNotices />
      </div>
    );
  }
  return (
    <>
      {children}
      <DesktopNotices />
    </>
  );
}

/** The profile list in a dialog, for the toolbar (with the live connection's `status`) and
 * for connection problems. */
export function ProfilesDialog({ status, onClose }: { status?: ConnectionStatus; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [state, setState] = useState<DesktopState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    desktop.state().then(setState, (e: unknown) => setError(describe(e)));
  }, []);
  useEffect(() => {
    dialog.current?.showModal();
    load();
  }, [load]);
  return (
    <dialog ref={dialog} className="dialog wide" onClose={onClose} aria-labelledby="profiles-title">
      <h2 id="profiles-title"><Trans>Connections</Trans></h2>
      {error && <p className="error-text">{error}</p>}
      {state ? <ProfilesPanel state={state} status={status} onChanged={load} /> : <p className="muted"><Trans>Loading…</Trans></p>}
      <div className="actions">
        <button type="button" onClick={() => dialog.current?.close()}>
          <Trans>Close</Trans>
        </button>
      </div>
    </dialog>
  );
}

/** The toolbar's connection button: shows the connected server (with optional live dot) and opens Connections. */
export function DesktopMenu({ status, loadingLabel }: { status?: ConnectionStatus; loadingLabel?: string | null }) {
  const [open, setOpen] = useState(false);
  const target = useDesktopTarget();
  const label = target?.name ?? tr`Connections`;
  const statusText =
    status === "live" ? (loadingLabel ?? tr`Connected`) : status === "connecting" ? tr`Connecting…` : status === "reconnecting" ? tr`Reconnecting…` : null;
  const titleParts = [target?.detail ? `${label} (${target.detail})` : label, statusText, tr`Click to switch server`].filter(Boolean);
  return (
    <>
      <button
        type="button"
        className="server-button"
        title={titleParts.join(" — ")}
        aria-label={statusText ? tr`Server: ${label}, ${statusText}` : tr`Server: ${label}`}
        onClick={() => setOpen(true)}
      >
        {status ? <span className={`conn-dot conn-${status}`} aria-hidden="true" /> : <IconServer size={14} />}
        <span className="server-button-name">{label}</span>
      </button>
      {open && (
        <ProfilesDialog
          status={status}
          onClose={() => {
            setOpen(false);
            refreshDesktopTarget();
          }}
        />
      )}
    </>
  );
}
