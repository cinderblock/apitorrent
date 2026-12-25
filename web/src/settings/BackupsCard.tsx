// Settings → Files → Backups (server admins): when they are made and where they go (saved with
// the page's Save bar), the ones on the server, and restoring one. Opening a backup changes
// nothing: it says what restoring would do, and asks (`RestoreBackup.tsx`).

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useRef, useState } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, authApi, backupApi, backupPath, backupUploadPath } from "../api/client";
import type { AuthStatus } from "../api/generated/AuthStatus";
import type { BackupFile } from "../api/generated/BackupFile";
import type { Backups } from "../api/generated/Backups";
import type { MakeBackupRequest } from "../api/generated/MakeBackupRequest";
import type { OpenedBackup } from "../api/generated/OpenedBackup";
import { Cancelled, withReauth } from "../auth/flow";
import { ReauthDialog } from "../auth/ReauthDialog";
import { ServerFolderField } from "../components/ServerFolders";
import { desktop, isDesktop } from "../desktop/bridge";
import { formatBytes, formatDateTime } from "../format";
import { MAX_BACKUP_DAYS, MAX_BACKUPS } from "./backupSettings";
import { AmountInput, Empty, Note, SettingCard, SettingRow, ToggleRow } from "./controls";
import { MakeBackup } from "./MakeBackup";
import { PassphraseInput } from "./PassphraseInput";
import { RestoreResult, RestoreView, UnlockView } from "./RestoreBackup";
import type { DraftProps } from "./ServerSections";

const POLL_MS = 1000;

function message(e: unknown): string {
  return e instanceof ApiRequestError || e instanceof Error ? e.message : String(e);
}

