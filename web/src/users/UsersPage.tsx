// The Users page (/users), for server admins: everyone with an account, their server role,
// spaces and credentials; disabling, deleting and recovery links; and every invitation.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { said } from "../i18n/said";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { CreatedInvitation } from "../api/generated/CreatedInvitation";
import type { InvitationInfo } from "../api/generated/InvitationInfo";
import type { ManagedUser } from "../api/generated/ManagedUser";
import type { Role } from "../api/generated/Role";
import type { SpaceView } from "../api/generated/SpaceView";
import { Cancelled, describeError, withReauth } from "../auth/flow";
import { ReauthDialog } from "../auth/ReauthDialog";
import { isDesktop } from "../desktop/bridge";
import { formatDateTime, formatUtc } from "../format";
import { navigate } from "../router";
import { useWindowTitle } from "../windowTitle";
import { spacesApi } from "../spaces/api";
import { useSpaceContext } from "../spaces/context";
import { invitationsApi, usersApi } from "./api";
import { ROLE_TEXT, SPACE_ROLE_WORD } from "./format";
import { InvitationList, InviteForm, NewLink, type Change } from "./Invitations";
import "./users.css";

export function UsersPage({ status, onStatus }: { status: AuthStatus; onStatus: (s: AuthStatus) => void }) {
  useWindowTitle(t`Users`);
  const ctx = useSpaceContext();
  const [users, setUsers] = useState<ManagedUser[] | null>(null);
  const [invitations, setInvitations] = useState<InvitationInfo[]>([]);
  const [spaces, setSpaces] = useState<SpaceView[]>([]);
  const [inviting, setInviting] = useState(false);
  const [created, setCreated] = useState<CreatedInvitation | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [reauth, setReauth] = useState<{ resolve: () => void; reject: (e: unknown) => void } | null>(null);

  const load = useCallback(async () => {
    try {
      const [u, i, s] = await Promise.all([usersApi.list(), invitationsApi.list(), spacesApi.list()]);
      setUsers(u);
      setInvitations(i);
      setSpaces(s);
    } catch (e) {
      setError(describeError(e));
    }
  }, []);
  useEffect(() => void load(), [load]);

  const confirmIdentity = useCallback(
    () => new Promise<void>((resolve, reject) => setReauth({ resolve, reject })),
    [],
  );

  const change: Change = async (action) => {
    setBusy(true);
    setError(null);
    try {
      await withReauth(action, confirmIdentity);
      await load();
      return true;
    } catch (e) {
      if (!(e instanceof Cancelled)) setError(describeError(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  if (ctx && !ctx.serverAdmin) {
    return (
      <div className="account">
        <p className="account-section muted"><Trans>Only a server admin manages users.</Trans></p>
      </div>
    );
  }

  return (
    <div className="account users-page">
      <header className="toolbar account-toolbar">
        {!isDesktop() && <h1 className="brand">apitorrent</h1>}
        <button type="button" className="link" onClick={() => navigate("/")}>
          <Trans>← Torrents</Trans>
        </button>
        <span className="spacer" />
        <button
          type="button"
          className="primary"
          onClick={() => {
            setInviting(true);
            setCreated(null);
          }}
        >
          <Trans>Invite someone…</Trans>
        </button>
      </header>
      <section className="account-section">
        <h2><Trans>Users</Trans></h2>
        <p className="muted">
          <Trans>
            New people join with an invitation: a link that works once and expires. It gives them the spaces and roles
            you choose; they pick a username and register a passkey. Someone who lost their passkey gets a recovery link
            instead. Disabling a user signs them out everywhere at once and stops their API tokens until you enable them
            again.
          </Trans>
        </p>
        {status.authDisabled && <p className="banner-warn"><Trans>Sign-in is disabled (development mode): there are no users.</Trans></p>}
      </section>
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      {(inviting || created) && (
        <section className="account-section">
          <h3>{created?.invitation.kind === "recovery" ? t`Recovery link` : t`New invitation`}</h3>
          {created ? (
            <NewLink
              created={created}
              onDone={() => {
                setCreated(null);
                setInviting(false);
              }}
            />
          ) : (
            <InviteForm spaces={spaces} change={change} onCreated={setCreated} onCancel={() => setInviting(false)} />
          )}
        </section>
      )}
      {users?.map((u) => (
        <UserCard key={u.id} user={u} busy={busy} change={change} onLink={setCreated} />
      ))}
      <section className="account-section">
        <h2><Trans>Invitations and recovery links</Trans></h2>
        <InvitationList list={invitations} change={change} />
      </section>
      {reauth && (
        <ReauthDialog
          status={status}
          reason={t`Inviting and managing users needs a fresh sign-in.`}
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

function UserCard({
  user: u,
  busy,
  change,
  onLink,
}: {
  user: ManagedUser;
  busy: boolean;
  change: Change;
  onLink: (c: CreatedInvitation) => void;
}) {
  const [confirmDelete, setConfirmDelete] = useState(false);
  const credentials = [
    plural({ passkeys: u.passkeys }, { one: "# passkey", other: "# passkeys" }),
    u.hasPassword ? t`a password` : null,
    u.tokens === 0 ? null : plural({ tokens: u.tokens }, { one: "# API token", other: "# API tokens" }),
  ].filter(Boolean);
  return (
    <section className="account-section user-card">
      <div className="user-head">
        <div className="grow">
          <strong dir="auto">{u.displayName}</strong> <span className="muted">(<bdi>{u.name}</bdi>)</span>
          {u.role === "admin" && <span className="badge"><Trans>server admin</Trans></span>}
          {u.role === "viewer" && <span className="badge"><Trans>viewer</Trans></span>}
          {u.disabled && <span className="badge badge-danger"><Trans>disabled</Trans></span>}
          {u.you && <span className="badge"><Trans>you</Trans></span>}
        </div>
      </div>
      <p className="muted user-facts">
        {credentials.join(", ") || t`no credentials`}
        {" · "}
        {u.lastSeenAt !== null ? (
          <>
            <Trans>last seen <time>{ph({ lastSeenAt: formatDateTime(u.lastSeenAt) })}</time> <small className="muted">{ph({ utc: formatUtc(u.lastSeenAt) })}</small></Trans>
          </>
        ) : (
          t`not signed in`
        )}
      </p>
      {u.spaces.length > 0 ? (
        <ul className="user-spaces">
          {u.spaces.map((s) => (
            <li key={s.space}>
              <bdi>{s.name}</bdi> <span className="muted">({SPACE_ROLE_WORD[s.role]})</span>
            </li>
          ))}
        </ul>
      ) : (
        <p className="muted user-facts">{u.role === "admin" ? t`Every space, as a server admin.` : t`In no space yet.`}</p>
      )}
      {!u.you && (
        <div className="actions start">
          <label className="inline-field">
            <span><Trans>Server role</Trans></span>
            <select
              aria-label={t`${{ name: u.name }}'s server role`}
              value={u.role}
              disabled={busy}
              onChange={(e) => void change(() => usersApi.update(u.id, { role: e.target.value as Role, disabled: null }))}
            >
              {(["user", "viewer", "admin"] as Role[]).map((r) => (
                <option key={r} value={r}>
                  {ROLE_TEXT[r]}
                </option>
              ))}
            </select>
          </label>
          <button
            type="button"
            disabled={busy}
            onClick={() => void change(() => usersApi.update(u.id, { role: null, disabled: !u.disabled }))}
          >
            {u.disabled ? t`Enable` : t`Disable`}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() =>
              void change(async () => {
                onLink(await usersApi.recovery(u.id, null));
              })
            }
          >
            <Trans>Recovery link…</Trans>
          </button>
          {confirmDelete ? (
            <>
              <span className="muted"><Trans>Delete {ph({ name: u.name })}, with their passkeys, tokens and memberships?</Trans></span>
              <button type="button" className="danger" disabled={busy} onClick={() => void change(() => usersApi.remove(u.id))}>
                <Trans>Delete</Trans>
              </button>
              <button type="button" onClick={() => setConfirmDelete(false)}>
                <Trans>Keep</Trans>
              </button>
            </>
          ) : (
            <button type="button" className="link" onClick={() => setConfirmDelete(true)}>
              <Trans>Delete…</Trans>
            </button>
          )}
        </div>
      )}
    </section>
  );
}
