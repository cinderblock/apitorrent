// Settings → Library: words for dedupe and library-folder status.

import { plural, t } from "@lingui/core/macro";

import type { DedupeStatus } from "../api/generated/DedupeStatus";
import type { LibraryFolder } from "../api/generated/LibraryFolder";
import { formatBytes } from "../format";
import { formatPercentage } from "../i18n/format";

/** What the last dedupe pass found: the space that merging would free, or that there is none. */
export function dedupeFinding(s: DedupeStatus): string {
  if (s.lastPassAt === null && !s.running) return t`Not checked yet.`;
  if (s.reclaimableBytes === 0) {
    return s.pendingHashBytes > 0
      ? t`No identical copies to merge (${{ size: formatBytes(s.pendingHashBytes) }} still to read).`
      : t`No identical copies to merge.`;
  }
  const copies = plural(s.reclaimableFiles, { one: "# identical copy", other: "# identical copies" });
  const sets = plural(s.groups, { one: "# set", other: "# sets" });
  const size = formatBytes(s.reclaimableBytes);
  return s.mode === "on" ? t`${copies} in ${sets}: merging them will free ${size}.` : t`${copies} in ${sets}: merging them would free ${size}.`;
}

/** Copies of imported torrents that only "Deduplicate now" merges, in a line; null if none. */
export function dedupeHeld(s: DedupeStatus): string | null {
  if (s.heldFiles === 0) return null;
  const size = formatBytes(s.heldBytes);
  return plural(s.heldFiles, {
    one: `# copy (${size}) belongs to torrents imported from another client, which may still be running them, so it is only merged when you press Deduplicate now.`,
    other: `# copies (${size}) belong to torrents imported from another client, which may still be running them, so they are only merged when you press Deduplicate now.`,
  });
}

/** What dedupe has freed over the instance's life. */
export function dedupeSaved(s: DedupeStatus): string | null {
  if (s.reclaimedFiles === 0) return null;
  return t`Freed ${{ size: formatBytes(s.reclaimedBytes) }} so far by linking ${plural({ copies: s.reclaimedFiles }, { one: "# copy", other: "# copies" })}.`;
}

/** A folder's walk and fingerprinting progress, in a line. */
export function folderProgress(f: LibraryFolder): string {
  if (f.error) return t`Can't be read: ${{ error: f.error }}`;
  if (f.scanning) return f.lastScanAt === null ? t`Looking for files…` : t`Looking for changes… ${plural({ files: f.files }, { one: "# file", other: "# files" })} so far.`;
  if (f.lastScanAt === null) return t`Waiting to be walked.`;
  if (f.files === 0) return t`No files.`;
  const files = plural(f.files, { one: "# file", other: "# files" });
  const size = formatBytes(f.bytes);
  if (f.hashedFiles >= f.files) return t`${files}, ${size}, all fingerprinted.`;
  const percent = formatPercentage(f.bytes > 0 ? Math.floor((f.hashedBytes / f.bytes) * 100) : 0);
  return t`${files}, ${size}; ${percent} fingerprinted (${plural({ hashedFiles: f.hashedFiles }, { one: "# file", other: "# files" })}).`;
}

/** A path typed for a new folder: trimmed, and plausibly absolute (Unix, a drive, or UNC). */
export function folderPathProblem(path: string): string | null {
  const p = path.trim();
  if (p === "") return t`Enter a folder on the server.`;
  if (!/^(\/|[A-Za-z]:[\\/]|\\\\)/.test(p)) return t`Use the folder's full path on the server.`;
  return null;
}
