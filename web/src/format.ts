// Formatting helpers. Sizes use binary units (KiB, MiB, …), which is what file managers on
// every platform agree on for disk sizes.

import { t as tr } from "@lingui/core/macro";

import type { TorrentSummary } from "./api/generated/TorrentSummary";
import { clientName } from "./components/clients";
import { ltr } from "./i18n/direction";
import { formatLocale, formatNumber, formatPercentage } from "./i18n/format";
import { downloadOf } from "./state/downloads";

/** A torrent's state, as the list, the cards and the details all show it. */
export const STATE_LABEL: Record<TorrentSummary["state"], string> = {
  checking: tr`Checking`,
  downloading: tr`Downloading`,
  seeding: tr`Seeding`,
  paused: tr`Paused`,
  queued: tr`Queued`,
  metadata: tr`Fetching metadata`,
  error: tr`Error`,
  moving: tr`Moving`,
};

/** States that say nothing of the queue's doing: a forced start isn't worth a word there. */
const UNFORCED: ReadonlySet<TorrentSummary["state"]> = new Set(["paused", "error", "moving"]);

/**
 * A torrent's status as the list shows it. One imported from a client that still has it reads
 * "In Deluge", say, not "Paused": starting it here pauses it there first. One that runs
 * whatever the queue says is marked as forced.
 */
export function stateLabel(t: Pick<TorrentSummary, "state" | "waitingIn" | "forced" | "lowSpaceOn" | "allSkipped" | "reservation">): string {
  const download = downloadOf(t);
  if (download?.state === "complete") return tr`Complete`;
  if (download?.state === "retrying") return tr`Retrying`;
  if (download?.state === "unpacking") return tr`Unpacking`;
  if (t.waitingIn) return tr`In ${{ client: clientName(t.waitingIn.client) }}`;
  if (t.allSkipped) return tr`All files skipped`;
  const state = t.lowSpaceOn ? tr`Low space` : t.reservation === "reserving" ? tr`Reserving disk space` : STATE_LABEL[t.state];
  return t.forced && !UNFORCED.has(t.state) ? tr`${state} (forced)` : state;
}

const UNITS = [tr`B`, tr`KiB`, tr`MiB`, tr`GiB`, tr`TiB`, tr`PiB`];

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "–";
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit++;
  }
  const digits = unit === 0 || value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return ltr(`${formatNumber(value, digits)} ${UNITS[unit]}`);
}

/** Empty when nothing moves. */
export function formatRate(bytesPerSecond: number): string {
  if (bytesPerSecond <= 0) return "";
  return ltr(tr`${{ size: formatBytes(bytesPerSecond) }}/s`);
}

/** What a rate shows when nothing moves, where empty won't do. */
export const NO_RATE = ltr(tr`0 B/s`);

const BIT_RATE_UNITS = [tr`bps`, tr`Kbps`, tr`Mbps`, tr`Gbps`, tr`Tbps`];

/** In bits per second, which count in thousands. Empty when nothing moves. */
export function formatBitRate(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return "";
  let value = bytesPerSecond * 8;
  let unit = 0;
  while (value >= 1000 && unit < BIT_RATE_UNITS.length - 1) {
    value /= 1000;
    unit++;
  }
  const digits = unit === 0 || value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return ltr(`${formatNumber(value, digits)} ${BIT_RATE_UNITS[unit]}`);
}

/** A rate in the unit chosen for the activity chart, with a zero when nothing moves. */
export function formatTransferRate(bytesPerSecond: number, unit: "bytes" | "bits" = "bytes"): string {
  if (unit === "bits") return formatBitRate(bytesPerSecond) || ltr(`${formatNumber(0, 0)} ${BIT_RATE_UNITS[0]}`);
  return formatRate(bytesPerSecond) || NO_RATE;
}

export function formatPercent(fraction: number): string {
  const pct = Math.max(0, Math.min(1, fraction)) * 100;
  if (pct === 100) return formatPercentage(100);
  // Never show 100% for something that isn't finished.
  return formatPercentage(Math.min(pct, 99.9), 1);
}

/** Seconds remaining, as a short human duration: `45s`, `12m`, `3h 05m`, `2d 4h`. */
export function formatEta(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "∞";
  const s = Math.round(seconds);
  if (s < 60) return tr`${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return tr`${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return tr`${h}h ${{ minutes: String(m % 60).padStart(2, "0") }}m`;
  const d = Math.floor(h / 24);
  return tr`${d}d ${{ hours: h % 24 }}h`;
}

export function formatRatio(uploaded: number, downloaded: number): string {
  if (downloaded <= 0) return uploaded > 0 ? "∞" : formatNumber(0, 2);
  return formatNumber(uploaded / downloaded, 2);
}

/** A local date and time, as the UI's language writes it, in the user's time zone. */
export function formatDateTime(ms: number): string {
  return new Date(ms).toLocaleString(formatLocale(), {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

/** A local time of day, as the UI's language writes it, in the user's time zone. */
export function formatTime(ms: number): string {
  return new Date(ms).toLocaleTimeString(formatLocale(), { timeStyle: "short" });
}

/** The same instant in UTC, for tooltips. */
export function formatUtc(ms: number): string {
  return ltr(`${new Date(ms).toISOString().slice(0, 16).replace("T", " ")}Z`);
}

/** Bytes per second to whole KiB/s, for rate inputs (0 stays 0: unlimited). */
export function toKiB(bytesPerSecond: number): number {
  return Math.round(bytesPerSecond / 1024);
}

/** Whole KiB/s from a rate input to bytes per second. */
export function fromKiB(kib: number): number {
  return Math.max(0, Math.round(kib)) * 1024;
}
