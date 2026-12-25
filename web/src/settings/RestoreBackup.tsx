// What restoring a backup would do, the choice of what to restore of it, and how it went.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import type { FolderMapping } from "../api/generated/FolderMapping";
import type { RestorePart } from "../api/generated/RestorePart";
import type { RestorePreview } from "../api/generated/RestorePreview";
import type { RestoreRequest } from "../api/generated/RestoreRequest";
import type { RestoreSkip } from "../api/generated/RestoreSkip";
import type { RestoreStatus } from "../api/generated/RestoreStatus";
import type { RestoreUser } from "../api/generated/RestoreUser";
import { ServerFolderField } from "../components/ServerFolders";
import { formatDateTime } from "../format";
import { listAnd } from "../i18n/list";
import { mappingsOf, settingsSections, unchecked } from "./backups";
import { Note, SettingCard } from "./controls";
import { PassphraseInput } from "./PassphraseInput";
import { amount, partOf } from "./restoreMore";

/** An encrypted backup asks for its passphrase before it says anything. */
export function UnlockView({ busy, onUnlock, onCancel, error }: { busy: boolean; onUnlock: (passphrase: string) => void; onCancel: () => void; error?: string | null }) {
  const [passphrase, setPassphrase] = useState("");
  return (
    <SettingCard title={t`This backup is encrypted`} description={t`Enter the passphrase it was made with. Nothing changes until you choose what to restore.`}>
      <form
        className="s-status s-restore"
        onSubmit={(e) => {
          e.preventDefault();
          onUnlock(passphrase);
        }}
      >
        <label htmlFor="s-unlock-passphrase">
          <Trans>Passphrase</Trans>
        </label>
        <PassphraseInput id="s-unlock-passphrase" value={passphrase} existing disabled={busy} onChange={setPassphrase} />
        <div className="s-inline">
          <button type="submit" className="primary" disabled={busy || passphrase === ""}>
            <Trans>Open backup</Trans>
          </button>
          <button type="button" onClick={onCancel}>
            <Trans>Cancel</Trans>
          </button>
        </div>
        {error && (
          <p className="error-text" role="alert">
            {said(error)}
          </p>
        )}
      </form>
    </SettingCard>
  );
}

