import { ph, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";

import { said } from "../i18n/said";
import { api, authApi } from "../api/client";
import type { ApiTokenInfo } from "../api/generated/ApiTokenInfo";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { CreatedToken } from "../api/generated/CreatedToken";
import type { DeviceInfo } from "../api/generated/DeviceInfo";
import type { FileLink } from "../api/generated/FileLink";
import type { PasskeyInfo } from "../api/generated/PasskeyInfo";
import type { SessionInfo } from "../api/generated/SessionInfo";
import type { TokenPurpose } from "../api/generated/TokenPurpose";
import type { TokenScope } from "../api/generated/TokenScope";
import { formatDateTime, formatUtc } from "../format";
import { navigate } from "../router";
import { useWindowTitle } from "../windowTitle";
import { Cancelled, describeError, describeUserAgent, withReauth } from "./flow";
import { InsecureBanner } from "./LoginPage";
import { ReauthDialog } from "./ReauthDialog";
import { ShowToken } from "./ShowToken";
import { createPasskey, passkeysSupported } from "./webauthn";
import { DevicesSection, readPairCode } from "./DevicesSection";
import { useSpaceContext } from "../spaces/context";
import { desktop, isDesktop } from "../desktop/bridge";
import { useCapability } from "../components/capabilities";
import { ROLE_TEXT } from "../users/format";

interface Props {
  status: AuthStatus;
  onStatus: (status: AuthStatus) => void;
  refresh: () => Promise<void>;
}

function When({ ms, empty = "–" }: { ms: number | null; empty?: string }) {
  if (ms === null) return <>{empty}</>;
  return (
    <>
      <time>{formatDateTime(ms)}</time> <small className="muted">{formatUtc(ms)}</small>
    </>
  );
}

const SIGNED_IN_WITH = {
  passkey: tr`Signed in with a passkey.`,
  password: tr`Signed in with a password.`,
  passkeyAndPassword: tr`Signed in with a passkey and password.`,
} as const;

export function AccountPage({ status, onStatus, refresh }: Props) {
  const user = status.user!;
  const [passkeys, setPasskeys] = useState<PasskeyInfo[]>([]);
  const [tokens, setTokens] = useState<ApiTokenInfo[]>([]);
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [devices, setDevices] = useState<DeviceInfo[]>([]);
  const [links, setLinks] = useState<FileLink[]>([]);
  // `/pair#code=…`, from the desktop app: the code to approve. The fragment is read once
  // and removed, so a reload doesn't look it up again.
  const [pairCode] = useState(() => readPairCode(location.hash));
  useEffect(() => {
    if (location.hash) history.replaceState(null, "", location.pathname + location.search);
  }, []);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [reauth, setReauth] = useState<{ resolve: () => void; reject: (e: unknown) => void } | null>(null);
  const [created, setCreated] = useState<{ token: CreatedToken; rolled: boolean } | null>(null);
  // The desktop app signs in as a paired device, not a browser session: passkeys, tokens
  // and sessions are managed in the browser, which the app can open signed in.
  const inApp = isDesktop() && !status.session;

  const load = useCallback(async () => {
    if (status.authDisabled) return;
    // The desktop app's own server has none, and an older one doesn't know of them.
    void api.links().then(setLinks, () => setLinks([]));
    try {
      if (inApp) {
        setDevices(await authApi.devices());
        return;
      }
      const [p, t, s, d] = await Promise.all([authApi.passkeys(), authApi.tokens(), authApi.sessions(), authApi.devices()]);
      setPasskeys(p);
      setTokens(t);
      setSessions(s);
      setDevices(d);
    } catch (e) {
      setError(describeError(e));
    }
  }, [status.authDisabled, inApp]);

  useEffect(() => {
    void load();
  }, [load]);

  /** Opens the "confirm it's you" dialog; resolves once the session is fresh again. */
  const confirmIdentity = useCallback(
    () => new Promise<void>((resolve, reject) => setReauth({ resolve, reject })),
    [],
  );

  /** Run a change, re-authenticating first if the server asks, then reload the lists. */
  async function change(action: () => Promise<unknown>) {
    setBusy(true);
    setError(null);
    try {
      await withReauth(action, confirmIdentity);
      await load();
    } catch (e) {
      if (!(e instanceof Cancelled)) setError(describeError(e));
    } finally {
      setBusy(false);
    }
  }

  async function signOut() {
    try {
      await authApi.logout();
    } finally {
      navigate("/", { replace: true });
      await refresh();
    }
  }

  if (status.authDisabled) {
    return (
      <div className="account">
        <AccountHeader />
        <p className="banner-warn">
          <Trans>Authentication is disabled (<code>--insecure-no-auth-loopback</code>). There are no accounts to manage.</Trans>
        </p>
      </div>
    );
  }

  const session = status.session;
  return (
    <div className="account">
      <AccountHeader>
        {!inApp && (
          <button type="button" onClick={() => void signOut()}>
            <Trans>Sign out</Trans>
          </button>
        )}
      </AccountHeader>
      <InsecureBanner status={status} />
      <section className="account-section">
        <h2 dir="auto">{user.displayName}</h2>
        <p className="muted">
          <strong dir="auto">{user.name}</strong> ({ROLE_TEXT[user.role]}).
          {session && (
            <>
              {" "}
              {SIGNED_IN_WITH[session.method]}{" "}
              <Trans>
                This session ends by <When ms={session.expiresAt} />.
              </Trans>
            </>
          )}
        </p>
      </section>
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}

      {inApp && <BrowserSignInSection device={devices.find((d) => d.current)} />}
      {!inApp && <PasskeysSection status={status} passkeys={passkeys} busy={busy} change={change} />}
      {!inApp && status.passwordMode !== "off" && <PasswordSection status={status} busy={busy} change={change} />}
      {!inApp && <TokensSection tokens={tokens} busy={busy} change={change} onCreated={(token, rolled) => setCreated({ token, rolled })} />}
      <DevicesSection devices={devices} busy={busy} change={change} initialCode={pairCode} />
      {links.length > 0 && <LinksSection links={links} busy={busy} change={change} />}
      {!inApp && <SessionsSection sessions={sessions} busy={busy} change={change} />}

      {created && <ShowToken created={created.token} rolled={created.rolled} onClose={() => setCreated(null)} />}
      {reauth && (
        <ReauthDialog
          status={status}
          onDone={(next) => {
            onStatus(next);
            reauth.resolve();
            setReauth(null);
          }}
          onCancel={() => {
            reauth.reject(new Cancelled());
            setReauth(null);
          }}
        />
      )}
    </div>
  );
}

