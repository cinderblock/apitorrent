// What the link of a changed web UI address opens (`/keep-network#token=…`). That it opens at
// all shows the address works, so the page confirms the change by itself. Nobody needs to be
// signed in here: the token is the permission.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, api } from "../api/client";
import { AuthHeader } from "../auth/AuthHeader";
import { readSetupToken } from "../auth/flow";
import { navigate } from "../router";

export type Outcome = "asking" | "kept" | { problem: string };

/** What became of it, from the server's answer to a failed confirmation. */
export function outcomeOf(e: unknown): Outcome {
  if (e instanceof ApiRequestError && e.code === "trial_over") {
    return { problem: t`This link is no longer valid: the change was undone or replaced by another.` };
  }
  return { problem: e instanceof Error ? e.message : String(e) };
}

export function KeepNetworkPage() {
  const [token] = useState(() => readSetupToken(location.hash));
  const [outcome, setOutcome] = useState<Outcome>("asking");
  const asked = useRef(false);
  useEffect(() => {
    // Once, also when React runs effects twice in development.
    if (asked.current) return;
    asked.current = true;
    if (location.hash) history.replaceState(null, "", location.pathname);
    if (token === null) {
      setOutcome({ problem: t`This link is incomplete. Copy all of it from the settings page.` });
      return;
    }
    api.confirmWebNetwork(token).then(
      () => setOutcome("kept"),
      (e: unknown) => setOutcome(outcomeOf(e)),
    );
  }, [token]);
  return <KeepNetworkView outcome={outcome} />;
}

export function KeepNetworkView({ outcome }: { outcome: Outcome }) {
  return (
    <div className="auth-page">
      <section className="auth-card">
        <AuthHeader title={outcome === "kept" ? t`This address works` : outcome === "asking" ? t`Changing the web UI's address` : t`Couldn't confirm this address`} />
        <p role="status">
          {outcome === "asking" ? (
            <Trans>Confirming the change…</Trans>
          ) : outcome === "kept" ? (
            <Trans>The change is kept. Use this address from now on. You may need to sign in here.</Trans>
          ) : (
            <span className="error-text">{said(outcome.problem)}</span>
          )}
        </p>
        {outcome !== "asking" && (
          <div className="actions">
            <button type="button" className="primary" onClick={() => navigate("/", { replace: true })}>
              <Trans>Open apitorrent</Trans>
            </button>
          </div>
        )}
      </section>
    </div>
  );
}
