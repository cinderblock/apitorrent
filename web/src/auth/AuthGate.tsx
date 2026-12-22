import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { App } from "../App";
import { TorrentWindow } from "../components/TorrentWindow";
import { authApi, onAuthLost } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import { BackgroundWork } from "../components/Jobs";
import { isDesktop } from "../desktop/bridge";
import { DesktopProblem } from "../desktop/DesktopProblem";
import { ServersPage } from "../desktop/ServersPage";
import { navigate, usePath } from "../router";
import { torrentIdOf } from "../state/details";
import { PluginsPage } from "../plugins/PluginsPage";
import { RulesPage } from "../rules/RulesPage";
import { KeepNetworkPage } from "../settings/KeepNetworkPage";
import { SettingsPage } from "../settings/SettingsPage";
import { SpacesPage } from "../spaces/SpacesPage";
import { UsersPage } from "../users/UsersPage";
import { AccountPage } from "./AccountPage";
import { AuthHeader } from "./AuthHeader";
import { EnrollPage } from "./EnrollPage";
import { viewFor } from "./flow";
import { LoginPage } from "./LoginPage";
import { SetupPage } from "./SetupPage";

/** Shows setup, sign-in, or the app, depending on the auth status. */
export function AuthGate() {
  // null while loading, undefined if the daemon couldn't be reached.
  const [status, setStatus] = useState<AuthStatus | null | undefined>(null);
  const path = usePath();

  const refresh = useCallback(async () => {
    try {
      setStatus(await authApi.status());
    } catch {
      setStatus(undefined);
    }
  }, []);

  useEffect(() => {
    void refresh();
    return onAuthLost(() => void refresh());
  }, [refresh]);

  const view = viewFor(status);
  useEffect(() => {
    if (view === "app" && path === "/setup") navigate("/", { replace: true });
  }, [view, path]);

  // Opened where nobody has signed in yet, to confirm that the address works.
  if (path === "/keep-network") return <KeepNetworkPage />;
  if (view === "loading") {
    return (
      <div className="auth-page">
        <p className="muted">
          <Trans>Loading…</Trans>
        </p>
      </div>
    );
  }
  if (isDesktop() && view !== "app") return <DesktopProblem view={view} retry={() => void refresh()} />;
  if (view === "unreachable" || !status) {
    return (
      <div className="auth-page">
        <section className="auth-card">
          <AuthHeader />
          <p>
            <Trans>Can't reach the apitorrent daemon.</Trans>
          </p>
          <div className="actions">
            <button type="button" className="primary" onClick={() => void refresh()}>
              <Trans>Try again</Trans>
            </button>
          </div>
        </section>
      </div>
    );
  }
  if (view === "setup") return <SetupPage status={status} onSignedIn={setStatus} />;
  // An invitation or recovery link, signed in or not.
  if (path === "/enroll" && !status.authDisabled) return <EnrollPage status={status} onSignedIn={setStatus} />;
  if (view === "login" || view === "secondFactor") return <LoginPage status={status} onSignedIn={setStatus} />;
  // `/pair` is the Account page with a device's code to approve (from the desktop app).
  return (
    <>
      <SignedIn path={path} status={status} setStatus={setStatus} refresh={refresh} />
      <BackgroundWork />
    </>
  );
}

/** The page for `path`, once signed in. */
function SignedIn({ path, status, setStatus, refresh }: { path: string; status: AuthStatus; setStatus: (s: AuthStatus) => void; refresh: () => Promise<void> }) {
  if (path === "/account" || path === "/pair") return <AccountPage status={status} onStatus={setStatus} refresh={refresh} />;
  if (path === "/plugins") return <PluginsPage status={status} onStatus={setStatus} />;
  if (path === "/rules") return <RulesPage status={status} />;
  if (path === "/settings" || path.startsWith("/settings/")) return <SettingsPage status={status} />;
  if (path === "/servers" && isDesktop()) return <ServersPage />;
  if (path === "/spaces") return <SpacesPage status={status} onStatus={setStatus} />;
  if (path === "/users") return <UsersPage status={status} onStatus={setStatus} />;
  const torrent = torrentIdOf(path);
  if (torrent !== null) return <TorrentWindow key={torrent} id={torrent} status={status} />;
  return <App status={status} />;
}
