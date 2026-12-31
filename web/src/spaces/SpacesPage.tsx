// The Spaces page (/spaces). Server admins see every space, its storage and limits, its
// members and invitations. A space's admins see their spaces' members and invitations only.
// A space keeps its own torrents, folders, limits, labels, rules and plugin settings; one
// torrent in two spaces is downloaded once and shared.

import { ph, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { said } from "../i18n/said";
import { isolate } from "../i18n/direction";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { CreatedInvitation } from "../api/generated/CreatedInvitation";
import type { InvitationInfo } from "../api/generated/InvitationInfo";
import type { ManagedUser } from "../api/generated/ManagedUser";
import type { Space } from "../api/generated/Space";
import type { SpaceMember } from "../api/generated/SpaceMember";
import type { SpaceRole } from "../api/generated/SpaceRole";
import type { SpaceView } from "../api/generated/SpaceView";
import { Cancelled, describeError, withReauth } from "../auth/flow";
import { ReauthDialog } from "../auth/ReauthDialog";
import { useCapability } from "../components/capabilities";
import { CLIENTS, clientNames } from "../components/clients";
import { FoundClients } from "../components/FoundClients";
import { showImport, type NewSpaceSeed } from "../components/importDialog";
import { folderName, ServerFolderField, ServerFolderList } from "../components/ServerFolders";
import { isDesktop } from "../desktop/bridge";
import { navigate } from "../router";
import { networkProblem } from "../settings/networks";
import { useWindowTitle } from "../windowTitle";
import { invitationsApi, usersApi } from "../users/api";
import { InvitationList, InviteForm, NewLink, type Change } from "../users/Invitations";
import { spacesApi } from "./api";
import { loadSpaceContext, useSpaceContext } from "./context";
import {
  emptyForm,
  formOf,
  matchRulesFormOf,
  matchRulesOf,
  settingsOf,
  slugFrom,
  type MatchRulesForm,
  type SpaceForm,
  type SpaceTextField,
} from "./form";
import { spaceHome, withPrefix } from "./prefix";
import { SpaceBadgeFields } from "./SpaceBadgeFields";
import { SpaceMove } from "./SpaceMove";
import { SpaceNetworks } from "./SpaceNetworks";
import { spaceActivity, spaceInitials, spaceTone } from "./spaceSwitcherModel";
import "./spaces.css";
import "./spaceSwitcher.css";

const ROLES: { value: SpaceRole; text: string }[] = [
  { value: "viewer", text: tr`Viewer (reads only)` },
  { value: "user", text: tr`User (adds and manages torrents)` },
  { value: "admin", text: tr`Admin (also rules, channels and imports)` },
];

type Editing = { slug: string | null; form: SpaceForm } | null;

export function SpacesPage({ status, onStatus }: { status: AuthStatus; onStatus: (s: AuthStatus) => void }) {
  useWindowTitle(tr`Spaces`);
  const ctx = useSpaceContext();
  const serverAdmin = ctx?.serverAdmin ?? false;
  const [reauth, setReauth] = useState<{ resolve: () => void; reject: (e: unknown) => void } | null>(null);
  const [spaces, setSpaces] = useState<SpaceView[] | null>(null);
  const [editing, setEditing] = useState<Editing>(null);
  const [members, setMembers] = useState<string | null>(null);
  const [routingSlug, setRoutingSlug] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const all = await spacesApi.list();
      // A space's admins manage only the spaces they administer.
      setSpaces(all.filter((s) => s.role === "admin"));
    } catch (e) {
      setError(describeError(e));
    }
  }, []);
  // A space made elsewhere (the import) reloads the space context: show it here too.
  const contextSpaces = ctx?.spaces.length;
  useEffect(() => void load(), [load, contextSpaces]);

  const act = async (f: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
      await load();
      await loadSpaceContext();
      return true;
    } catch (e) {
      setError(describeError(e));
      return false;
    } finally {
      setBusy(false);
    }
  };

  async function edit(slug: string) {
    setError(null);
    try {
      const s: Space = await spacesApi.get(slug);
      setEditing({ slug, form: formOf(s.slug, s.name, s.description, s.settings) });
      setMembers(null);
    } catch (e) {
      setError(describeError(e));
    }
  }

  // The desktop app may be connected to an older server.
  const hasBadges = useCapability("space-badges");

  async function save(e: React.FormEvent) {
    e.preventDefault();
    if (!editing) return;
    const settings = settingsOf(editing.form);
    if (typeof settings === "string") {
      setError(settings);
      return;
    }
    const f = editing.form;
    const ok = await act(() =>
      editing.slug === null
        ? spacesApi.create({ slug: f.slug, name: f.name, description: f.description, settings })
        : spacesApi.update(editing.slug, { name: f.name, description: f.description, settings }),
    );
    if (ok) setEditing(null);
  }

  const confirmIdentity = useCallback(
    () => new Promise<void>((resolve, reject) => setReauth({ resolve, reject })),
    [],
  );
  // Changes that may need a fresh sign-in (creating invitations).
  const change: Change = useCallback(
    async (action) => {
      setError(null);
      try {
        await withReauth(action, confirmIdentity);
        return true;
      } catch (e) {
        if (!(e instanceof Cancelled)) setError(describeError(e));
        return false;
      }
    },
    [confirmIdentity],
  );

  if (ctx && !serverAdmin && spaces?.length === 0) {
    return (
      <div className="account">
        <p className="account-section muted"><Trans>Only a server admin or a space's admins manage spaces.</Trans></p>
      </div>
    );
  }

  const set = (k: SpaceTextField) => (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => setField(k, e.target.value);
  const setField = (k: SpaceTextField, value: string) =>
    setEditing((ed) => {
      if (!ed) return ed;
      const form = { ...ed.form, [k]: value };
      // A new space's slug follows its name until it is typed itself.
      if (ed.slug === null && k === "name" && ed.form.slug === slugFrom(ed.form.name)) form.slug = slugFrom(value);
      return { ...ed, form };
    });

  /** The new space, with what the form has so far, for the import. */
  function newSpaceSeed(): NewSpaceSeed | null {
    if (!editing) return null;
    const f = editing.form;
    const parsed = settingsOf(f);
    // The import can start without folder rules, an icon or a move that don't read, but not without
    // the interfaces that were chosen.
    const settings = typeof parsed === "string" ? settingsOf({ ...f, folderRules: "", icon: "", moveCompleted: null }) : parsed;
    if (typeof settings === "string") return null;
    return { name: f.name.trim(), slug: f.slug, description: f.description.trim(), settings };
  }

  function importIntoNew() {
    const problem = editing?.form.networks && networkProblem(editing.form.networks);
    if (problem) {
      setError(problem);
      return;
    }
    showImport(null, newSpaceSeed());
    setEditing(null);
  }

  return (
    <div className="account spaces-page">
      <header className="toolbar account-toolbar">
        {!isDesktop() && <h1 className="brand">apitorrent</h1>}
        <button type="button" className="link" onClick={() => navigate("/")}>
          <Trans>← Torrents</Trans>
        </button>
        <span className="spacer" />
        {serverAdmin && (
          <button type="button" className="primary" onClick={() => setEditing({ slug: null, form: emptyForm() })}>
            <Trans>New space…</Trans>
          </button>
        )}
      </header>
      <section className="account-section">
        <h2><Trans>Spaces</Trans></h2>
        <p className="muted">
          <Trans>
            Each space has its own torrents, folders, limits, labels, rules and members, behind one peer port. Its pages
            are at <code>/s/&lt;slug&gt;/</code>; an API token made in a space works there only, which is how a
            qBittorrent client (Sonarr, Radarr) lands in the right one. The same torrent in two spaces is downloaded once,
            and each space gets its own copy of the files (a hard link where the disk allows).
          </Trans>
        </p>
        <p className="muted">
          <Trans>New people join by invitation: a link that works once and expires, giving them a role in the space.</Trans>
          {" "}
          {serverAdmin ? <Trans>The Users page manages everyone's accounts.</Trans> : <Trans>You manage the spaces you administer.</Trans>}
        </p>
      </section>
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      {editing && (
        <form className="account-section space-editor" onSubmit={(e) => void save(e)}>
          <h3>{editing.slug === null ? tr`New space` : tr`Space ${{ slug: editing.slug }}`}</h3>
          {editing.slug === null && (
            <div className="space-import">
              <div>
                <strong><Trans>Moving in from another torrent client?</Trans></strong>
                <p className="muted">
                  <Trans>
                    The import can set this space up for you: it finds {ph({ clients: clientNames(CLIENTS.map((c) => c.kind)) })} on this server, and brings the
                    torrents you pick into the new space with their progress, labels, tags, and queue order. Its storage roots come from where that client saved them,
                    and nothing downloads again. What you have filled in here carries over. Settings → Import has the same import, and later takes over the
                    torrents that client is still running.
                  </Trans>
                </p>
              </div>
              <div className="actions">
                <a
                  className="button-like"
                  href={withPrefix(location.pathname, "/settings/import")}
                  onClick={(e) => {
                    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
                    e.preventDefault();
                    navigate("/settings/import");
                  }}
                >
                  <Trans>Settings → Import</Trans>
                </a>
                <button type="button" onClick={importIntoNew}>
                  <Trans>Import from another client…</Trans>
                </button>
              </div>
              <FoundClients seed={newSpaceSeed} onStart={() => setEditing(null)} />
            </div>
          )}
          <div className="field-row">
            <label className="field grow">
              <span><Trans>Name</Trans></span>
              <input required value={editing.form.name} onChange={set("name")} />
            </label>
            <label className="field">
              <span><Trans>Slug (in URLs)</Trans></span>
              <input
                required
                pattern="[a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?"
                disabled={editing.slug !== null}
                value={editing.form.slug}
                onChange={set("slug")}
              />
            </label>
          </div>
          {hasBadges && (
            <SpaceBadgeFields
              name={editing.form.name}
              slug={editing.form.slug}
              icon={editing.form.icon}
              color={editing.form.color}
              onIcon={(v) => setField("icon", v)}
              onColor={(v) => setField("color", v)}
            />
          )}
          <label className="field">
            <span><Trans>Description</Trans></span>
            <input value={editing.form.description} onChange={set("description")} />
          </label>
          <label className="field">
            <span><Trans>Storage roots: folders it may save into, one per line (none: anywhere)</Trans></span>
            <ServerFolderList value={editing.form.roots} onChange={(v) => setField("roots", v)} pickerTitle={tr`A storage root for the space`} />
          </label>
          <label className="field">
            <span><Trans>Default folder (empty: its first storage root)</Trans></span>
            <ServerFolderField value={editing.form.downloadDir} onChange={(v) => setField("downloadDir", v)} pickerTitle={tr`The space's default folder`} />
          </label>
          <label className="field">
            <span><Trans>Folders by label: label = folder, one per line (a relative folder is inside the default one)</Trans></span>
            <ServerFolderList
              value={editing.form.folderRules}
              onChange={(v) => setField("folderRules", v)}
              pickerTitle={tr`A folder for a label`}
              addText={tr`Add a label's folder…`}
              toLine={(p) => `${folderName(p)} = ${p}`}
              folderOf={(l) => l.slice(l.indexOf("=") + 1)}
            />
          </label>
          <fieldset className="settings-section">
            <legend><Trans>Moving completed files</Trans></legend>
            <SpaceMove
              value={editing.form.moveCompleted}
              onChange={(moveCompleted) => setEditing((ed) => ed && { ...ed, form: { ...ed.form, moveCompleted } })}
            />
          </fieldset>
          <fieldset className="settings-section">
            <legend><Trans>Auto-routing when adding torrents</Trans></legend>
            <p className="muted">
              <Trans>Torrents matching any of these rules suggest this space by default in the Add Torrent dialog. Separate entries with commas or new lines.</Trans>
            </p>
            <label className="field">
              <span><Trans>Trackers (hostnames, domains, or announce URLs — passkeys are stripped)</Trans></span>
              <input
                value={editing.form.matchTrackers}
                onChange={set("matchTrackers")}
                placeholder={tr`tracker.example.org, movies.example`}
              />
            </label>
            <div className="field-row">
              <label className="field grow">
                <span><Trans>Keywords (in torrent name or file paths)</Trans></span>
                <input
                  value={editing.form.matchKeywords}
                  onChange={set("matchKeywords")}
                  placeholder={tr`1080p, 2160p, S01`}
                />
              </label>
              <label className="field grow">
                <span><Trans>File types (extensions)</Trans></span>
                <input
                  value={editing.form.matchFileTypes}
                  onChange={set("matchFileTypes")}
                  placeholder={tr`mkv, mp4, flac, iso`}
                />
              </label>
            </div>
            <label className="field">
              <span><Trans>Default label (optional, auto-filled when this space matches)</Trans></span>
              <input
                value={editing.form.matchDefaultLabel}
                onChange={set("matchDefaultLabel")}
                placeholder={tr`none`}
              />
            </label>
          </fieldset>
          <div className="field-row">
            <label className="field grow">
              <span><Trans>Download limit (KiB/s)</Trans></span>
              <input inputMode="numeric" value={editing.form.downloadKib} onChange={set("downloadKib")} />
            </label>
            <label className="field grow">
              <span><Trans>Upload limit (KiB/s)</Trans></span>
              <input inputMode="numeric" value={editing.form.uploadKib} onChange={set("uploadKib")} />
            </label>
            <label className="field grow">
              <span><Trans>Connections</Trans></span>
              <input inputMode="numeric" value={editing.form.maxConnections} onChange={set("maxConnections")} />
            </label>
          </div>
          <div className="field-row">
            <label className="field grow">
              <span><Trans>Active torrents</Trans></span>
              <input inputMode="numeric" value={editing.form.maxActive} onChange={set("maxActive")} />
            </label>
            <label className="field grow">
              <span><Trans>Active downloads</Trans></span>
              <input inputMode="numeric" value={editing.form.maxActiveDownloads} onChange={set("maxActiveDownloads")} />
            </label>
            <label className="field grow">
              <span><Trans>Active seeds</Trans></span>
              <input inputMode="numeric" value={editing.form.maxActiveSeeds} onChange={set("maxActiveSeeds")} />
            </label>
          </div>
          <p className="muted"><Trans>Empty limits leave only the server's own.</Trans></p>
          <fieldset className="settings-section">
            <legend><Trans>Network interfaces</Trans></legend>
            <SpaceNetworks slug={editing.slug} value={editing.form.networks} onChange={(networks) => setEditing((ed) => ed && { ...ed, form: { ...ed.form, networks } })} />
          </fieldset>
          <div className="actions">
            <button type="button" onClick={() => setEditing(null)}>
              <Trans>Cancel</Trans>
            </button>
            <button type="submit" className="primary" disabled={busy}>
              {editing.slug === null ? tr`Create` : tr`Save`}
            </button>
          </div>
        </form>
      )}
      {spaces?.map((s) => {
        const isCurrent = ctx?.current.slug === s.slug;
        const tone = spaceTone(s.slug, s.color);
        const activity = spaceActivity(s.stats);
        return (
          <section key={s.id} className={`account-section space-card ${isCurrent ? "space-card-active" : ""}`}>
            <div className="space-head">
              <div className="entity-head-main">
                <span className={`space-avatar space-tone-${tone}`} aria-hidden="true">
                  {spaceInitials(s.name, s.slug, s.icon)}
                  {activity !== "idle" && <span className={`space-activity-dot space-activity-${activity}`} />}
                </span>
                <div className="entity-head-body">
                  <div className="entity-title-row">
                    <strong dir="auto">{s.name}</strong>
                    <code className="muted">{s.slug}</code>
                    {isCurrent && <span className="badge badge-current"><Trans>Current</Trans></span>}
                  </div>
                  {s.description && <p className="muted">{s.description}</p>}
                  {(s.matchRules.trackers.length > 0 ||
                    s.matchRules.keywords.length > 0 ||
                    s.matchRules.fileTypes.length > 0) && (
                    <p className="muted entity-meta">
                      <Trans>Auto-routes:</Trans>{" "}
                      {[
                        ...s.matchRules.trackers.map((t) => tr`tracker ${{ host: t }}`),
                        ...s.matchRules.keywords.map((k) => `"${k}"`),
                        ...s.matchRules.fileTypes.map((f) => `.${f}`),
                      ].join(" · ")}
                      {s.matchRules.defaultLabel ? ` → ${tr`label "${{ label: s.matchRules.defaultLabel }}"`}` : ""}
                    </p>
                  )}
                </div>
              </div>
              <div className="actions">
                {!isCurrent && (
                  <a className="button-like primary-link" href={spaceHome(s.slug)}>
                    <Trans>Open</Trans>
                  </a>
                )}
                {serverAdmin && (
                  <button type="button" disabled={busy} onClick={() => void edit(s.slug)}>
                    <Trans>Edit…</Trans>
                  </button>
                )}
                <button
                  type="button"
                  disabled={busy}
                  aria-expanded={routingSlug === s.slug}
                  onClick={() => setRoutingSlug(routingSlug === s.slug ? null : s.slug)}
                >
                  <Trans>Auto-routing</Trans>
                </button>
                <button
                  type="button"
                  disabled={busy}
                  aria-expanded={members === s.slug}
                  onClick={() => setMembers(members === s.slug ? null : s.slug)}
                >
                  <Trans>Members and invitations</Trans>
                </button>
                {serverAdmin && s.slug !== "default" && (
                  <DeleteButton busy={busy} onDelete={() => void act(() => spacesApi.remove(s.slug))} />
                )}
              </div>
            </div>
            {routingSlug === s.slug && (
              <MatchRulesPanel
                space={s}
                busy={busy}
                onSave={async (rules) => {
                  const ok = await act(() => spacesApi.setMatchRules(s.slug, rules));
                  if (ok) setRoutingSlug(null);
                }}
                onCancel={() => setRoutingSlug(null)}
              />
            )}
            {members === s.slug && (
              <>
                <Members slug={s.slug} serverAdmin={serverAdmin} onError={setError} />
                <Invitations space={s} change={change} onError={setError} />
              </>
            )}
          </section>
        );
      })}
      {reauth && (
        <ReauthDialog
          status={status}
          reason={tr`Inviting someone needs a fresh sign-in.`}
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

/** Inline editor for a space's auto-routing match rules (server admins and space admins). */
function MatchRulesPanel({
  space,
  busy,
  onSave,
  onCancel,
}: {
  space: SpaceView;
  busy: boolean;
  onSave: (rules: SpaceView["matchRules"]) => Promise<void>;
  onCancel: () => void;
}) {
  const [form, setForm] = useState<MatchRulesForm>(() => matchRulesFormOf(space.matchRules));
  useEffect(() => {
    setForm(matchRulesFormOf(space.matchRules));
  }, [space.matchRules]);

  return (
    <form
      className="space-members"
      onSubmit={(e) => {
        e.preventDefault();
        void onSave(matchRulesOf(form));
      }}
    >
      <strong><Trans>Auto-routing rules</Trans></strong>
      <p className="muted">
        <Trans>When adding a torrent, matching any of these rules selects <strong>{ph({ name: space.name })}</strong> by default. Separate entries with commas or new lines.</Trans>
      </p>
      <label className="field">
        <span><Trans>Trackers (hostnames, domains, or announce URLs — passkeys are stripped)</Trans></span>
        <input
          value={form.trackers}
          onChange={(e) => setForm({ ...form, trackers: e.target.value })}
          placeholder={tr`tracker.example.org, movies.example`}
        />
      </label>
      <div className="field-row">
        <label className="field grow">
          <span><Trans>Keywords (in torrent name or file paths)</Trans></span>
          <input
            value={form.keywords}
            onChange={(e) => setForm({ ...form, keywords: e.target.value })}
            placeholder={tr`1080p, 2160p, S01`}
          />
        </label>
        <label className="field grow">
          <span><Trans>File types (extensions)</Trans></span>
          <input
            value={form.fileTypes}
            onChange={(e) => setForm({ ...form, fileTypes: e.target.value })}
            placeholder={tr`mkv, mp4, flac, iso`}
          />
        </label>
      </div>
      <label className="field">
        <span><Trans>Default label (optional, auto-filled when this space matches)</Trans></span>
        <input
          value={form.defaultLabel}
          onChange={(e) => setForm({ ...form, defaultLabel: e.target.value })}
          placeholder={tr`none`}
        />
      </label>
      <div className="actions">
        <button type="button" onClick={onCancel}>
          <Trans>Cancel</Trans>
        </button>
        <button type="submit" className="primary" disabled={busy}>
          <Trans>Save rules</Trans>
        </button>
      </div>
    </form>
  );
}

/** A space's invitations: new ones (shown once), and those waiting, used or revoked. */
function Invitations({
  space,
  change,
  onError,
}: {
  space: SpaceView;
  change: Change;
  onError: (e: string | null) => void;
}) {
  const [list, setList] = useState<InvitationInfo[] | null>(null);
  const [inviting, setInviting] = useState(false);
  const [created, setCreated] = useState<CreatedInvitation | null>(null);

  const load = useCallback(async () => {
    try {
      setList(await invitationsApi.ofSpace(space.slug));
    } catch (e) {
      onError(describeError(e));
    }
  }, [space.slug, onError]);
  useEffect(() => void load(), [load]);

  const changeAndLoad: Change = async (action) => {
    const ok = await change(action);
    await load();
    return ok;
  };

  return (
    <div className="space-members">
      <div className="space-head">
        <strong><Trans>Invitations</Trans></strong>
        {!inviting && !created && (
          <button type="button" onClick={() => setInviting(true)}>
            <Trans>Invite someone…</Trans>
          </button>
        )}
      </div>
      {created ? (
        <NewLink
          created={created}
          onDone={() => {
            setCreated(null);
            setInviting(false);
          }}
        />
      ) : (
        inviting && (
          <InviteForm
            spaces={[space]}
            only={space}
            change={changeAndLoad}
            onCreated={setCreated}
            onCancel={() => setInviting(false)}
          />
        )
      )}
      {list && <InvitationList list={list} change={changeAndLoad} showSpaces={false} />}
    </div>
  );
}

function DeleteButton({ busy, onDelete }: { busy: boolean; onDelete: () => void }) {
  const [confirm, setConfirm] = useState(false);
  if (!confirm) {
    return (
      <button type="button" disabled={busy} onClick={() => setConfirm(true)}>
        <Trans>Delete…</Trans>
      </button>
    );
  }
  return (
    <>
      <button type="button" className="danger" disabled={busy} onClick={onDelete}>
        <Trans>Delete the space</Trans>
      </button>
      <button type="button" onClick={() => setConfirm(false)}>
        <Trans>Keep</Trans>
      </button>
    </>
  );
}

function Members({
  slug,
  serverAdmin,
  onError,
}: {
  slug: string;
  serverAdmin: boolean;
  onError: (e: string | null) => void;
}) {
  const [list, setList] = useState<SpaceMember[] | null>(null);
  // Only server admins see everyone's accounts, to add existing users.
  const [users, setUsers] = useState<ManagedUser[]>([]);
  const [adding, setAdding] = useState({ user: "", role: "user" as SpaceRole });

  const load = useCallback(async () => {
    try {
      const [m, u] = await Promise.all([spacesApi.members(slug), serverAdmin ? usersApi.list() : Promise.resolve([])]);
      setList(m);
      setUsers(u);
    } catch (e) {
      onError(describeError(e));
    }
  }, [slug, serverAdmin, onError]);
  useEffect(() => void load(), [load]);

  const act = async (f: () => Promise<unknown>) => {
    onError(null);
    try {
      await f();
      await load();
    } catch (e) {
      onError(describeError(e));
    }
  };

  const outside = users.filter((u) => !list?.some((m) => m.userId === u.id));
  return (
    <div className="space-members">
      <strong><Trans>Members</Trans></strong>
      <p className="muted">
        <Trans>Server admins can use every space without being members.</Trans>
        {!serverAdmin && (
          <>
            {" "}
            <Trans>To add someone who already has an account, invite them: signed in, they join with that account.</Trans>
          </>
        )}
      </p>
      {list?.length === 0 && <p className="muted"><Trans>No members yet.</Trans></p>}
      <ul className="space-member-list">
        {list?.map((m) => (
          <li key={m.userId}>
            <span className="grow">
              <bdi>{m.displayName}</bdi> <span className="muted">(<bdi>{m.name}</bdi>)</span>
            </span>
            <select
              aria-label={tr`${{ name: m.name }}'s role`}
              value={m.role}
              onChange={(e) => void act(() => spacesApi.setMember(slug, m.userId, e.target.value as SpaceRole))}
            >
              {ROLES.map((r) => (
                <option key={r.value} value={r.value}>
                  {r.text}
                </option>
              ))}
            </select>
            <button type="button" onClick={() => void act(() => spacesApi.removeMember(slug, m.userId))}>
              <Trans>Remove</Trans>
            </button>
          </li>
        ))}
      </ul>
      {outside.length > 0 && (
        <div className="field-row">
          <select aria-label={tr`User`} value={adding.user} onChange={(e) => setAdding({ ...adding, user: e.target.value })}>
            <option value=""><Trans>Add a user…</Trans></option>
            {outside.map((u) => (
              <option key={u.id} value={u.id}>
                {isolate(u.displayName)} ({isolate(u.name)})
              </option>
            ))}
          </select>
          <select
            aria-label={tr`Role`}
            value={adding.role}
            onChange={(e) => setAdding({ ...adding, role: e.target.value as SpaceRole })}
          >
            {ROLES.map((r) => (
              <option key={r.value} value={r.value}>
                {r.text}
              </option>
            ))}
          </select>
          <button
            type="button"
            disabled={adding.user === ""}
            onClick={() =>
              void act(async () => {
                await spacesApi.setMember(slug, adding.user, adding.role);
                setAdding({ user: "", role: "user" });
              })
            }
          >
            <Trans>Add</Trans>
          </button>
        </div>
      )}
    </div>
  );
}
