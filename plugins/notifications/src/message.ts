/** What a message says. Names are chosen by strangers: they are only ever text here. */

import { rawText, text, type DownloadSummary, type Text, type TorrentSummary } from "@apitorrent/plugin-sdk";

export type Kind = "added" | "finished" | "error";

export interface Notice {
  kind: Kind | "test";
  /** In ms since the Unix epoch. */
  time: number;
  torrent: TorrentSummary | null;
  /** The file from a link that it is about, instead of a torrent. */
  file?: DownloadSummary;
  /** What went wrong, as apitorrent says it in the language of the messages. */
  error?: string | null;
}

/** Writes a text in the language of the messages. */
export type Say = (text: Text) => string;

export interface Message {
  title: string;
  lines: string[];
}

export const MAX_NAME = 200;
const MAX_ERROR = 300;
/** Names in one message; the rest are counted. */
const MAX_LINES = 10;

const ALONE: Record<Notice["kind"], Text> = {
  added: text("Torrent added"),
  finished: text("Torrent finished"),
  error: text("Torrent error"),
  test: text("Test from apitorrent"),
};
/** For a file from a link. */
const ALONE_FILE: Record<Kind, Text> = {
  added: text("Download added"),
  finished: text("Download finished"),
  error: text("Download error"),
};
const MANY: Record<Kind, (n: number) => Text> = {
  added: (n) => text("{n, plural, one {# torrent} other {# torrents}} added", { n }),
  finished: (n) => text("{n, plural, one {# torrent} other {# torrents}} finished", { n }),
  error: (n) => text("{n, plural, one {# torrent} other {# torrents}} with errors", { n }),
};
/** With files from links among them. */
const MANY_FILES: Record<Kind, (n: number) => Text> = {
  added: (n) => text("{n, plural, one {# download} other {# downloads}} added", { n }),
  finished: (n) => text("{n, plural, one {# download} other {# downloads}} finished", { n }),
  error: (n) => text("{n, plural, one {# download} other {# downloads}} with errors", { n }),
};
/** A line of a message about several things. */
const ABOUT: Record<Notice["kind"], (line: Text) => Text> = {
  added: (line) => text("Added: {line}", { line }),
  finished: (line) => text("Finished: {line}", { line }),
  error: (line) => text("Error: {line}", { line }),
  test: (line) => line,
};

/** One line: no control characters, and nothing that reorders the text around it. */
export function oneLine(text: string, max: number): string {
  const clean = text
    // Around the names that apitorrent puts in what it says.
    .replace(/[\u2066-\u2069]/g, "")
    .replace(/[\p{Cc}\u2028\u2029\u202a-\u202e]+/gu, " ")
    .trim();
  const chars = Array.from(clean);
  return chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : clean;
}

/** Addresses keep only their server: paths and queries can hold keys, such as a passkey. */
export function withoutAddresses(text: string): string {
  return text.replace(/\b[a-z][a-z0-9+.-]*:\/\/[^\s"'<>]+/gi, (found) => URL.parse(found)?.host || "…");
}

export function sizeText(bytes: number, comma = "."): string {
  const units = ["B", "kB", "MB", "GB", "TB", "PB"];
  let value = bytes;
  let unit = 0;
  while (value >= 999.5 && unit < units.length - 1) {
    value /= 1000;
    unit++;
  }
  const number = unit === 0 || value >= 99.5 ? `${Math.round(value)}` : value.toFixed(1).replace(".", comma);
  return `${number} ${units[unit]}`;
}

/** What went wrong, in words: in English, for programs, or as the notice has it. */
export function errorOf(n: Notice): Text | null {
  if (n.file?.problem === "needsLogin") {
    return text("the credentials for {host} are missing or no longer work", { host: n.file.host });
  }
  const why = n.error ?? (n.file ? n.file.message : n.torrent?.error);
  return why == null ? null : rawText(why);
}

function line(n: Notice, comma: string): Text {
  const t = n.file ?? n.torrent;
  if (!t) return text("Notifications work.");
  const name = oneLine(t.name, MAX_NAME);
  if (n.kind === "error") {
    const why = errorOf(n) ?? text("unknown error");
    return text("{name}: {why}", { name, why: why.mapWords((words) => oneLine(withoutAddresses(words), MAX_ERROR)) });
  }
  // A magnet link's size isn't known until its metadata arrives, and some servers don't say one.
  return t.size ? text("{name} ({size})", { name, size: sizeText(t.size, comma) }) : rawText(name);
}

/** One message for everything that happened close together. */
export function compose(notices: Notice[], say: Say = String, comma?: string): Message {
  const kind = notices[0]!.kind;
  if (notices.length === 1) {
    const title = kind !== "test" && notices[0]!.file ? ALONE_FILE[kind] : ALONE[kind];
    return { title: say(title), lines: [say(line(notices[0]!, comma ?? "."))] };
  }
  const files = notices.some((n) => n.file);
  const same = kind !== "test" && notices.every((n) => n.kind === kind);
  const lines = notices.slice(0, MAX_LINES).map((n) => {
    const about = line(n, comma ?? ".");
    return say(same ? about : ABOUT[n.kind](about));
  });
  const n = notices.length;
  if (n > MAX_LINES) lines.push(say(text("and {n, plural, one {# more} other {# more}}", { n: n - MAX_LINES })));
  const updates = files
    ? text("{n, plural, one {# download update} other {# download updates}}", { n })
    : text("{n, plural, one {# torrent update} other {# torrent updates}}", { n });
  const title = !same ? updates : files ? MANY_FILES[kind](n) : MANY[kind](n);
  return { title: say(title), lines };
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
