// Settings → Media → "Shared media access": the computers and servers that this server's shared
// media goes to, how much goes to each, giving access to another, and ending the access of one.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { authApi, mediaApi } from "../api/client";
import type { CreatedToken } from "../api/generated/CreatedToken";
import type { MediaRemote } from "../api/generated/MediaRemote";
import type { MediaSettings } from "../api/generated/MediaSettings";
import { Cancelled, describeError } from "../auth/flow";
import { ShowToken } from "../auth/ShowToken";
import { useReauth } from "../auth/useReauth";
import { useCapability } from "../components/capabilities";
import { formatUtc } from "../format";
import { said } from "../i18n/said";
import { useSpaceContext } from "../spaces/context";
import { Note, SettingCard, SettingRow } from "./controls";
import { remoteState, remoteUsage, sharesAnything } from "./media";

/** Often enough to watch the speed. */
const POLL_MS = 2000;

export function MediaRemotes({ saved }: { saved: MediaSettings }) {
  const [remotes, setRemotes] = useState<MediaRemote[]>([]);
  const [error, setError] = useState<string | null>(null);
  // Nobody signs in to the desktop app's own server, so it has no tokens.
  const [hasTokens, setHasTokens] = useState(false);
  const [made, setMade] = useState<{ token: CreatedToken; rolled: boolean } | null>(null);
  const rolls = useCapability("roll-token");
  const ctx = useSpaceContext();
  const { confirmed, dialog } = useReauth(t`Creating an API token needs a fresh sign-in.`);
  const load = useCallback(
    () =>
      mediaApi.remotes().then(
        (all) => {
          setRemotes(all);
          setError(null);
        },
        (e: unknown) => setError(describeError(e)),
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
  useEffect(() => {
    let live = true;
    void authApi.status().then(
      (s) => live && setHasTokens(!s.authDisabled),
      () => {},
    );
    return () => {
      live = false;
    };
  }, []);
  return (
    <>
      <MediaRemotesView
        remotes={remotes}
        error={error}
        creates={hasTokens}
        rolls={rolls}
        space={ctx && ctx.spaces.length > 1 ? ctx.current.name : null}
        nothing={ctx !== null && !sharesAnything(saved, ctx.current.id)}
        onCreate={async (name) => {
          const token = await confirmed(() => authApi.createToken({ name, scope: "read", purpose: "media", expiresInDays: null }));
          setMade({ token, rolled: false });
          await load();
        }}
        onRoll={async (id) => {
          setMade({ token: await confirmed(() => authApi.rollToken(id)), rolled: true });
          await load();
        }}
        onRevoke={async (id) => {
          await authApi.revokeToken(id);
          await load();
        }}
      />
      {made && <ShowToken created={made.token} rolled={made.rolled} onClose={() => setMade(null)} />}
      {dialog}
    </>
  );
}

/** What is asked about before it is done. */
type Asked = { token: string; what: "roll" | "revoke" };

export function MediaRemotesView({
  remotes,
  error,
  creates,
  rolls,
  space,
  nothing,
  onCreate,
  onRoll,
  onRevoke,
  initialAsked = null,
  initialNaming = false,
}: {
  remotes: readonly MediaRemote[];
  /** Why they can't be listed. */
  error: string | null;
  /** The server has API tokens. */
  creates: boolean;
  /** It can give one a new secret. */
  rolls: boolean;
  /** The space whose media a new one gets; null when there is only one. */
  space: string | null;
  /** That space shares nothing yet. */
  nothing: boolean;
  onCreate: (name: string) => Promise<void>;
  onRoll: (token: string) => Promise<void>;
  onRevoke: (token: string) => Promise<void>;
  initialAsked?: Asked | null;
  initialNaming?: boolean;
}) {
  const [asked, setAsked] = useState(initialAsked);
  const [naming, setNaming] = useState(initialNaming);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const run = async (what: () => Promise<void>) => {
    setBusy(true);
    setFailed(null);
    try {
      await what();
      setAsked(null);
      setNaming(false);
      setName("");
    } catch (e) {
      if (!(e instanceof Cancelled)) setFailed(describeError(e));
    } finally {
      setBusy(false);
    }
  };
  const ask = (next: Asked | null) => {
    setAsked(next);
    setNaming(false);
    setFailed(null);
  };
  const create = (open: boolean) => {
    ask(null);
    setNaming(open);
    setName("");
  };
  const failure = failed && (
    <div className="error-text" role="alert">
      {said(failed)}
    </div>
  );
  if (remotes.length === 0 && !error && !creates) return null;
  return (
    <SettingCard
      title={t`Shared media access`}
      description={
        <>
          <Trans>Computers and servers that can access this server&apos;s shared media. Each has its own API token, so you can revoke one without affecting the others.</Trans>{" "}
          <Trans>
            Are your TVs on a different network? Create a token for a computer on their network that is always on, and run <code>apitorrent-dlnad</code> there. This small program shows your TVs what this server shares.
          </Trans>
        </>
      }
      footer={
        creates &&
        !naming && (
          <button type="button" onClick={() => create(true)}>
            <Trans>+ Create token</Trans>
          </button>
        )
      }
    >
      {remotes.map((r) => {
        const what = asked?.token === r.token ? asked.what : null;
        return (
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
                {what === "revoke" && (
                  <div>
                    <Trans>Access stops immediately, including any active stream or download. Files already saved on the device stay there. To restore access, set it up again.</Trans>
                  </div>
                )}
                {what === "roll" && (
                  <div>
                    <Trans>The old secret stops working immediately, including for any active stream or download. The name and usage totals stay. Put the new secret on the device to restore access.</Trans>
                  </div>
                )}
                {what && failure}
              </>
            }
          >
            {r.yours &&
              (what ? (
                <div className="actions">
                  {what === "revoke" ? (
                    <button type="button" className="danger-outline" disabled={busy} onClick={() => void run(() => onRevoke(r.token))}>
                      <Trans>Revoke access</Trans>
                    </button>
                  ) : (
                    <button type="button" className="danger-outline" disabled={busy} onClick={() => void run(() => onRoll(r.token))}>
                      <Trans>Replace secret</Trans>
                    </button>
                  )}
                  <button type="button" disabled={busy} onClick={() => ask(null)}>
                    <Trans>Cancel</Trans>
                  </button>
                </div>
              ) : (
                <div className="actions">
                  {rolls && (
                    <button type="button" aria-label={t`New secret for ${{ name: r.name }}`} disabled={busy} onClick={() => ask({ token: r.token, what: "roll" })}>
                      <Trans>New secret</Trans>
                    </button>
                  )}
                  <button type="button" aria-label={t`Revoke access for ${{ name: r.name }}`} disabled={busy} onClick={() => ask({ token: r.token, what: "revoke" })}>
                    <Trans>Revoke access</Trans>
                  </button>
                </div>
              ))}
          </SettingRow>
        );
      })}
      {naming && (
        <>
          {nothing && (
            <Note tone="warn">
              <Trans>Nothing is shared yet. Choose what to share under Shared media, and save.</Trans>
            </Note>
          )}
          <SettingRow
            label={t`Token name`}
            description={
              <>
                <Trans>A name for the computer or server that will use this token. TVs never show it.</Trans>
                {space !== null && (
                  <>
                    {" "}
                    <Trans>
                      This token can read what the space <strong>{ph({ name: space })}</strong> shares.
                    </Trans>
                  </>
                )}
                {failure}
              </>
            }
            htmlFor="s-remote-name"
          >
            <form
              className="s-remote-new"
              onSubmit={(e) => {
                e.preventDefault();
                void run(() => onCreate(name.trim()));
              }}
            >
              <input
                id="s-remote-name"
                className="s-text"
                value={name}
                maxLength={64}
                placeholder={t`Living room PC`}
                autoComplete="off"
                // oxlint-disable-next-line jsx-a11y/no-autofocus -- it opens at a click, for this
                autoFocus
                onChange={(e) => setName(e.target.value)}
              />
              <div className="actions">
                <button type="submit" className="primary" disabled={busy || name.trim() === ""}>
                  <Trans>Create token</Trans>
                </button>
                <button type="button" disabled={busy} onClick={() => create(false)}>
                  <Trans>Cancel</Trans>
                </button>
              </div>
            </form>
          </SettingRow>
        </>
      )}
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