export function BackupsCard({ draft, update, saved, reload }: DraftProps) {
  const [now, setNow] = useState<Backups | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [opened, setOpened] = useState<OpenedBackup | null>(null);
  const [reauth, setReauth] = useState<{ status: AuthStatus; resolve: () => void; reject: (e: unknown) => void } | null>(null);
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

  async function confirmIdentity() {
    const status = await authApi.status();
    await new Promise<void>((resolve, reject) => setReauth({ status, resolve, reject }));
  }

  async function act(f: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      if (!(e instanceof Cancelled)) setError(message(e));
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
        description={t`A backup is one file with this server's torrents (progress, labels, tags, and limits), spaces, and settings. It also has your users and their sessions, automation rules, plugins, and everything else the server keeps. It doesn't include downloaded files, the server's HTTPS certificate, or its SSH keys.`}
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
        {(draft.backup.everyDays > 0 || draft.backup.encrypt) && (
          <ToggleRow
            label={t`Encrypt automatic backups`}
            description={t`Restoring them needs the passphrase. If you lose it, nobody can open them, so keep a copy somewhere other than this server.`}
            checked={draft.backup.encrypt}
            onChange={(encrypt) => set({ encrypt })}
          >
            <SettingRow
              label={t`Passphrase`}
              description={t`Saved on this server, but never shown again or included in a backup. Changing it doesn't change the backups you already have.`}
              htmlFor="s-backup-passphrase"
            >
              <PassphraseInput
                id="s-backup-passphrase"
                value={draft.backup.passphrase ?? ""}
                placeholder={draft.backup.passphraseSet ? t`Leave blank to keep the saved passphrase` : undefined}
                onChange={(passphrase) => set({ passphrase: passphrase === "" ? undefined : passphrase })}
              />
            </SettingRow>
          </ToggleRow>
        )}
        {draft.backup.everyDays > 0 && (
          <>
            <ToggleRow
              label={t`Include the trash list in automatic backups`}
              description={t`The list of what's in the trash, not the files.`}
              checked={draft.backup.includeTrash}
              onChange={(includeTrash) => set({ includeTrash })}
            />
            <ToggleRow
              label={t`Include the sign-in log in automatic backups`}
              description={t`Who signed in, when, and from which IP address.`}
              checked={draft.backup.includeSignInLog}
              onChange={(includeSignInLog) => set({ includeSignInLog })}
            />
          </>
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
          <Trans>
            A backup contains your tracker passkeys, passwords and tokens for proxies, Usenet, and other servers, archive passwords, private keys, plugin settings and data, and hashes
            (one-way copies) of your users&apos; passwords, sessions, and API tokens. Encrypt it, or store it as safely as you would a password. When you make a backup by hand, you can
            also leave these out.
          </Trans>
        </Note>
        <BackupList
          now={now}
          busy={busy || working}
          folderChanged={draft.backup.folder.trim() !== saved.backup.folder}
          encryptionChanged={draft.backup.encrypt !== saved.backup.encrypt || draft.backup.passphrase !== undefined}
          encrypt={saved.backup.encrypt}
          passphraseSet={saved.backup.passphraseSet}
          includeTrash={saved.backup.includeTrash}
          includeSignInLog={saved.backup.includeSignInLog}
          onMake={(req) => void act(() => backupApi.make(req))}
          onRestoreFile={(file) => void act(async () => setOpened(await backupApi.upload(file)))}
          onRestorePicked={() =>
            void act(async () => {
              const picked = await desktop.openBackup(backupUploadPath());
              if (picked) setOpened(picked);
            })
          }
          onRestore={(name) => void act(async () => setOpened(await backupApi.open(name)))}
          onSave={(name) => void act(async () => void (await desktop.saveBackup(backupPath(name))))}
          onDelete={(name) => void act(() => backupApi.remove(name))}
        />
        {error && !(opened && !restoring) && <p className="error-text">{said(error)}</p>}
      </SettingCard>
      {opened && !opened.preview && !restoring && (
        <UnlockView
          busy={busy}
          onUnlock={(passphrase) => void act(async () => setOpened(await backupApi.unlock({ token: opened.token, passphrase })))}
          onCancel={() => setOpened(null)}
          error={error}
        />
      )}
      {opened?.preview && !restoring && (
        <RestoreView
          key={opened.token}
          preview={opened.preview}
          busy={busy}
          unsaved={JSON.stringify(draft) !== JSON.stringify(saved)}
          onLook={(folders, settings) => void act(async () => setOpened({ token: opened.token, preview: await backupApi.preview({ token: opened.token, folders, settings }) }))}
          onRestore={(req) =>
            void act(async () => {
              await withReauth(() => backupApi.restore(req), confirmIdentity);
              setOpened(null);
            })
          }
          onCancel={() => setOpened(null)}
          error={error}
        />
      )}
      {now?.restore && (restoring || !opened) && <RestoreResult status={now.restore} />}
      {reauth && (
        <ReauthDialog
          status={reauth.status}
          reason={t`Sign in again to restore users, sessions, API tokens, or the sign-in log.`}
          onDone={() => {
            reauth.resolve();
            setReauth(null);
          }}
          onCancel={() => {
            reauth.reject(new Cancelled());
            setReauth(null);
          }}
        />
      )}
    </>
  );
}

export function BackupList({
  now,
  busy,
  folderChanged,
  encryptionChanged,
  encrypt,
  passphraseSet,
  includeTrash,
  includeSignInLog,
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
  /** The same for whether backups are encrypted, and with what. */
  encryptionChanged: boolean;
  /** Automatic backups are encrypted, so one made by hand starts out that way too. */
  encrypt: boolean;
  /** The server has a passphrase saved. */
  passphraseSet: boolean;
  /** What automatic backups have. */
  includeTrash: boolean;
  includeSignInLog: boolean;
  onMake: (req: MakeBackupRequest) => void;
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
  const [choosing, setChoosing] = useState(false);
  const cannot = busy || now === null || folderChanged || encryptionChanged;
  return (
    <>
      <div className="s-status">
        <div className="s-inline">
          <button type="button" disabled={cannot} aria-expanded={choosing} onClick={() => setChoosing(!choosing)}>
            <Trans>Back up now…</Trans>
          </button>
          <button type="button" disabled={busy || now === null} onClick={() => (isDesktop() ? onRestorePicked() : input.current?.click())}>
            <Trans>Restore from a file…</Trans>
          </button>
          <input
            ref={input}
            type="file"
            accept=".zip,.age,application/zip"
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
        {encryptionChanged && !folderChanged && (
          <p className="muted">
            <Trans>Save your changes first, so that the backup uses the new encryption settings.</Trans>
          </p>
        )}
        {choosing && (
          <MakeBackup
            encrypt={encrypt}
            passphraseSet={passphraseSet}
            includeTrash={includeTrash}
            includeSignInLog={includeSignInLog}
            busy={cannot}
            onMake={(req) => {
              setChoosing(false);
              onMake(req);
            }}
            onCancel={() => setChoosing(false)}
          />
        )}
        {now?.error && <p className="error-text">{said(now.error)}</p>}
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
  const about = [
    formatBytes(file.bytes),
    file.automatic && t`automatic`,
    file.encrypted && t`encrypted`,
    file.withoutSecrets && t`without passwords and tracker passkeys`,
  ].filter((s) => s !== false);
  return (
    <li>
      <div className="s-list-main">
        <span>{formatDateTime(file.createdAt)}</span>
        <span className="muted">{about.join(" · ")}</span>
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