export function RestoreView({
  preview,
  busy,
  unsaved,
  onLook,
  onRestore,
  onCancel,
  error,
}: {
  preview: RestorePreview;
  busy: boolean;
  /** The page has changes that restored settings would undo. */
  unsaved: boolean;
  /** Ask again what would happen, with folders at other places or with the settings. */
  onLook: (folders: FolderMapping[], settings: boolean) => void;
  onRestore: (req: RestoreRequest) => void;
  onCancel: () => void;
  /** Why the last look or restore failed. */
  error?: string | null;
}) {
  const [torrents, setTorrents] = useState(true);
  // Paused whenever a look finds torrents that could use a network interface here that they
  // were kept from: at first, and again after "Check folders" brings more of them in.
  const [paused, setPaused] = useState(preview.networks.length > 0);
  const [warned, setWarned] = useState(networksKey(preview.networks));
  if (pauseAgain(warned, preview.networks)) {
    setWarned(networksKey(preview.networks));
    setPaused(true);
  }
  const [settings, setSettings] = useState(false);
  // Rules come back turned off, so adding them starts nothing. Users could sign in at once.
  const [rules, setRules] = useState(true);
  const [users, setUsers] = useState(false);
  const [pluginSettings, setPluginSettings] = useState(false);
  // New plugins wait for approval. What is ticked at first only adds, and lets nobody in.
  const [plugins, setPlugins] = useState(true);
  const [parts, setParts] = useState<Readonly<Record<RestorePart, boolean>>>({ downloads: true, services: true, extras: true, access: false, trash: false, signInLog: false });
  const [edits, setEdits] = useState<Readonly<Record<string, string>>>({});
  const folders = mappingsOf(preview.folders, edits);
  const look = unchecked(preview.folders, edits);
  const newSpaces = preview.spaces.filter((s) => !s.exists).map((s) => s.name);
  const changedSpaces = preview.spaces.filter((s) => s.differs).map((s) => s.name);
  // A folder at another place can make room for torrents that can't be added now.
  const canAdd = preview.toAdd > 0 || preview.folders.length > 0 || newSpaces.length > 0;
  const canReplace = preview.settings.length > 0 || changedSpaces.length > 0;
  const add = torrents && canAdd;
  const adds = add && (preview.toAdd > 0 || newSpaces.length > 0);
  const replace = settings && canReplace;
  const newRules = preview.rules.filter((r) => !r.here && r.problem === null);
  const newUsers = preview.users.filter((u) => !u.here && u.problem === null);
  const ready = preview.plugins.filter((p) => p.installed && p.settings);
  const toInstall = preview.plugins.filter((p) => !p.installed && p.code);
  const withData = preview.plugins.filter((p) => p.installed && p.data);
  const more = (part: RestorePart) => partOf(preview.more, part);
  const wants = (part: RestorePart) => parts[part] && more(part).toAdd > 0;
  const addRules = rules && newRules.length > 0;
  const addUsers = users && newUsers.length > 0;
  const replacePlugins = pluginSettings && ready.length > 0;
  const addPlugins = plugins && toInstall.length + withData.length > 0;
  const addMore = PARTS.some(wants);
  // The folders apply to more than torrents.
  const mapping = add || replace || addRules || wants("downloads") || wants("extras") || wants("trash");
  const part = (of: RestorePart) => ({ ...more(of), checked: parts[of], busy, onChange: (v: boolean) => setParts({ ...parts, [of]: v }) });
  const madeAt = formatDateTime(preview.createdAt);
  return (
    <SettingCard
      title={t`Restore a backup`}
      description={t`Made ${madeAt} by apitorrent ${ph({ version: preview.version })}. Restoring never removes anything, and never changes your downloaded files. Server settings, space settings, and plugin settings are replaced only if you tick them below.`}
    >
      <div className="s-status s-restore">
        {preview.withoutSecrets && (
          <Note>
            <Trans>This backup was made without passwords and tracker passkeys, so it has no users, sessions, API tokens, plugin settings, or plugin data.</Trans>
          </Note>
        )}
        {(add || addRules || addUsers || addPlugins || addMore) && newSpaces.length > 0 && (
          <p>{plural(newSpaces.length, { one: `Creates the space ${ph({ spaces: listAnd(newSpaces) })}.`, other: `Creates the spaces ${ph({ spaces: listAnd(newSpaces) })}.` })}</p>
        )}
        <label className="check">
          <input type="checkbox" checked={add} disabled={busy || !canAdd} onChange={(e) => setTorrents(e.target.checked)} />
          <span>
            {preview.toAdd > 0
              ? plural(preview.toAdd, { one: "Add # torrent", other: "Add # torrents" })
              : newSpaces.length > 0
                ? plural(newSpaces.length, { one: "Add # space", other: "Add # spaces" })
                : preview.folders.length > 0
                  ? t`No torrents to add from these folders`
                  : t`No torrents to add`}{" "}
            <span className="muted">
              {plural(preview.torrents, { one: "The backup has # torrent.", other: "The backup has # torrents." })}
              {preview.here > 0 && ` ${plural(preview.here, { one: "# is already on this server and stays as it is.", other: "# are already on this server and stay as they are." })}`}
            </span>
          </span>
        </label>
        {add && preview.toAdd > 0 && (
          <div className="s-restore-part">
            {preview.withoutPasskeys > 0 && (
              <Note tone="warn">
                {plural(preview.withoutPasskeys, {
                  one: "# torrent will be added paused because its tracker passkey isn't in the backup. After restoring, enter the passkey in Settings → Tracker passkeys before you resume it.",
                  other: "# torrents will be added paused because their tracker passkeys aren't in the backup. After restoring, enter the passkeys in Settings → Tracker passkeys before you resume them.",
                })}
              </Note>
            )}
            {preview.withoutFiles > 0 && (
              <p>
                {plural(preview.withoutFiles, {
                  one: "# torrent will be added paused because its files are missing or have changed since the backup. Make sure the original files are in place before resuming it, or apitorrent will download them again.",
                  other: "# torrents will be added paused because their files are missing or have changed since the backup. Make sure the original files are in place before resuming them, or apitorrent will download them again.",
                })}
              </p>
            )}
            {preview.networks.length > 0 && (
              <Note tone="warn">
                <Trans>
                  In the backup, torrents were limited to {ph({ interfaces: listAnd(preview.networks) })}. On this server, they can use any network interface. Keep “Add all torrents
                  paused” ticked, then choose the interfaces in Settings → Network before you resume them.
                </Trans>
              </Note>
            )}
            <label className="check">
              <input type="checkbox" checked={paused} disabled={busy} onChange={(e) => setPaused(e.target.checked)} />
              <span>
                <Trans>Add all torrents paused</Trans>
              </span>
            </label>
          </div>
        )}
        {preview.skippedTotal > 0 && (
          <Skipped summary={plural(preview.skippedTotal, { one: "# torrent can't be added", other: "# torrents can't be added" })} list={preview.skipped} total={preview.skippedTotal} open={preview.toAdd === 0} />
        )}
        <MorePart {...part("downloads")} title={(n) => plural(n, { one: "Add # download", other: "Add # downloads" })} none={t`No downloads to add`} quiet>
          <Trans>Files from links and Usenet. Unfinished ones come back paused if their files aren&apos;t there any more.</Trans>
        </MorePart>
        <MorePart {...part("services")} title={() => t`Add servers, channels, and subscriptions`} none={t`No servers, channels, or subscriptions to add`}>
          {preview.more.some((m) => m.kind === "identities" && m.toAdd > 0) && (
            <Trans>Untick this if the old server keeps running: two servers can&apos;t share one identity.</Trans>
          )}
        </MorePart>
        {preview.rules.length > 0 && (
          <Part
            checked={addRules}
            disabled={busy || newRules.length === 0}
            onChange={setRules}
            title={newRules.length > 0 ? plural(newRules.length, { one: "Add # automation rule, turned off", other: "Add # automation rules, turned off" }) : t`No automation rules to add`}
            problems={preview.rules.flatMap((r) => (r.problem === null ? [] : [{ name: r.name, reason: r.problem }]))}
            problemsTitle={(n) => plural(n, { one: "# automation rule can't be added", other: "# automation rules can't be added" })}
          >
            {newRules.length > 0 && plural(newRules.length, { one: "Turn it on once you've reviewed it.", other: "Turn them on once you've reviewed them." })} <Here count={preview.rules.filter((r) => r.here).length} />
          </Part>
        )}
        {toInstall.length + withData.length > 0 && (
          <Part
            checked={addPlugins}
            disabled={busy}
            onChange={setPlugins}
            title={toInstall.length > 0 ? plural(toInstall.length, { one: "Install # plugin", other: "Install # plugins" }) : plural(withData.length, { one: "Restore the data of # plugin", other: "Restore the data of # plugins" })}
          >
            {toInstall.length > 0 && (
              <Trans>{ph({ plugins: listAnd(toInstall.map((p) => `${p.name} ${p.version}`)) })}. New plugins come with their settings and data, and don&apos;t run until you approve them.</Trans>
            )}{" "}
            {withData.length > 0 && <Trans>Plugins that are already on this server get their data back only if they have none here.</Trans>}
          </Part>
        )}
        <MorePart {...part("extras")} title={() => t`Add saved filters, library folders, and history`} none={t`No saved filters, library folders, or history to add`} />
        {preview.users.length > 0 && (
          <Part
            checked={addUsers}
            disabled={busy || newUsers.length === 0}
            onChange={setUsers}
            title={newUsers.length > 0 ? plural(newUsers.length, { one: "Add # user", other: "Add # users" }) : t`No users to add`}
            problems={preview.users.flatMap((u) => (u.problem === null ? [] : [{ name: u.name, reason: u.problem }]))}
            problemsTitle={(n) => plural(n, { one: "# user can't be added", other: "# users can't be added" })}
          >
            {newUsers.length > 0 && `${listAnd(newUsers.map(userName))}.`}{" "}
            {newUsers.some((u) => !u.disabled) && (
              <Trans>They can sign in right away with their existing passwords. Passkeys for signing in work only if this server has the same address as the old one.</Trans>
            )}{" "}
            <Here count={preview.users.filter((u) => u.here).length} />
          </Part>
        )}
        <MorePart {...part("access")} title={() => t`Restore sessions, API tokens, and links`} none={t`No sessions, API tokens, or links to restore`}>
          <Trans>
            Only for users who are already on this server or ticked above. People stay signed in, and their API tokens, paired devices, and shared links keep working.
          </Trans>
        </MorePart>
        {wants("access") && (
          <Note tone="warn">
            <Trans>Anything that was revoked after this backup was made will work again: sessions, API tokens, paired devices, invitations, and links.</Trans>
          </Note>
        )}
        <MorePart {...part("signInLog")} title={(n) => plural(n, { one: "Add # entry to the sign-in log", other: "Add # entries to the sign-in log" })} none={t`No sign-in log entries to add`} quiet />
        <MorePart {...part("trash")} title={(n) => plural(n, { one: "Restore # item to the trash list", other: "Restore # items to the trash list" })} none={t`No trash list items to restore`} quiet>
          <Trans>This restores only the list, not the files. An item comes back only if its files are still in the trash folder.</Trans>
        </MorePart>
        {ready.length > 0 && (
          <Part
            checked={replacePlugins}
            disabled={busy}
            onChange={setPluginSettings}
            title={plural(ready.length, { one: "Replace the settings of # plugin", other: "Replace the settings of # plugins" })}
          >
            {`${listAnd(ready.map((p) => p.name))}.`}
          </Part>
        )}
        <label className="check">
          <input
            type="checkbox"
            checked={replace}
            disabled={busy || !canReplace}
            onChange={(e) => {
              setSettings(e.target.checked);
              onLook(folders, e.target.checked);
            }}
          />
          <span>
            <Trans>Replace settings with the ones from the backup</Trans>{" "}
            <span className="muted">{canReplace ? <Changes settings={preview.settings} spaces={changedSpaces} /> : <Trans>They already match.</Trans>}</span>
          </span>
        </label>
        {mapping && (
          <div className="s-restore-part">
            <Folders preview={preview} edits={edits} busy={busy} onEdit={(from, to) => setEdits({ ...edits, [from]: to })} />
            {look && (
              <div>
                <button type="button" disabled={busy} onClick={() => onLook(folders, replace)}>
                  <Trans>Check folders</Trans>
                </button>
              </div>
            )}
          </div>
        )}
        {replace && unsaved && (
          <p className="error-text">
            <Trans>Save or discard your changes on this page first.</Trans>
          </p>
        )}
        <div className="s-inline">
          <button
            type="button"
            className="primary"
            disabled={busy || (mapping && look) || (!adds && !replace && !addRules && !addUsers && !addPlugins && !replacePlugins && !addMore) || (replace && unsaved)}
            onClick={() =>
              onRestore({
                token: preview.token,
                folders: mappingsOf(preview.folders, mapping ? edits : {}),
                torrents: adds,
                paused,
                settings: replace,
                rules: addRules,
                users: addUsers,
                pluginSettings: replacePlugins,
                plugins: addPlugins,
                downloads: wants("downloads"),
                services: wants("services"),
                extras: wants("extras"),
                access: wants("access"),
                trash: wants("trash"),
                signInLog: wants("signInLog"),
              })
            }
          >
            <Trans>Restore</Trans>
          </button>
          <button type="button" onClick={onCancel}>
            <Trans>Cancel</Trans>
          </button>
          {mapping && look && (
            <span className="muted">
              <Trans>Choose “Check folders” before restoring.</Trans>
            </span>
          )}
        </div>
        {error && (
          <p className="error-text" role="alert">
            {said(error)}
          </p>
        )}
      </div>
    </SettingCard>
  );
}

