/** What a message says. Names are chosen by strangers: they are only ever text here. */

import type { TorrentSummary } from "@apitorrent/plugin-sdk";

export type Kind = "added" | "finished" | "error";

export interface Notice {
  kind: Kind | "test";
  /** In ms since the Unix epoch. */
  time: number;
  torrent: TorrentSummary | null;
}

export interface Message {
  title: string;
  lines: string[];
}

export const MAX_NAME = 200;
const MAX_ERROR = 300;
/** Names in one message; the rest are counted. */
const MAX_LINES = 10;

const ALONE: Record<Notice["kind"], string> = {
  added: "Torrent added",
  finished: "Torrent finished",
  error: "Torrent error",
  test: "Test from apitorrent",
};
const MANY: Record<Kind, (n: number) => string> = {
  added: (n) => `${n} torrents added`,
  finished: (n) => `${n} torrents finished`,
  error: (n) => `${n} torrents with errors`,
};
const PREFIX: Record<Notice["kind"], string> = { added: "Added", finished: "Finished", error: "Error", test: "Test" };

/** One line: no control characters, and nothing that reorders the text around it. */
export function oneLine(text: string, max: number): string {
  const clean = text.replace(/[\p{Cc}\u2028\u2029\u202a-\u202e\u2066-\u2069]+/gu, " ").trim();
  const chars = Array.from(clean);
  return chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : clean;
}

/** Addresses keep only their server: paths and queries can hold keys, such as a passkey. */
export function withoutAddresses(text: string): string {
  return text.replace(/\b[a-z][a-z0-9+.-]*:\/\/[^\s"'<>]+/gi, (found) => URL.parse(found)?.host || "…");
}

export function sizeText(bytes: number): string {
  const units = ["B", "kB", "MB", "GB", "TB", "PB"];
  let value = bytes;
  let unit = 0;
  while (value >= 999.5 && unit < units.length - 1) {
    value /= 1000;
    unit++;
  }
  return `${unit === 0 || value >= 99.5 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

function line(n: Notice): string {
  const t = n.torrent;
  if (!t) return "Notifications work.";
  const name = oneLine(t.name, MAX_NAME);
  if (n.kind === "error") {
    return `${name}: ${oneLine(withoutAddresses(t.error ?? "unknown error"), MAX_ERROR)}`;
  }
  // A magnet link's size isn't known until its metadata arrives.
  return t.size > 0 ? `${name} (${sizeText(t.size)})` : name;
}

/** One message for everything that happened close together. */
export function compose(notices: Notice[]): Message {
  const kind = notices[0]!.kind;
  if (notices.length === 1) return { title: ALONE[kind], lines: [line(notices[0]!)] };
  const same = kind !== "test" && notices.every((n) => n.kind === kind);
  const lines = notices.slice(0, MAX_LINES).map((n) => (same ? line(n) : `${PREFIX[n.kind]}: ${line(n)}`));
  if (notices.length > MAX_LINES) lines.push(`and ${notices.length - MAX_LINES} more`);
  return { title: same ? MANY[kind](notices.length) : `${notices.length} torrent updates`, lines };
}

/** Cut to at most `max` UTF-16 units, which most services count, at a character. */
export function clipChars(text: string, max: number): string {
  if (text.length <= max) return text;
  let out = "";
  for (const char of text) {
    if (out.length + char.length + 1 > max) break;
    out += char;
  }
  return `${out}…`;
}

/** Cut to at most `max` bytes of UTF-8, at a character. */
export function clipBytes(text: string, max: number): string {
  const encoder = new TextEncoder();
  if (encoder.encode(text).length <= max) return text;
  let used = encoder.encode("…").length;
  let out = "";
  for (const char of text) {
    used += encoder.encode(char).length;
    if (used > max) break;
    out += char;
  }
  return `${out}…`;
}
