import { Trans, useLingui } from "@lingui/react/macro";
import { useState, type FormEvent } from "react";

import { authApi } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import { AuthHeader } from "./AuthHeader";
import { describeError } from "./flow";
import { passkeysSupported, signWithPasskey } from "./webauthn";

interface Props {
  status: AuthStatus;
  onSignedIn: (status: AuthStatus) => void;
}

/** Plain HTTP across the network: say so, every time. */
export function InsecureBanner({ status }: { status: AuthStatus }) {
  if (!status.insecureTransport) return null;
  return (
    <p className="banner-warn" role="alert">
      <Trans>
        This connection isn't encrypted. Anyone on the network can read what you send, including your
        password. Put apitorrent behind a reverse proxy with HTTPS.
      </Trans>
    </p>
  );
}

/** Where passkeys work, when they don't work here. */
export function PasskeyHint({ status }: { status: AuthStatus }) {
  if (status.passkeysAvailable && passkeysSupported()) return null;
  const url = status.passkeyHint;
  if (!passkeysSupported()) {
    return (
      <p className="auth-note">
        <Trans>This browser doesn't support passkeys.</Trans>
      </p>
    );
  }
  return (
    <p className="auth-note">
      {url ? (
        <Trans>
          Passkeys don't work at this address. Open <a href={url}>{url}</a> instead.
        </Trans>
      ) : (
        <Trans>Passkeys don't work at this address.</Trans>
      )}
    </p>
  );
}

export function LoginPage({ status, onSignedIn }: Props) {
  const { t } = useLingui();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const secondFactor = status.secondFactorRequired;
  const canPasskey = status.passkeysAvailable && passkeysSupported();

  async function run(action: () => Promise<AuthStatus>) {
    setBusy(true);
    setError(null);
    try {
      onSignedIn(await action());
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  function withPasskey() {
    void run(async () => {
      const start = await authApi.loginStart();
      const credential = await signWithPasskey(start.options);
      return authApi.loginFinish(start.ceremonyId, credential);
    });
  }

  function withPassword(e: FormEvent) {
    e.preventDefault();
    void run(() => authApi.loginPassword(secondFactor ? null : username, password));
  }

  function cancelSecondFactor() {
    void run(async () => {
      await authApi.logout();
      return authApi.status();
    });
  }

  if (secondFactor) {
    return (
      <div className="auth-page">
        <form className="auth-card" onSubmit={withPassword}>
          <AuthHeader
            title={t`Enter your password`}
            lead={t`Your passkey worked. This server also asks for your password.`}
          />
          <InsecureBanner status={status} />
          <label className="field">
            <span>
              <Trans>Password</Trans>
            </span>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              autoComplete="current-password"
              autoFocus
              required
            />
          </label>
          <button type="submit" className="primary auth-submit" disabled={busy || !password}>
            <Trans>Sign in</Trans>
          </button>
          <button type="button" className="link auth-secondary" onClick={cancelSecondFactor} disabled={busy}>
            <Trans>Cancel and sign out</Trans>
          </button>
          {error && (
            <p className="auth-error" role="alert">
              {error}
            </p>
          )}
        </form>
      </div>
    );
  }

  return (
    <div className="auth-page">
      <section className="auth-card">
        <AuthHeader title={t`Sign in`} />
        <InsecureBanner status={status} />
        {canPasskey ? (
          <button type="button" className="primary auth-submit" onClick={withPasskey} disabled={busy}>
            {busy ? t`Waiting for your passkey…` : t`Sign in with a passkey`}
          </button>
        ) : (
          <PasskeyHint status={status} />
        )}
        {status.passwordMode === "fallback" && (
          <form onSubmit={withPassword}>
            <fieldset className="auth-alt">
              <legend>{canPasskey ? t`or use your password` : t`Sign in with your password`}</legend>
              <label className="field">
                <span>
                  <Trans>Username</Trans>
                </span>
                <input
                  value={username}
                  onChange={(e) => setUsername(e.target.value)}
                  autoComplete="username"
                  autoCapitalize="none"
                  spellCheck={false}
                  required
                />
              </label>
              <label className="field">
                <span>
                  <Trans>Password</Trans>
                </span>
                <input
                  type="password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  autoComplete="current-password"
                  required
                />
              </label>
              <button
                type="submit"
                className={canPasskey ? "auth-submit" : "primary auth-submit"}
                disabled={busy || !username || !password}
              >
                <Trans>Sign in with password</Trans>
              </button>
            </fieldset>
          </form>
        )}
        {error && (
          <p className="auth-error" role="alert">
            {error}
          </p>
        )}
      </section>
    </div>
  );
}
