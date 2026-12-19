// Watch folders: the checks the daemon makes before saving them, and the words for how they
// are doing. No React here.

import { t } from "@lingui/core/macro";

import type { WatchFolder } from "../api/generated/WatchFolder";
import type { WatchedState } from "../api/generated/WatchedState";
import { isFullPath, moveProblems, trimMove } from "../components/fileSettings";

/** A new one, as the server would fill it in. */
export function newWatchFolder(space: number): WatchFolder {
  return { path: "", enabled: true, space, options: { unwantedPolicy: "hold" }, after: "rename" };
}

/** What the daemon would refuse (`Core::check_watch_folders`), said plainly. */
export function watchFolderProblems(folders: readonly WatchFolder[]): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  folders.forEach((f, i) => {
    const path = f.path.trim();
    const name = path || t`Watch folder ${{ number: i + 1 }}`;
    if (path === "") out.push(t`Watch folder ${{ number: i + 1 }} needs a path.`);
    else if (!isFullPath(path)) out.push(t`The watch folder must be a full path: ${path}`);
    else if (seen.has(path)) out.push(t`${path} is watched more than once.`);
    seen.add(path);
    const to = (f.options.savePath ?? "").trim();
    if (to !== "" && !isFullPath(to)) out.push(`${name}: ${t`The download folder must be a full path: ${to}`}`);
    if (f.options.moveCompleted) {
      for (const p of moveProblems(f.options.moveCompleted)) out.push(`${name}: ${p}`);
    }
  });
  return out;
}

/** A watch folder as it is sent: its texts trimmed, and empty ones left out. */
export function trimWatchFolder(f: WatchFolder): WatchFolder {
  const { savePath, label, moveCompleted, ...rest } = f.options;
  const to = savePath?.trim();
  const named = label?.trim();
  return {
    ...f,
    path: f.path.trim(),
    options: {
      ...(to ? { savePath: to } : {}),
      ...(named ? { label: named } : {}),
      ...rest,
      ...(moveCompleted ? { moveCompleted: trimMove(moveCompleted) } : {}),
    },
  };
}

export const WATCHED_WORDS: Record<WatchedState, string> = {
  added: t`Added`,
  alreadyHere: t`Already added`,
  failed: t`Not a valid torrent or magnet link`,
  retrying: t`Not added yet, trying again`,
};
