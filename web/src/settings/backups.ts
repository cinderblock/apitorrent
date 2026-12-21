// What the backups card works out from the server's answers.

import type { FolderMapping } from "../api/generated/FolderMapping";
import type { RestoreFolder } from "../api/generated/RestoreFolder";
import type { Settings } from "../api/generated/Settings";
import { SECTIONS } from "./model";

type Edits = Readonly<Record<string, string>>;

/** The folders that are at another place here. */
export function mappingsOf(folders: readonly RestoreFolder[], edits: Edits): FolderMapping[] {
  return folders.flatMap((f) => {
    const to = (edits[f.from] ?? f.to).trim();
    return to === "" || to === f.from ? [] : [{ from: f.from, to }];
  });
}

/** Whether places were typed that the server hasn't looked at yet. */
export function unchecked(folders: readonly RestoreFolder[], edits: Edits): boolean {
  return folders.some((f) => {
    // An empty box is the backup's own place.
    const to = edits[f.from] === undefined ? f.to : edits[f.from]!.trim() || f.from;
    return to !== f.to;
  });
}

/** The page's sections that these `Settings` are in, in its order; then any it doesn't know. */
export function settingsSections(names: readonly string[]): string[] {
  const titles = SECTIONS.filter((s) => s.fields.some((f) => names.includes(f))).map((s) => s.title);
  const known = new Set<string>(SECTIONS.flatMap((s): (keyof Settings)[] => [...s.fields]));
  return [...titles, ...names.filter((n) => !known.has(n))];
}