function AccountHeader({ children }: { children?: ReactNode }) {
  useWindowTitle(tr`Account`);
  return (
    <header className="toolbar account-toolbar">
      {!isDesktop() && <h1 className="brand">apitorrent</h1>}
      <button type="button" className="link" onClick={() => navigate("/")}>
        <Trans>← Torrents</Trans>
      </button>
      <span className="spacer" />
      {children}
    </header>
  );
}

type Change = (action: () => Promise<unknown>) => Promise<void>;

function PasskeysSection({
  status,
  passkeys,
  busy,
  change,
}: {
  status: AuthStatus;
  passkeys: PasskeyInfo[];
  busy: boolean;
  change: Change;
}) {
  const [name, setName] = useState("");
  const canAdd = status.passkeysAvailable && passkeysSupported();
  const [renaming, setRenaming] = useState<{ id: string; name: string } | null>(null);

  function add(e: FormEvent) {
    e.preventDefault();
    void change(async () => {
      const start = await authApi.passkeyStart();
      const credential = await createPasskey(start.options);
      await authApi.passkeyFinish({ ceremonyId: start.ceremonyId, credential, name: name || null });
      setName("");
    });
  }

  return (
    <section className="account-section">
      <h3><Trans>Passkeys</Trans></h3>
      <table className="list">
        <thead>
          <tr>
            <th><Trans>Name</Trans></th>
            <th><Trans>Works on</Trans></th>
            <th><Trans>Added</Trans></th>
            <th><Trans>Last used</Trans></th>
            <th />
          </tr>
        </thead>
        <tbody>
          {passkeys.map((p) => (
            <tr key={p.id}>
              <td>
                {renaming?.id === p.id ? (
                  <form
                    className="inline-form"
                    onSubmit={(e) => {
                      e.preventDefault();
                      const next = renaming.name;
                      setRenaming(null);
                      void change(() => authApi.renamePasskey(p.id, next));
                    }}
                  >
                    <input
                      value={renaming.name}
                      onChange={(e) => setRenaming({ id: p.id, name: e.target.value })}
                      aria-label={tr`Passkey name`}
                      autoFocus
                    />
                    <button type="submit"><Trans>Save</Trans></button>
                    <button type="button" onClick={() => setRenaming(null)}>
                      <Trans>Cancel</Trans>
                    </button>
                  </form>
                ) : (
                  p.name
                )}
              </td>
              <td>
                <code>{p.rpId}</code>
              </td>
              <td>
                <When ms={p.createdAt} />
              </td>
              <td>
                <When ms={p.lastUsedAt} empty={tr`never`} />
              </td>
              <td className="end">
                <button type="button" className="link" onClick={() => setRenaming({ id: p.id, name: p.name })}>
                  <Trans>Rename</Trans>
                </button>
                <button
                  type="button"
                  className="link danger-text"
                  disabled={busy}
                  onClick={() => void change(() => authApi.removePasskey(p.id))}
                >
                  <Trans>Remove</Trans>
                </button>
              </td>
            </tr>
          ))}
          {passkeys.length === 0 && (
            <tr>
              <td colSpan={5} className="muted">
                <Trans>No passkeys.</Trans>
              </td>
            </tr>
          )}
        </tbody>
      </table>
      {canAdd ? (
        <form className="inline-form" onSubmit={add}>
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={tr`Name (phone, security key…)`}
            aria-label={tr`New passkey name`}
          />
          <button type="submit" className="primary" disabled={busy}>
            <Trans>Add a passkey</Trans>
          </button>
        </form>
      ) : (
        <p className="muted">
          <Trans>Passkeys can't be added at this address.</Trans>
          {status.passkeyHint && <> <Trans>Open {ph({ passkeyHint: status.passkeyHint })} to add one.</Trans></>}
        </p>
      )}
    </section>
  );
}

