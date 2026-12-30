// Settings → Media → "Shared media access": the computers and servers that this server's shared
// media goes to, how much goes to each, and ending the access of one.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { authApi, mediaApi } from "../api/client";
import type { MediaRemote } from "../api/generated/MediaRemote";
import { formatUtc } from "../format";
import { said } from "../i18n/said";
import { SettingCard, SettingRow } from "./controls";
import { remoteState, remoteUsage } from "./media";

/** Often enough to watch the speed. */
const POLL_MS = 2000;

const words = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function MediaRemotes() {
  const [remotes, setRemotes] = useState<MediaRemote[]>([]);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      mediaApi.remotes().then(
        (all) => {
          setRemotes(all);
          setError(null);
        },
        (e: unknown) => setError(words(e)),
      ),
    [],
  );
  useEffect(() => {
    void load();
    const timer = setInterval(() => {
      if (!document.hidden) void load();
    }, POLL_MS);
    return () => clearInterval(timer);
  }, [load]);
  return (
    <MediaRemotesView
      remotes={remotes}
      error={error}
      onRevoke={async (token) => {
        await authApi.revokeToken(token);
        await load();
      }}
    />
  );
}

export function MediaRemotesView({
  remotes,
  error,
  onRevoke,
  initialRevoking = null,
}: {
  remotes: readonly MediaRemote[];
  /** Why they can't be listed. */
  error: string | null;
  onRevoke: (token: string) => Promise<void>;
  initialRevoking?: string | null;
}) {
  const [revoking, setRevoking] = useState(initialRevoking);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const revoke = async (token: string) => {
    setBusy(true);
    setFailed(null);
    try {
      await onRevoke(token);
      setRevoking(null);
    } catch (e) {
      setFailed(words(e));
    } finally {
      setBusy(false);
    }
  };
  if (remotes.length === 0 && !error) return null;
  return (
    <SettingCard
      title={t`Shared media access`}
      description={t`Computers and servers that can access this server's shared media. Each has its own API token, so you can revoke one without affecting the others.`}
    >
      {remotes.map((r) => (
        <SettingRow
          key={r.token}
          label={<span dir="auto">{r.name}</span>}
          description={
            <>
              <div>
                {remoteState(r)}
                {r.transfers === 0 && r.lastUsedAt !== null && (
                  <>
                    {" "}
                    <small>{formatUtc(r.lastUsedAt)}</small>
                  </>
                )}
              </div>
              <div>{remoteUsage(r)}</div>
              {!r.yours && <div>{t`Only ${{ name: r.user }} can revoke this access from the Account page.`}</div>}
              {revoking === r.token && (
                <div>
                  <Trans>Access stops immediately, including any active stream or download. Files already saved on the device stay there. To restore access, set it up again.</Trans>
                </div>
              )}
              {revoking === r.token && failed && (
                <div className="error-text" role="alert">
                  {said(failed)}
                </div>
              )}
            </>
          }
        >
          {r.yours &&
            (revoking === r.token ? (
              <div className="actions">
                <button type="button" className="danger-outline" disabled={busy} onClick={() => void revoke(r.token)}>
                  <Trans>Revoke access</Trans>
                </button>
                <button type="button" disabled={busy} onClick={() => setRevoking(null)}>
                  <Trans>Cancel</Trans>
                </button>
              </div>
            ) : (
              <button
                type="button"
                aria-label={t`Revoke access for ${{ name: r.name }}`}
                onClick={() => {
                  setRevoking(r.token);
                  setFailed(null);
                }}
              >
                <Trans>Revoke access</Trans>
              </button>
            ))}
        </SettingRow>
      ))}
      {error && (
        <div className="s-row s-state">
          <div className="s-row-text error-text" role="status">
            {said(error)}
          </div>
        </div>
      )}
    </SettingCard>
  );
}
