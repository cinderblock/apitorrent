// Settings → Files → Backups (server admins): when they are made and where they go (saved with
// the page's Save bar), the ones on the server, and restoring one. Opening a backup changes
// nothing: it says what restoring would do, and asks (`RestoreBackup.tsx`).

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState } from "react";

import { ApiRequestError, backupApi, backupPath, backupUploadPath } from "../api/client";
import type { BackupFile } from "../api/generated/BackupFile";
import type { Backups } from "../api/generated/Backups";
import type { RestorePreview } from "../api/generated/RestorePreview";
import { ServerFolderField } from "../components/ServerFolders";
import { desktop, isDesktop } from "../desktop/bridge";
import { formatBytes, formatDateTime } from "../format";
import { MAX_BACKUP_DAYS, MAX_BACKUPS } from "./backupSettings";
import { AmountInput, Empty, Note, SettingCard, SettingRow } from "./controls";
import { RestoreResult, RestoreView } from "./RestoreBackup";
import type { DraftProps } from "./ServerSections";

const POLL_MS = 1000;

function message(e: unknown): string {
  return e instanceof ApiRequestError || e instanceof Error ? e.message : String(e);
}

export function BackupsCard({ draft, update, saved, reload }: DraftProps) {
  const [now, setNow] = useState<Backups | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [opened, setOpened] = useState<RestorePreview | null>(null);
  const load = useCallback(() => {
    backupApi.status().then(setNow, (e: unknown) => setError(message(e)));
  }, []);
  useEffect(load, [load, saved.backup.folder]);
  const restoring = now?.restore?.running ?? false;
  const working = restoring || (now?.making ?? false);
  useEffect(() => {
    if (!working) return;
    const timer = setInterval(load, POLL_MS);
    return () => clearInterval(timer);
  }, [working, load]);
  // The page's settings are old once the backup's took their place.
  const wasRestoring = useRef(false);
  const replaced = now?.restore?.settingsRestored ?? false;
  useEffect(() => {
    if (wasRestoring.current && !restoring && replaced) reload();
    wasRestoring.current = restoring;
  }, [restoring, replaced, reload]);

  async function act(f: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(message(e));
    } finally {
      load();
      setBusy(false);
    }
  }

  const set = (patch: Partial<typeof draft.backup>) => update({ backup: { ...draft.backup, ...patch } });
  return (
    <>
      <SettingCard
        title={t`Backups`}
        description={t`A backup is one file with this server's torrents (progress, labels, tags, and limits), spaces, and settings. It doesn't include downloaded files, users and their passwords, API tokens, HTTPS certificates, automation rules, or plugins.`}
      >
        <SettingRow label={t`Back up every`} description={t`Leave blank to turn off automatic backups.`} htmlFor="s-backup-days">
          <AmountInput
            id="s-backup-days"
            value={draft.backup.everyDays}
            unit={t`days`}
            placeholder={t`Off`}
            max={MAX_BACKUP_DAYS}
            // The number to keep is hidden while this is off: it mustn't stay blank then.
            onChange={(everyDays) => set({ everyDays, keep: draft.backup.keep || saved.backup.keep })}
          />
        </SettingRow>
        {draft.backup.everyDays > 0 && (
          <SettingRow
            label={t`Automatic backups to keep`}
            description={t`When there are more than this, the oldest automatic backups are deleted first. Backups you make by hand stay until you delete them.`}
            htmlFor="s-backup-keep"
          >
            <AmountInput id="s-backup-keep" value={draft.backup.keep} max={MAX_BACKUPS} onChange={(keep) => set({ keep })} />
          </SettingRow>
        )}
        <SettingRow
          label={t`Backup folder`}
          description={t`A folder on the server. Leave blank to use apitorrent's data folder. A folder on another drive also protects against a drive failure.`}
          htmlFor="s-backup-folder"
          wide
        >
          <ServerFolderField
            id="s-backup-folder"
            className="s-text"
            value={draft.backup.folder}
            placeholder={saved.backup.folder === "" ? now?.folder : undefined}
            spellCheck={false}
            autoComplete="off"
            pickerTitle={t`Backup folder`}
            onChange={(folder) => set({ folder })}
          />
        </SettingRow>
        <Note tone="warn">
          <Trans>A backup contains your tracker passkeys, the proxy password, and the passwords for archives. Store it as safely as you would a password.</Trans>
        </Note>
        <BackupList
          now={now}
          busy={busy || working}
          folderChanged={draft.backup.folder.trim() !== saved.backup.folder}
          onMake={() => void act(() => backupApi.make())}
          onRestoreFile={(file) => void act(async () => setOpened(await backupApi.upload(file)))}
          onRestorePicked={() =>
            void act(async () => {
              const preview = await desktop.openBackup(backupUploadPath());
              if (preview) setOpened(preview);
            })
          }
          onRestore={(name) => void act(async () => setOpened(await backupApi.open(name)))}
          onSave={(name) => void act(async () => void (await desktop.saveBackup(backupPath(name))))}
          onDelete={(name) => void act(() => backupApi.remove(name))}
        />
        {error && !(opened && !restoring) && <p className="error-text">{error}</p>}
      </SettingCard>
      {opened && !restoring && (
        <RestoreView
          key={opened.token}
          preview={opened}
          busy={busy}
          unsaved={JSON.stringify(draft) !== JSON.stringify(saved)}
          onLook={(folders, settings) => void act(async () => setOpened(await backupApi.preview({ token: opened.token, folders, settings })))}
          onRestore={(req) =>
            void act(async () => {
              await backupApi.restore(req);
              setOpened(null);
            })
          }
          onCancel={() => setOpened(null)}
          error={error}
        />
      )}
      {now?.restore && (restoring || !opened) && <RestoreResult status={now.restore} />}
    </>
  );
}