function PasswordSection({ status, busy, change }: { status: AuthStatus; busy: boolean; change: Change }) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const has = status.user?.hasPassword === true;
  const mismatch = confirm !== "" && confirm !== password;
  return (
    <section className="account-section">
      <h3><Trans>Password</Trans></h3>
      <p className="muted">
        {status.passwordMode === "fallback"
          ? tr`A password can sign you in where passkeys don't work.`
          : tr`This instance asks for your password after your passkey, if you set one.`}{" "}
        {has ? tr`You have one set.` : tr`You haven't set one.`}
      </p>
      <form
        className="inline-form"
        onSubmit={(e) => {
          e.preventDefault();
          void change(async () => {
            await authApi.setPassword(password);
            setPassword("");
            setConfirm("");
          });
        }}
      >
        <input
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          autoComplete="new-password"
          placeholder={tr`New password (12+ characters)`}
          aria-label={tr`New password`}
          minLength={12}
        />
        <input
          type="password"
          value={confirm}
          onChange={(e) => setConfirm(e.target.value)}
          autoComplete="new-password"
          placeholder={tr`Again`}
          aria-label={tr`Confirm new password`}
        />
        <button type="submit" disabled={busy || password.length < 12 || password !== confirm}>
          {has ? tr`Change password` : tr`Set password`}
        </button>
        {has && (
          <button type="button" className="link danger-text" disabled={busy} onClick={() => void change(() => authApi.removePassword())}>
            <Trans>Remove password</Trans>
          </button>
        )}
      </form>
      {mismatch && <p className="error-text"><Trans>The passwords don't match.</Trans></p>}
    </section>
  );
}

const EXPIRY_CHOICES: { label: string; days: number | null }[] = [
  { label: tr`Never`, days: null },
  { label: tr`30 days`, days: 30 },
  { label: tr`90 days`, days: 90 },
  { label: tr`1 year`, days: 365 },
];

/** What a token is for, and what its access is called there. */
/** `access`: what the two scopes are called. A token for media only ever reads it. */
const TOKEN_PURPOSES: { purpose: TokenPurpose; label: string; access?: { read: string; full: string } }[] = [
  { purpose: "api", label: tr`Scripts and apps`, access: { read: tr`Read only`, full: tr`Full access` } },
  { purpose: "assistant", label: tr`AI assistant`, access: { read: tr`Read only`, full: tr`Read and control` } },
  { purpose: "media", label: tr`Another server (for TVs)` },
];

function tokenAccess({ purpose, scope }: ApiTokenInfo): string {
  if (purpose === "assistant") return scope === "full" ? tr`AI assistant: read and control` : tr`AI assistant: read only`;
  if (purpose === "media") return tr`Shared media (read only)`;
  return scope === "full" ? tr`Full` : tr`Read only`;
}

function Segments<T extends string>({ label, value, choices, onChange }: { label: string; value: T; choices: [T, string][]; onChange: (value: T) => void }) {
  return (
    <div className="segmented" role="group" aria-label={label}>
      {choices.map(([v, text]) => (
        <button key={v} type="button" className={v === value ? "active" : undefined} aria-pressed={v === value} onClick={() => onChange(v)}>
          {text}
        </button>
      ))}
    </div>
  );
}

