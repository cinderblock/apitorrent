// The desktop window's outer layer: choose a server before anything else, wait while the
// app connects, then show the normal UI (with desktop notices on top).

import { t as tr } from "@lingui/core/macro";
import { useCallback, useEffect, useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import { AuthHeader } from "../auth/AuthHeader";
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
    desktop.state().then(
      (s) => {
        // The app reports a damaged profiles file once; keep it visible past the gate.
        if (s.notice) addNotice(s.notice);
        setState(s);
      },
      (e: unknown) => setError(describe(e)),
    );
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
          <p className="error-text">{said(error)}</p>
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
