// The backup settings' limits and checks: the server's own (`apitorrent_core::backup`).

import { t } from "@lingui/core/macro";

import type { BackupSettings } from "../api/generated/BackupSettings";
import { isFullPath } from "../components/fileSettings";

export const MAX_BACKUP_DAYS = 365;
export const MAX_BACKUPS = 1000;

export function backupProblem(b: BackupSettings): string | null {
  if (b.keep < 1) return t`Keep at least one automatic backup.`;
  const folder = b.folder.trim();
  return folder !== "" && !isFullPath(folder) ? t`The backup folder must be a full path: ${folder}` : null;
}