function TokensSection({
  tokens,
  busy,
  change,
  onCreated,
}: {
  tokens: ApiTokenInfo[];
  busy: boolean;
  change: Change;
  /** `rolled`: it is the new secret of one that was there. */
  onCreated: (t: CreatedToken, rolled: boolean) => void;
}) {
  const [name, setName] = useState("");
  const [purpose, setPurpose] = useState<TokenPurpose>("api");
  const [scope, setScope] = useState<TokenScope>("read");
  const [expiry, setExpiry] = useState(0);
  const rolls = useCapability("roll-token");
  /** The token that is asked about before it gets a new secret. */
  const [rolling, setRolling] = useState<string | null>(null);
  // With several spaces, a token works in the one it was made in: say which.
  const space = useSpaceContext();
  const spaces = space && space.spaces.length > 1 ? space.spaces : null;
  const access = TOKEN_PURPOSES.find((p) => p.purpose === purpose)?.access;
  const spaceName = (id: number) => spaces?.find((s) => s.id === id)?.name ?? tr`space ${id}`;
  return (
    <section className="account-section">
      <h3><Trans>API tokens</Trans></h3>
      <p className="muted">
        <Trans>
          For scripts, other apps, and AI assistants. Send one as <code>Authorization: Bearer &lt;token&gt;</code>. Tokens can't
          manage passkeys, passwords, or other tokens.
        </Trans>
        {spaces && space && (
          <>
            {" "}<Trans>A token works only in the space it was made in; new ones here work in <strong>{ph({ name: space.current.name })}</strong>{" "}
              (switch spaces to make one for another).
            </Trans>
          </>
        )}
      </p>
      <table className="list">
        <thead>
          <tr>
            <th><Trans>Name</Trans></th>
            {spaces && <th><Trans>Space</Trans></th>}
            <th><Trans>Access</Trans></th>
            <th><Trans>Token</Trans></th>
            <th><Trans>Created</Trans></th>
            <th><Trans>Expires</Trans></th>
            <th><Trans>Last used</Trans></th>
            <th />
          </tr>
        </thead>
        <tbody>
          {tokens.map((t) => (
            <tr key={t.id}>
              <td dir="auto">{t.name}</td>
              {spaces && <td>{spaceName(t.space)}</td>}
              <td>{tokenAccess(t)}</td>
              <td>
                <code>{t.prefix}…</code>
              </td>
              <td>
                <When ms={t.createdAt} />
              </td>
              <td>
                <When ms={t.expiresAt} empty={tr`never`} />
              </td>
              <td>
                <When ms={t.lastUsedAt} empty={tr`never`} />
              </td>
              <td className="end">
                {rolling === t.id ? (
                  <>
                    <Trans>The old secret stops working immediately.</Trans>{" "}
                    <button
                      type="button"
                      className="link danger-text"
                      disabled={busy}
                      onClick={() =>
                        void change(async () => {
                          const made = await authApi.rollToken(t.id);
                          setRolling(null);
                          onCreated(made, true);
                        })
                      }
                    >
                      <Trans>Replace secret</Trans>
                    </button>{" "}
                    <button type="button" className="link" disabled={busy} onClick={() => setRolling(null)}>
                      <Trans>Cancel</Trans>
                    </button>
                  </>
                ) : (
                  <>
                    {rolls && (
                      <>
                        <button type="button" className="link" disabled={busy} aria-label={tr`New secret for ${{ name: t.name }}`} onClick={() => setRolling(t.id)}>
                          <Trans>New secret</Trans>
                        </button>{" "}
                      </>
                    )}
                    <button
                      type="button"
                      className="link danger-text"
                      disabled={busy}
                      onClick={() => void change(() => authApi.revokeToken(t.id))}
                    >
                      <Trans>Revoke</Trans>
                    </button>
                  </>
                )}
              </td>
            </tr>
          ))}
          {tokens.length === 0 && (
            <tr>
              <td colSpan={spaces ? 8 : 7} className="muted">
                <Trans>No tokens.</Trans>
              </td>
            </tr>
          )}
        </tbody>
      </table>
      <form
        className="inline-form"
        onSubmit={(e) => {
          e.preventDefault();
          void change(async () => {
            const t = await authApi.createToken({
              name,
              scope: access ? scope : "read",
              purpose,
              expiresInDays: EXPIRY_CHOICES[expiry]?.days ?? null,
            });
            setName("");
            onCreated(t, false);
          });
        }}
      >
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={tr`Name (what uses it)`}
          aria-label={tr`Token name`}
          required
        />
        <Segments label={tr`Used by`} value={purpose} choices={TOKEN_PURPOSES.map((p) => [p.purpose, p.label])} onChange={setPurpose} />
        {access && <Segments label={tr`Access`} value={scope} choices={[["read", access.read], ["full", access.full]]} onChange={setScope} />}
        <select value={expiry} onChange={(e) => setExpiry(Number(e.target.value))} aria-label={tr`Expires`}>
          {EXPIRY_CHOICES.map((c, i) => (
            <option key={c.label} value={i}>
              <Trans>Expires: {ph({ label: c.label })}</Trans>
            </option>
          ))}
        </select>
        <button type="submit" className="primary" disabled={busy || !name.trim()}>
          <Trans>Create token</Trans>
        </button>
      </form>
      {purpose === "media" && (
        <p className="muted">
          <Trans>For another apitorrent server, or a computer with apitorrent-dlnad, that shows this server's media on TVs. It can read what is shared in Settings → Media, and nothing else.</Trans>
        </p>
      )}
    </section>
  );
}