/** One more thing a backup can bring back, and what of it can't be. */
function Part({
  checked,
  disabled,
  onChange,
  title,
  children,
  problems = [],
  problemsTitle,
}: {
  checked: boolean;
  disabled: boolean;
  onChange: (v: boolean) => void;
  title: string;
  children?: ReactNode;
  problems?: readonly RestoreSkip[];
  problemsTitle?: (n: number) => string;
}) {
  return (
    <>
      <label className="check">
        <input type="checkbox" checked={checked} disabled={disabled} onChange={(e) => onChange(e.target.checked)} />
        <span>
          {title} <span className="muted">{children}</span>
        </span>
      </label>
      {problemsTitle && problems.length > 0 && <Skipped summary={problemsTitle(problems.length)} list={problems} total={problems.length} open={disabled} />}
    </>
  );
}

const PARTS: readonly RestorePart[] = ["downloads", "services", "extras", "access", "trash", "signInLog"];

/** Another thing a backup can bring back, if it has any of it. */
function MorePart({
  there,
  toAdd,
  left,
  what,
  checked,
  busy,
  onChange,
  title,
  none,
  quiet = false,
  children,
}: ReturnType<typeof partOf> & {
  checked: boolean;
  busy: boolean;
  onChange: (v: boolean) => void;
  title: (n: number) => string;
  /** The title when nothing would be added. */
  none: string;
  /** The title says it all: don't name what would be added. */
  quiet?: boolean;
  children?: ReactNode;
}) {
  if (!there) return null;
  return (
    <Part checked={checked && toAdd > 0} disabled={busy || toAdd === 0} onChange={onChange} title={toAdd > 0 ? title(toAdd) : none}>
      {toAdd > 0 && !quiet && <Trans>Adds {ph({ what })}.</Trans>} {toAdd > 0 && children}{" "}
      {left > 0 && plural(left, { one: "# item is already here, has expired, or can't be used on this server.", other: "# items are already here, have expired, or can't be used on this server." })}
    </Part>
  );
}

