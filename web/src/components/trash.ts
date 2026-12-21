// What a trash is called, what the server offers, and what came of using it. No React here.

import { plural, t } from "@lingui/core/macro";

import { api } from "../api/client";
import type { TrashItem } from "../api/generated/TrashItem";
import type { TrashReport } from "../api/generated/TrashReport";

/** What becomes of a removed torrent's files. */
export type RemovedFiles = "keep" | "trash" | "delete";

/** How the server's trash can be used: `null` when it has none (an older server). */
export type TrashOffer = { byDefault: boolean; system: boolean } | null;

export async function trashOffer(): Promise<TrashOffer> {
  const { capabilities } = await api.info();
  if (!capabilities.includes("trash")) return null;
  const settings = await api.settings();
  return { byDefault: settings.trash.byDefault, system: capabilities.includes("system-trash") };
}

/** "Move to trash", or what the system calls it (`system`: files go to the system's own). */
export function toTrashLabel(system: boolean, userAgent = navigator.userAgent): string {
  return system && userAgent.includes("Windows") ? t`Move to Recycle Bin` : t`Move to trash`;
}

export function trashTotals(items: readonly TrashItem[]): { files: number; bytes: number; frees: number } {
  return items.reduce((n, i) => ({ files: n.files + i.files, bytes: n.bytes + i.bytes, frees: n.frees + i.frees }), {
    files: 0,
    bytes: 0,
    frees: 0,
  });
}

/** What couldn't be done, or `null` when everything was. */
export function trashProblems(report: TrashReport): string | null {
  const [first] = report.problems;
  if (first === undefined) return null;
  const more = report.problems.length - 1;
  return more === 0 ? first : `${first} ${plural(more, { one: "(and # more problem)", other: "(and # more problems)" })}`;
}
