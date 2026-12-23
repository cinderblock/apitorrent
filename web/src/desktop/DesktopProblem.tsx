// What the desktop window shows instead of the browser's sign-in and setup pages: the app
// signs in with the profile's credential, so those pages can't help here.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { authApi } from "../api/client";
import { AuthHeader } from "../auth/AuthHeader";
import type { AuthView } from "../auth/flow";
import { ServersPage } from "./ServersPage";
import { describe } from "./util";

const EXPLAIN: Record<Exclude<AuthView, "app" | "loading">, string> = {
  unreachable: t`apitorrent couldn't reach the server.`,
  login: t`The server didn't accept this connection's sign-in, or none is saved. Open Servers to edit this server and sign in.`,
  secondFactor:
    t`The server is asking for a password, which the desktop app doesn't use. Open Servers, edit this server, and sign in as a device.`,
  setup: t`The server has no accounts yet. Open Servers to register with its startup token, or first use a browser to open the setup link it printed.`,
};

export function DesktopProblem({ view, retry }: { view: AuthView; retry: () => void }) {
  const [detail, setDetail] = useState<string | null>(null);
  const [managing, setManaging] = useState(false);

  useEffect(() => {
    if (view !== "unreachable") return;
    // The status call failed; ask again to show why.
    authApi.status().then(
      () => setDetail(null),
      (e: unknown) => setDetail(describe(e)),
    );
  }, [view]);

  if (managing) {
    return <ServersPage onBack={() => setManaging(false)} backLabel={t`← Back`} />;
  }

  const text = view === "app" || view === "loading" ? "" : EXPLAIN[view];
  return (
    <div className="auth-page">
      <section className="auth-card">
        <AuthHeader />
        <p>{text}</p>
        {detail && <p className="error-text">{detail}</p>}
        <div className="actions">
          <button type="button" onClick={() => setManaging(true)}>
            <Trans>Manage servers</Trans>
          </button>
          <button type="button" className="primary" onClick={retry}>
            <Trans>Try again</Trans>
          </button>
        </div>
      </section>
    </div>
  );
}