function Here({ count }: { count: number }) {
  return count > 0 && plural(count, { one: "# is already on this server and stays as it is.", other: "# are already on this server and stay as they are." });
}

/** A user's name, with what matters before letting them in. */
function userName(u: RestoreUser): string {
  if (u.disabled) return u.serverAdmin ? t`${ph({ user: u.name })} (server admin, disabled)` : t`${ph({ user: u.name })} (disabled)`;
  return u.serverAdmin ? t`${ph({ user: u.name })} (server admin)` : u.name;
}

const networksKey = (networks: readonly string[]) => networks.join("\n");

/** Whether a new look found torrents kept to network interfaces that the last one didn't. */
export function pauseAgain(warned: string, networks: readonly string[]): boolean {
  return networks.length > 0 && networksKey(networks) !== warned;
}

/** Which settings would change: by the sections they are in, and by space. */
function Changes({ settings, spaces }: { settings: string[]; spaces: string[] }) {
  const sections = listAnd(settingsSections(settings));
  return (
    <>
      {settings.length > 0 && <Trans>Settings in {sections} will be replaced.</Trans>}{" "}
      {spaces.length > 0 &&
        plural(spaces.length, {
          one: `The name, description, or settings of the space ${ph({ spaces: listAnd(spaces) })} will be replaced.`,
          other: `The names, descriptions, or settings of the spaces ${ph({ spaces: listAnd(spaces) })} will be replaced.`,
        })}{" "}
      <Trans>Network interface settings won’t be replaced.</Trans>
    </>
  );
}

