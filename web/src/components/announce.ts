// What the toast says after asking torrents to announce. No React here.

import type { AnnounceReport } from "../api/generated/AnnounceReport";

/** How long the toast stays when a tracker wants more time: there's a time to read. */
export const WAITS_MS = 8000;

function trackers(n: number): string {
  return n === 1 ? "1 tracker" : `${n} trackers`;
}

function torrents(n: number): string {
  return n === 1 ? "1 torrent" : `${n} torrents`;
}

/**
 * What an announce did, for the torrents that could: which trackers hear from them now, and
 * which asked for more time, with when the next announce goes. Null when none could.
 * `waits` is true when any tracker wants more time, so there's more to read.
 */
export function announceMessage(report: AnnounceReport, time: (ms: number) => string): { text: string; waits: boolean } | null {
  const { torrents: asked } = report;
  if (asked.length === 0) return null;
  const now = asked.reduce((n, t) => n + t.announcing, 0);
  const waits = asked.flatMap((t) => t.waiting);
  const of = asked.length > 1 ? ` for ${torrents(asked.length)}` : "";
  const parts: string[] = [];
  if (now > 0) parts.push(asked.length > 1 ? `Announcing${of}.` : `Announcing to ${trackers(now)}.`);
  if (waits.length > 0) {
    const hosts = [...new Set(waits.map((w) => w.tracker))];
    const who = hosts.length === 1 ? hosts[0]! : trackers(hosts.length);
    const asks = hosts.length === 1 ? "asks" : "ask";
    const first = Math.min(...waits.map((w) => w.at));
    const last = Math.max(...waits.map((w) => w.at));
    const when = time(first) === time(last) ? `at ${time(first)}` : `between ${time(first)} and ${time(last)}`;
    parts.push(`${who} ${asks} for more time between announces, so the next ${waits.length === 1 ? "one goes" : "ones go"} ${when}.`);
  }
  if (parts.length === 0) parts.push("Nothing to announce yet.");
  return { text: parts.join(" "), waits: waits.length > 0 };
}
