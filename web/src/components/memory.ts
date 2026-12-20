import { t } from "@lingui/core/macro";

import type { MemoryKind } from "../api/generated/MemoryKind";
import type { MemoryPart } from "../api/generated/MemoryPart";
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

export function spaceTotal(s: SpaceFigures): number {
  return s.pieces + s.metadata + s.torrents + s.connections + s.plugins;
}

function processText(m: MemoryUsage): string {
  return m.process === null ? t`unavailable` : formatBytes(m.process);
}

/** The segment's text. The server lists the page's space first. */
export function memoryText(m: MemoryUsage, mode: MemoryMode): string {
  const here = m.spaces[0];
  if (effectiveMode(m, mode) === "space" && here) return t`Memory ${{ bytes: formatBytes(spaceTotal(here)) }} (${{ space: here.name }})`;
  return t`Memory ${{ bytes: processText(m) }}`;
}

/** What a click switches to, in words. */
export function otherModeName(m: MemoryUsage, mode: MemoryMode): string {
  return mode === "all" ? m.spaces[0] ? t`only ${{ space: m.spaces[0].name }}` : t`only this space` : t`all of apitorrent`;
}

/** A space's figures, as the hover's columns show them. */
export type SpaceFigures = Pick<SpaceMemory, "pieces" | "metadata" | "torrents" | "connections" | "plugins">;

export type MemoryRow = SpaceFigures & {
  key: string;
  name: string;
  /** The page's space. */
  here: boolean;
};

const FIGURES = ["pieces", "metadata", "torrents", "connections", "plugins"] as const;
export type SpaceColumn = (typeof FIGURES)[number];

function figures(s: SpaceFigures): SpaceFigures {
  return { pieces: s.pieces, metadata: s.metadata, torrents: s.torrents, connections: s.connections, plugins: s.plugins };
}

function sum(spaces: SpaceFigures[]): SpaceFigures {
  const out = { pieces: 0, metadata: 0, torrents: 0, connections: 0, plugins: 0 };
  for (const s of spaces) for (const f of FIGURES) out[f] += s[f];
  return out;
}

/** One row per space, the page's first; past `LISTED`, the smallest are added up in one. */
export function memoryRows(spaces: SpaceMemory[]): MemoryRow[] {
  const listed = spaces.length > LISTED ? spaces.slice(0, LISTED - 1) : spaces;
  const rest = spaces.slice(listed.length);
  const rows: MemoryRow[] = listed.map((s, i) => ({ key: String(s.id), name: s.name, here: i === 0, ...figures(s) }));
  if (rest.length > 0) {
    rows.push({ key: "rest", name: t`${{ count: rest.length }} more spaces`, here: false, ...sum(rest) });
  }
  return rows;
}

/** The columns worth showing: metadata and torrents always, the others where a space has any. */
export function spaceColumns(rows: SpaceFigures[]): SpaceColumn[] {
  return FIGURES.filter((f) => f === "metadata" || f === "torrents" || rows.some((r) => r[f] > 0));
}

export function columnName(c: SpaceColumn): string {
  switch (c) {
    case "pieces":
      return t`Pieces`;
    case "metadata":
      return t`Metadata`;
    case "torrents":
      return t`State`;
    case "connections":
      return t`Peers`;
    case "plugins":
      return t`Plugins`;
  }
}

/** The groups the bar splits the process into, each with its own colour, in the bar's order. */
export type MemoryGroup = "spaces" | "plugins" | "server" | "allocator" | "program";

function groupOf(kind: MemoryKind): MemoryGroup {
  if (kind === "otherSpaces") return "spaces";
  if (kind === "plugins") return "plugins";
  if (kind === "allocator") return "allocator";
  if (kind === "program" || kind === "unmeasured") return "program";
  return "server";
}

export type BarPart = { group: MemoryGroup; bytes: number };

/**
 * The process split into the bar's groups. The spaces' share is what the server's parts
 * leave: their figures count shared memory in each, the process holds it once.
 */
export function barParts(m: MemoryUsage): BarPart[] {
  if (m.process === null || m.server.length === 0) return [];
  const bytes: Record<MemoryGroup, number> = { spaces: 0, plugins: 0, server: 0, allocator: 0, program: 0 };
  for (const p of m.server) bytes[groupOf(p.kind)] += p.bytes;
  const parts = m.server.filter((p) => p.kind !== "otherSpaces").reduce((n, p) => n + p.bytes, 0);
  bytes.spaces = Math.max(0, m.process - parts);
  const order: MemoryGroup[] = ["spaces", "plugins", "server", "allocator", "program"];
  return order.map((group) => ({ group, bytes: bytes[group] })).filter((p) => p.bytes > 0);
}

export function groupName(g: MemoryGroup, m: MemoryUsage): string {
  switch (g) {
    case "spaces":
      return m.spaces.length > 1 ? t`Spaces` : t`Torrents`;
    case "plugins":
      return t`Plugins`;
    case "server":
      return t`Server`;
    case "allocator":
      return t`Kept for reuse`;
    case "program":
      return m.server.some((p) => p.kind === "unmeasured") ? t`Not broken down` : t`Program`;
  }
}

export function partName(kind: MemoryKind): string {
  switch (kind) {
    case "otherSpaces":
      return t`Other spaces`;
    case "plugins":
      return t`Plugins`;
    case "dht":
      return t`DHT`;
    case "utp":
      return t`uTP connections`;
    case "blocklist":
      return t`Bans and blocklists`;
    case "database":
      return t`Database`;
    case "heap":
      return t`Everything else`;
    case "allocator":
      return t`Freed, kept for reuse, and thread stacks`;
    case "program":
      return t`Program code and mapped files`;
    case "unmeasured":
      return t`Not broken down on this system`;
  }
}

/** A server part's row: shown when it holds anything; the rest of the heap always. */
export function shownParts(m: MemoryUsage): MemoryPart[] {
  return m.server.filter((p) => p.kind !== "otherSpaces" && (p.bytes > 0 || p.kind === "heap"));
}

/** The server parts under one group, in the server's order. */
export function partsOf(m: MemoryUsage, g: MemoryGroup): MemoryPart[] {
  return shownParts(m).filter((p) => groupOf(p.kind) === g);
}