/** Where the torrents to add have their files, each with the place to look here. */
function Folders({
  preview,
  edits,
  busy,
  onEdit,
}: {
  preview: RestorePreview;
  edits: Readonly<Record<string, string>>;
  busy: boolean;
  onEdit: (from: string, to: string) => void;
}) {
  if (preview.folders.length === 0) return null;
  return (
    <>
      <p>
        {preview.folders.every((f) => f.exists) ? (
          <Trans>If your files moved to another folder, enter the new path below, then choose “Check folders”.</Trans>
        ) : (
          <Trans>Some backup folders aren&apos;t on this server. If your files moved, enter their new paths below, then choose “Check folders”.</Trans>
        )}
      </p>
      <ul className="s-restore-folders">
        {preview.folders.map((f, i) => {
          const id = `s-restore-folder-${i}`;
          return (
            <li key={f.from}>
              <label htmlFor={id}>
                <code>{f.from}</code> <span className="muted">{plural(f.torrents, { one: "# torrent", other: "# torrents" })}</span>
              </label>
              <ServerFolderField
                id={id}
                className="s-text"
                value={edits[f.from] ?? f.to}
                spellCheck={false}
                autoComplete="off"
                disabled={busy}
                pickerTitle={t`Where the files are now`}
                onChange={(to) => onEdit(f.from, to)}
              />
              {!f.exists && !unchecked([f], edits) && (
                <span className="warn-text">
                  <Trans>This folder doesn&apos;t exist. Its torrents will be added paused.</Trans>
                </span>
              )}
            </li>
          );
        })}
      </ul>
    </>
  );
}

