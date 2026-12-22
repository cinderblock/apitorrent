// What restoring a backup would do, the choice of what to restore of it, and how it went.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import type { FolderMapping } from "../api/generated/FolderMapping";
import type { RestorePreview } from "../api/generated/RestorePreview";
import type { RestoreRequest } from "../api/generated/RestoreRequest";
import type { RestoreSkip } from "../api/generated/RestoreSkip";
import type { RestoreStatus } from "../api/generated/RestoreStatus";
import { ServerFolderField } from "../components/ServerFolders";
import { formatDateTime } from "../format";
import { listAnd } from "../i18n/list";
import { mappingsOf, settingsSections, unchecked } from "./backups";
import { Note, SettingCard } from "./controls";

export function RestoreView({
  preview,
  busy,
  unsaved,
  onLook,
  onRestore,
  onCancel,
}: {
  preview: RestorePreview;
  busy: boolean;
  /** The page has changes that restored settings would undo. */
  unsaved: boolean;
  /** Ask again what would happen, with folders at other places or with the settings. */
  onLook: (folders: FolderMapping[], settings: boolean) => void;
  onRestore: (req: RestoreRequest) => void;
  onCancel: () => void;
}) {
  const [torrents, setTorrents] = useState(true);
  // Paused at first if they could use a network interface here that they were kept from.
  const [paused, setPaused] = useState(preview.networks.length > 0);
  const [settings, setSettings] = useState(false);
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
  const madeAt = formatDateTime(preview.createdAt);
  return (
    <SettingCard
      title={t`Restore a backup`}
      description={t`Made ${madeAt} by apitorrent ${ph({ version: preview.version })}. Restoring never removes torrents or spaces, and never changes your downloaded files. Settings and existing spaces are replaced only if you choose that below.`}
    >
      <div className="s-status s-restore">
        <label className="check">
          <input type="checkbox" checked={add} disabled={busy || !canAdd} onChange={(e) => setTorrents(e.target.checked)} />
          <span>
            {preview.toAdd > 0
              ? plural(preview.toAdd, { one: "Add # torrent", other: "Add # torrents" })
              : newSpaces.length > 0
                ? plural(newSpaces.length, { one: "Add # space", other: "Add # spaces" })
                : t`No torrents to add`}{" "}
            <span className="muted">
              {plural(preview.torrents, { one: "The backup has # torrent.", other: "The backup has # torrents." })}
              {preview.here > 0 && ` ${plural(preview.here, { one: "# is already on this server and stays as it is.", other: "# are already on this server and stay as they are." })}`}
            </span>
          </span>
        </label>
        {add && (
          <div className="s-restore-part">
            {newSpaces.length > 0 && (
              <p>{plural(newSpaces.length, { one: `Creates the space ${ph({ spaces: listAnd(newSpaces) })}.`, other: `Creates the spaces ${ph({ spaces: listAnd(newSpaces) })}.` })}</p>
            )}
            {preview.withoutFiles > 0 && (
              <p>
                {plural(preview.withoutFiles, {
                  one: "# torrent will be added paused because its files are missing or have changed since the backup. If the files moved, enter their new folder below. Otherwise, put them back before resuming, or apitorrent will download them again.",
                  other: "# torrents will be added paused because their files are missing or have changed since the backup. If the files moved, enter their new folders below. Otherwise, put them back before resuming, or apitorrent will download them again.",
                })}
              </p>
            )}
            <Folders preview={preview} edits={edits} busy={busy} onEdit={(from, to) => setEdits({ ...edits, [from]: to })} />
            {look && (
              <div>
                <button type="button" disabled={busy} onClick={() => onLook(folders, replace)}>
                  <Trans>Check folders</Trans>
                </button>
              </div>
            )}
            {preview.networks.length > 0 && (
              <Note tone="warn">
                <Trans>
                  In the backup, torrents use only {ph({ interfaces: listAnd(preview.networks) })}. On this server they can use any network interface. Add them paused, and choose the
                  interfaces in Settings → Network before you resume them.
                </Trans>
              </Note>
            )}
            <label className="check">
              <input type="checkbox" checked={paused} disabled={busy} onChange={(e) => setPaused(e.target.checked)} />
              <span>
                <Trans>Add them all paused</Trans>
              </span>
            </label>
          </div>
        )}
        {preview.skippedTotal > 0 && (
          <Skipped summary={plural(preview.skippedTotal, { one: "# torrent can't be added", other: "# torrents can't be added" })} list={preview.skipped} total={preview.skippedTotal} open={preview.toAdd === 0} />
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
            <Trans>Replace the settings with the ones in the backup</Trans>{" "}
            <span className="muted">{canReplace ? <Changes settings={preview.settings} spaces={changedSpaces} /> : <Trans>They already match.</Trans>}</span>
          </span>
        </label>
        {replace && unsaved && (
          <p className="error-text">
            <Trans>Save or discard your changes on this page first.</Trans>
          </p>
        )}
        <div className="s-inline">
          <button
            type="button"
            className="primary"
            disabled={busy || (add && look) || (!adds && !replace) || (replace && unsaved)}
            onClick={() => onRestore({ token: preview.token, folders: mappingsOf(preview.folders, add ? edits : {}), torrents: adds, paused, settings: replace })}
          >
            <Trans>Restore</Trans>
          </button>
          <button type="button" onClick={onCancel}>
            <Trans>Cancel</Trans>
          </button>
          {add && look && (
            <span className="muted">
              <Trans>Choose “Check folders” before restoring.</Trans>
            </span>
          )}
        </div>
      </div>
    </SettingCard>
  );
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
                <span className="error-text">
                  <Trans>This folder doesn&apos;t exist.</Trans>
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
            {s.name}: {s.reason}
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
  return (
    <SettingCard title={status.error ? t`The restore stopped` : t`The backup was restored`}>
      <div className="s-status">
        {status.error && <p className="error-text">{status.error}</p>}
        <p role="status">
          {plural(status.added, { one: "Added # torrent.", other: "Added # torrents." })}{" "}
          {status.settingsRestored && <Trans>The settings were replaced with the ones in the backup.</Trans>}
        </p>
        {status.withoutFiles > 0 && (
          <p>
            {plural(status.withoutFiles, {
              one: "# torrent is paused because its files are missing or have changed since the backup. Put the files back before you resume it, or apitorrent will download them again.",
              other: "# torrents are paused because their files are missing or have changed since the backup. Put the files back before you resume them, or apitorrent will download them again.",
            })}
          </p>
        )}
        {status.skippedTotal > 0 && (
          <Skipped summary={plural(status.skippedTotal, { one: "# torrent wasn't added", other: "# torrents weren't added" })} list={status.skipped} total={status.skippedTotal} />
        )}
      </div>
    </SettingCard>
  );
}