export function BackupList({
  now,
  busy,
  folderChanged,
  onMake,
  onRestoreFile,
  onRestorePicked,
  onRestore,
  onSave,
  onDelete,
}: {
  now: Backups | null;
  busy: boolean;
  /** Another backup folder is chosen, but not saved yet. */
  folderChanged: boolean;
  onMake: () => void;
  /** A file from this device, in a browser. */
  onRestoreFile: (file: File) => void;
  /** The desktop app asks for the file itself. */
  onRestorePicked: () => void;
  onRestore: (name: string) => void;
  /** Only in the desktop app: a browser downloads by itself. */
  onSave: (name: string) => void;
  onDelete: (name: string) => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <div className="s-status">
        <div className="s-inline">
          <button type="button" disabled={busy || now === null || folderChanged} onClick={onMake}>
            <Trans>Back up now</Trans>
          </button>
          <button type="button" disabled={busy || now === null} onClick={() => (isDesktop() ? onRestorePicked() : input.current?.click())}>
            <Trans>Restore from a file…</Trans>
          </button>
          <input
            ref={input}
            type="file"
            accept=".zip,application/zip"
            hidden
            onChange={(e) => {
              const file = e.target.files?.[0];
              if (file) onRestoreFile(file);
              // The same file can be chosen again.
              e.target.value = "";
            }}
          />
          {now?.making && (
            <span className="muted" role="status">
              <Trans>Making a backup…</Trans>
            </span>
          )}
        </div>
        {folderChanged && (
          <p className="muted">
            <Trans>Save your changes first to back up to the new folder.</Trans>
          </p>
        )}
        {now?.error && <p className="error-text">{now.error}</p>}
      </div>
      {now && !now.error && !now.making && now.files.length === 0 && (
        <Empty>
          <Trans>There are no backups yet.</Trans>
        </Empty>
      )}
      {now && now.files.length > 0 && (
        <ul className="s-list">
          {now.files.map((f) => (
            <BackupRow
              key={f.name}
              file={f}
              busy={busy}
              onRestore={() => onRestore(f.name)}
              onSave={() => onSave(f.name)}
              onDelete={() => onDelete(f.name)}
            />
          ))}
        </ul>
      )}
    </>
  );
}

function BackupRow({
  file,
  busy,
  onRestore,
  onSave,
  onDelete,
}: {
  file: BackupFile;
  busy: boolean;
  onRestore: () => void;
  onSave: () => void;
  onDelete: () => void;
}) {
  const [asking, setAsking] = useState(false);
  const size = formatBytes(file.bytes);
  return (
    <li>
      <div className="s-list-main">
        <span>{formatDateTime(file.createdAt)}</span>
        <span className="muted">{file.automatic ? t`${size}, automatic` : size}</span>
      </div>
      <div className="s-list-actions">
        {asking ? (
          <>
            <button
              type="button"
              className="danger"
              disabled={busy}
              onClick={() => {
                setAsking(false);
                onDelete();
              }}
            >
              <Trans>Delete this backup</Trans>
            </button>
            <button type="button" onClick={() => setAsking(false)}>
              <Trans>Cancel</Trans>
            </button>
          </>
        ) : (
          <>
            <button type="button" disabled={busy} onClick={onRestore}>
              <Trans>Restore…</Trans>
            </button>
            {isDesktop() ? (
              <button type="button" disabled={busy} onClick={onSave}>
                <Trans context="save the file here">Download</Trans>
              </button>
            ) : (
              <a className="button-link" href={backupPath(file.name)} download={file.name}>
                <Trans context="save the file here">Download</Trans>
              </a>
            )}
            <button type="button" disabled={busy} onClick={() => setAsking(true)}>
              <Trans>Delete…</Trans>
            </button>
          </>
        )}
      </div>
    </li>
  );
}
