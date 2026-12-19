import { t } from "@lingui/core/macro";

import type { MemoryUsage } from "../api/generated/MemoryUsage";
import type { SpaceMemory } from "../api/generated/SpaceMemory";
import { formatBytes } from "../format";

/** What the memory segment shows: the whole process, or the page's space. */
export type MemoryMode = "all" | "space";

const MODE_KEY = "apitorrent.memoryMode";

/** How many spaces the hover lists before it adds up the rest. */
const LISTED = 10;

export function loadMemoryMode(): MemoryMode {
  try {
    return localStorage.getItem(MODE_KEY) === "space" ? "space" : "all";
  } catch {
    return "all";
  }
}

export function saveMemoryMode(mode: MemoryMode): void {
  try {
    localStorage.setItem(MODE_KEY, mode);
  } catch {
    // Storage blocked: the mode lasts until the page reloads.
  }
}

/** Whether a click has anything to switch to: only with several spaces. */
export function canSwitch(m: MemoryUsage): boolean {
  return m.spaces.length > 1;
}

/** The mode in use: with one space the segment always shows the whole process. */
export function effectiveMode(m: MemoryUsage, mode: MemoryMode): MemoryMode {
  return canSwitch(m) ? mode : "all";
}

export function spaceTotal(s: SpaceMemory): number {
  return s.pieces + s.metadata;
}

function processText(m: MemoryUsage): string {
  return m.process === null ? t`unavailable` : formatBytes(m.process);
}

/** The segment's text. The server lists the page's space first. */
export function memoryText(m: MemoryUsage, mode: MemoryMode): string {
  const here = m.spaces[0];
  if (effectiveMode(m, mode) === "space" && here) return t`Memory in ${{ name: here.name }} ${{ bytes: formatBytes(spaceTotal(here)) }}`;
  return t`Memory ${{ bytes: processText(m) }}`;
}

/** What a click switches to, in words. */
export function otherModeName(m: MemoryUsage, mode: MemoryMode): string {
  return mode === "all" ? m.spaces[0] ? t`only ${{ space: m.spaces[0].name }}` : t`only this space` : t`all of apitorrent`;
}

export type MemoryRow = {
  key: string;
  name: string;
  pieces: number;
  metadata: number;
  /** The page's space. */
  here: boolean;
};

/** One row per space, the page's first; past `LISTED`, the smallest are added up in one. */
export function memoryRows(spaces: SpaceMemory[]): MemoryRow[] {
  const listed = spaces.length > LISTED ? spaces.slice(0, LISTED - 1) : spaces;
  const rest = spaces.slice(listed.length);
  const rows = listed.map((s, i) => ({
    key: String(s.id),
    name: s.name,
    pieces: s.pieces,
    metadata: s.metadata,
    here: i === 0,
  }));
  if (rest.length > 0) {
    rows.push({
      key: "rest",
      name: t`${{ count: rest.length }} more spaces`,
      pieces: rest.reduce((n, s) => n + s.pieces, 0),
      metadata: rest.reduce((n, s) => n + s.metadata, 0),
      here: false,
    });
  }
  return rows;
}
