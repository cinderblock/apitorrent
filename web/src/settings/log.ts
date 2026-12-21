// The server's log as the viewer shows it: joining what is new, filtering, and days.

import type { LogEntry } from "../api/generated/LogEntry";
import type { LogLevel } from "../api/generated/LogLevel";
import type { ServerLogPage } from "../api/generated/ServerLogPage";
import { formatLocale } from "../i18n/format";

/** The least serious level to show. */
export type LogDetail = "all" | "info" | "warn" | "error";

const RANK: Record<LogLevel, number> = { trace: 0, debug: 1, info: 2, warn: 3, error: 4 };
const LEAST: Record<LogDetail, number> = { all: 0, info: RANK.info, warn: RANK.warn, error: RANK.error };

/** Lines kept in the page: more than the server keeps. */
const KEEP = 10_000;

/** `old` with what the server answered next. A restarted server numbers from 1 again, so its
    first answer replaces everything. */
export function joinLog(old: ServerLogPage | null, next: ServerLogPage): ServerLogPage {
  if (!old || old.started !== next.started) return next;
  if (next.entries.length === 0) return old.incomplete === next.incomplete ? old : { ...old, incomplete: next.incomplete };
  return { ...next, entries: [...old.entries, ...next.entries].slice(-KEEP) };
}

/** Lines of that level or worse that have every word in them, in any order. */
export function filterLog(lines: readonly LogEntry[], detail: LogDetail, text: string): LogEntry[] {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  return lines.filter((l) => {
    if (RANK[l.level] < LEAST[detail]) return false;
    if (words.length === 0) return true;
    const hay = `${l.level} ${l.target} ${l.message}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

/** Whether the server logs more than it does by default, so hiding that is worth a choice. */
export function hasDetails(lines: readonly LogEntry[]): boolean {
  return lines.some((l) => RANK[l.level] < RANK.info);
}

/** `apitorrent_engine::torrent` as `engine::torrent`. */
export function shortTarget(target: string): string {
  return target.replace(/^apitorrent_/, "");
}

export type Zone = "local" | "utc";

/** The day a line is from (`YYYY-MM-DD`), to head the first line of each. */
export function logDay(ms: number, zone: Zone): string {
  const d = new Date(ms);
  if (zone === "utc") return d.toISOString().slice(0, 10);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** The time of day with seconds: the person's own way of writing it, or `20:54:07Z`. */
export function logTime(ms: number, zone: Zone): string {
  const d = new Date(ms);
  return zone === "utc" ? `${d.toISOString().slice(11, 19)}Z` : d.toLocaleTimeString(formatLocale());
}
