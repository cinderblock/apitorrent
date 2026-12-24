// The backup settings' limits and checks: the server's own (`apitorrent_core::backup`).

import { t } from "@lingui/core/macro";

import type { BackupSettings } from "../api/generated/BackupSettings";
import { isFullPath } from "../components/fileSettings";

export const MAX_BACKUP_DAYS = 365;
export const MAX_BACKUPS = 1000;
export const MIN_PASSPHRASE = 8;

/** What is wrong with a passphrase that was typed. */
export function passphraseProblem(passphrase: string): string | null {
  // As the server counts: characters, not UTF-16 units.
  return [...passphrase].length < MIN_PASSPHRASE ? t`The passphrase must have at least ${MIN_PASSPHRASE} characters.` : null;
}

export function backupProblem(b: BackupSettings): string | null {
  if (b.keep < 1) return t`Keep at least one automatic backup.`;
  if (b.passphrase) {
    const problem = passphraseProblem(b.passphrase);
    if (problem) return problem;
  } else if (b.encrypt && (b.passphrase === "" || !b.passphraseSet)) {
    return t`Enter a passphrase to encrypt automatic backups.`;
  }
  const folder = b.folder.trim();
  return folder !== "" && !isFullPath(folder) ? t`The backup folder must be a full path: ${folder}` : null;
}
