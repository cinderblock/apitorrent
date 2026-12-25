import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState, type FormEvent } from "react";

import { said } from "../i18n/said";
import { authApi } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import { describeError } from "./flow";
import { passkeysSupported, signWithPasskey } from "./webauthn";

interface Props {
  status: AuthStatus;
  onDone: (status: AuthStatus) => void;
  onCancel: () => void;
  /** Why a fresh sign-in is needed; credential changes by default. */
  reason?: string;
}

/** "Confirm it's you": a fresh sign-in before credential changes. */
export function ReauthDialog({ status, onDone, onCancel, reason }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  const canPasskey = status.passkeysAvailable && passkeysSupported();
  const canPassword = status.passwordMode === "fallback" && status.user?.hasPassword === true;

  async function run(action: () => Promise<AuthStatus>) {
    setBusy(true);
    setError(null);
    try {
      onDone(await action());
    } catch (e) {
      setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  function withPasskey() {
    void run(async () => {
      const start = await authApi.reauthStart();
      const credential = await signWithPasskey(start.options);
      return authApi.reauthFinish(start.ceremonyId, credential);
    });
  }

  function withPassword(e: FormEvent) {
    e.preventDefault();
    void run(() => authApi.reauthPassword(password));
  }

  return (
    <dialog ref={dialog} className="dialog" onClose={onCancel} aria-labelledby="reauth-title">
      <form onSubmit={withPassword}>
        <h2 id="reauth-title"><Trans>Confirm it's you</Trans></h2>
        <p className="muted">{reason ?? t`Changing how you sign in needs a fresh sign-in.`}</p>
        {canPasskey && (
          <div className="actions start">
            <button type="button" className="primary" onClick={withPasskey} disabled={busy}>
              <Trans>Use a passkey</Trans>
            </button>
          </div>
        )}
        {canPassword && (
          <label className="field">
            <span><Trans>Or your password</Trans></span>
            <input
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              autoComplete="current-password"
            />
          </label>
        )}
        {!canPasskey && !canPassword && (
          <p className="error-text">
            <Trans>There's no way to confirm it here.</Trans>
            {status.passkeyHint && <> <Trans>Open {ph({ passkeyHint: status.passkeyHint })} to use your passkey.</Trans></>}
          </p>
        )}
        {error && (
          <p className="error-text" role="alert">
            {said(error)}
          </p>
        )}
        <div className="actions">
          <button type="button" onClick={onCancel}>
            <Trans>Cancel</Trans>
          </button>
          {canPassword && (
            <button type="submit" disabled={busy || !password}>
              <Trans>Confirm with password</Trans>
            </button>
          )}
        </div>
      </form>
    </dialog>
  );
}