function Skipped({ summary, list, total, open }: { summary: string; list: readonly RestoreSkip[]; total: number; open?: boolean }) {
  const more = total - list.length;
  return (
    <details className="s-restore-skipped" open={open}>
      <summary>{summary}</summary>
      <ul className="muted s-notes">
        {list.map((s, i) => (
          <li key={i}>
            <bdi>{s.name}</bdi>: {s.reason}
          </li>
        ))}
        {more > 0 && <li>{plural(more, { one: "…and # more", other: "…and # more" })}</li>}
      </ul>
    </details>
  );
}

/** How far a restore is, or how it went. */
export function RestoreResult({ status }: { status: RestoreStatus }) {
  if (status.running) {
    return (
      <SettingCard title={t`Restoring a backup`}>
        <p role="status">
          {status.total > 0 ? (
            <Trans>
              {ph({ done: status.done })} of {ph({ total: status.total })} torrents done
            </Trans>
          ) : (
            <Trans>Starting…</Trans>
          )}
        </p>
      </SettingCard>
    );
  }
  const more = status.more.filter((m) => m.added > 0).map((m) => amount(m.kind, m.added));
  const others = status.settingsRestored || status.rulesAdded + status.usersAdded + status.pluginsInstalled + status.pluginsRestored + more.length + status.problems.length > 0;
  return (
    <SettingCard title={status.error ? t`The restore didn't finish` : t`The backup was restored`}>
      <div className="s-status">
        {status.error && <p className="error-text">{said(status.error)}</p>}
        <p role="status">
          {(status.added > 0 || !others) && plural(status.added, { one: "Added # torrent.", other: "Added # torrents." })}{" "}
          {status.settingsRestored && <Trans>The settings were replaced with the ones in the backup.</Trans>}{" "}
          {status.rulesAdded > 0 && plural(status.rulesAdded, { one: "Added # automation rule, turned off.", other: "Added # automation rules, turned off." })}{" "}
          {status.usersAdded > 0 && plural(status.usersAdded, { one: "Added # user.", other: "Added # users." })}{" "}
          {status.pluginsInstalled > 0 &&
            plural(status.pluginsInstalled, { one: "Installed # plugin. Approve it on the Plugins page to run it.", other: "Installed # plugins. Approve them on the Plugins page to run them." })}{" "}
          {status.pluginsRestored > 0 && plural(status.pluginsRestored, { one: "Restored the settings or data of # plugin.", other: "Restored the settings or data of # plugins." })}{" "}
          {more.length > 0 && <Trans>Also restored: {ph({ what: listAnd(more) })}.</Trans>}
        </p>
        {status.withoutPasskeys > 0 && (
          <Note tone="warn">
            {plural(status.withoutPasskeys, {
              one: "# torrent is paused because its tracker passkey wasn't in the backup. Enter the passkey in Settings → Tracker passkeys, then resume it.",
              other: "# torrents are paused because their tracker passkeys weren't in the backup. Enter the passkeys in Settings → Tracker passkeys, then resume them.",
            })}
          </Note>
        )}
        {status.withoutFiles > 0 && (
          <p>
            {plural(status.withoutFiles, {
              one: "# torrent is paused because its files are missing or have changed since the backup. Make sure the original files are in place before resuming it, or apitorrent will download them again.",
              other: "# torrents are paused because their files are missing or have changed since the backup. Make sure the original files are in place before resuming them, or apitorrent will download them again.",
            })}
          </p>
        )}
        {status.skippedTotal > 0 && (
          <Skipped summary={plural(status.skippedTotal, { one: "# torrent wasn't added", other: "# torrents weren't added" })} list={status.skipped} total={status.skippedTotal} />
        )}
        {status.problems.length > 0 && (
          <Skipped
            summary={plural(status.problems.length, { one: "# item needs your attention", other: "# items need your attention" })}
            list={status.problems}
            total={status.problems.length}
            open
          />
        )}
      </div>
    </SettingCard>
  );
}
