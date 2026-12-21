// What the toast says after asking torrents to announce. No React here.

import { plural, t as tr } from "@lingui/core/macro";

import type { AnnounceReport } from "../api/generated/AnnounceReport";

/** How long the toast stays when a tracker wants more time: there's a time to read. */
export const WAITS_MS = 8000;

function trackers(n: number): string {
  return plural(n, { one: "# tracker", other: "# trackers" });
}

function torrents(n: number): string {
  return plural(n, { one: "# torrent", other: "# torrents" });
}

/**
 * What an announce did, for the torrents that could: which trackers hear from them now, and
 * which asked for more time, with when the next announce goes. Null when none could.
 * `waits` is true when any tracker wants more time, so there's more to read.
 */
export function announceMessage(report: AnnounceReport, time: (ms: number) => string): { text: string; waits: boolean } | null {
  const { torrents: asked } = report;
  if (asked.length === 0) return null;
  const now = asked.filter((t) => t.announcing > 0);
  const heard = now.reduce((n, t) => n + t.announcing, 0);
  const waits = asked.flatMap((t) => t.waiting);
  const parts: string[] = [];
  if (heard > 0) parts.push(asked.length > 1 ? tr`Announcing for ${{ torrents: torrents(now.length) }}.` : tr`Announcing to ${{ trackers: trackers(heard) }}.`);
  if (waits.length > 0) {
    const hosts = [...new Set(waits.map((w) => w.tracker))];
    const who = hosts.length === 1 ? hosts[0]! : trackers(hosts.length);
    const first = Math.min(...waits.map((w) => w.at));
    const last = Math.max(...waits.map((w) => w.at));
    const when = time(first) === time(last) ? tr`at ${{ time: time(first) }}` : tr`between ${{ first: time(first) }} and ${{ last: time(last) }}`;
    parts.push(
      plural({ trackers: hosts.length }, { one: `${who} requires a wait between announces.`, other: `${who} require a wait between announces.` }),
      plural({ announces: waits.length }, { one: `Next announce ${when}.`, other: `Next announces ${when}.` }),
    );
  }
  if (parts.length === 0) parts.push(tr`Nothing to announce yet.`);
  return { text: parts.join(" "), waits: waits.length > 0 };
}