/** Links to files and folders that still work; they are made in a torrent's Files tab. */
function LinksSection({ links, busy, change }: { links: FileLink[]; busy: boolean; change: Change }) {
  return (
    <section className="account-section">
      <h3><Trans>Links to files</Trans></h3>
      <p className="muted">
        <Trans>Anyone with one of these links can download its file or folder, without signing in. You make them in a torrent's Files tab.</Trans>
      </p>
      <table className="list">
        <thead>
          <tr>
            <th><Trans>File</Trans></th>
            <th><Trans>Works until</Trans></th>
            <th><Trans>Created</Trans></th>
            <th />
          </tr>
        </thead>
        <tbody>
          {links.map((l) => (
            <tr key={l.id}>
              <td className="cell-path" dir="ltr">
                {l.name}
                {l.folder !== null && "/"}
              </td>
              <td>
                <When ms={l.expiresAt} />
              </td>
              <td>
                <When ms={l.createdAt} />
              </td>
              <td className="end">
                <button
                  type="button"
                  className="link danger-text"
                  disabled={busy}
                  aria-label={tr`Revoke the link to ${{ name: l.name }}`}
                  onClick={() => void change(() => api.revokeLink(l.id))}
                >
                  <Trans>Revoke</Trans>
                </button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

function SessionsSection({ sessions, busy, change }: { sessions: SessionInfo[]; busy: boolean; change: Change }) {
  return (
    <section className="account-section">
      <h3><Trans>Browser sessions</Trans></h3>
      <table className="list">
        <thead>
          <tr>
            <th><Trans>Device</Trans></th>
            <th><Trans>Address</Trans></th>
            <th><Trans>Signed in</Trans></th>
            <th><Trans>Last active</Trans></th>
            <th />
          </tr>
        </thead>
        <tbody>
          {sessions.map((s) => (
            <tr key={s.id}>
              <td>
                {describeUserAgent(s.userAgent)} {s.current && <span className="badge"><Trans>this device</Trans></span>}
              </td>
              <td>{s.ip ?? "–"}</td>
              <td>
                <When ms={s.createdAt} />
              </td>
              <td>
                <When ms={s.lastSeenAt} />
              </td>
              <td className="end">
                {!s.current && (
                  <button
                    type="button"
                    className="link danger-text"
                    disabled={busy}
                    onClick={() => void change(() => authApi.revokeSession(s.id))}
                  >
                    <Trans>Sign out</Trans>
                  </button>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

/** In the desktop app: open the web UI in the browser, signed in (which makes a passkey there). */
function BrowserSignInSection({ device }: { device: DeviceInfo | undefined }) {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  async function open() {
    setBusy(true);
    setMessage(null);
    try {
      await desktop.browserSignIn();
      setMessage({
        ok: true,
        text: tr`Your browser should have opened the server's page. Create a passkey there to finish signing in; the link works once, for ten minutes.`,
      });
    } catch (e) {
      setMessage({ ok: false, text: describeError(e) ?? String(e) });
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="account-section">
      <h2><Trans>The web UI</Trans></h2>
      {device?.account ? (
        <>
          <p className="hint muted">
            <Trans>
              Passkeys, API tokens and sessions are managed in your browser. Open the web UI there, signed in as you: the browser first creates a passkey,
              which is how it signs in from then on. Each click makes a new link.
            </Trans>
          </p>
          <button type="button" disabled={busy} onClick={() => void open()}>
            {busy ? tr`Opening…` : tr`Open in my browser, signed in`}
          </button>
        </>
      ) : (
        <p className="hint muted">
          <Trans>
            This app wasn&apos;t paired with permission to manage your account, so it can&apos;t sign your browser in. Pair it again with that permission, or
            register it with a token from the server.
          </Trans>
        </p>
      )}
      {message && <p className={message.ok ? "ok-text" : "error-text"}>{said(message.text)}</p>}
    </section>
  );
}
