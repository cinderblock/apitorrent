import { t as tr } from "@lingui/core/macro";

import type { StorageVolume } from "../api/generated/StorageVolume";
import { formatBytes } from "../format";
import { formatPercentage } from "../i18n/format";

/** What a disk's status bar segment shows; a click moves to the next. */
export type StorageMode = "free" | "used" | "freeOfTotal" | "torrents";

export const STORAGE_MODES: StorageMode[] = ["free", "used", "freeOfTotal", "torrents"];

export const STORAGE_MODE_NAMES: Record<StorageMode, string> = {
  free: tr`free space`,
  used: tr`percent used`,
  freeOfTotal: tr`free of total`,
  torrents: tr`torrents' size`,
};

const MODE_KEY = "apitorrent.storageMode";

export function nextMode(mode: StorageMode): StorageMode {
  return STORAGE_MODES[(STORAGE_MODES.indexOf(mode) + 1) % STORAGE_MODES.length] ?? "free";
}

export function loadStorageMode(): StorageMode {
  try {
    const raw = localStorage.getItem(MODE_KEY);
    return STORAGE_MODES.find((m) => m === raw) ?? "free";
  } catch {
    return "free";
  }
}

export function saveStorageMode(mode: StorageMode): void {
  try {
    localStorage.setItem(MODE_KEY, mode);
  } catch {
    // Storage blocked: the mode lasts until the page reloads.
  }
}

/** The mount point without a trailing separator, except a root's own (`/`). */
function trimmed(mount: string): string {
  return mount.length > 1 ? mount.replace(/[\\/]+$/, "") || mount : mount;
}

/** The last part of a mount point: `/mnt/media` is `media`, `D:\` is `D:`, `/` stays. */
function lastPart(mount: string): string {
  const t = trimmed(mount);
  if (t === "/") return t;
  const parts = t.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? t;
}

/**
 * Short names for the segments: each mount point's last part, or the whole mount point
 * where two volumes would share a name.
 */
export function volumeLabels(volumes: StorageVolume[]): string[] {
  const short = volumes.map((v) => lastPart(v.mountPoint));
  return volumes.map((v, i) => {
    const s = short[i] ?? "";
    return short.indexOf(s) !== short.lastIndexOf(s) ? trimmed(v.mountPoint) : s;
  });
}

/** Fraction of the filesystem in use, 0 to 1. */
export function usedFraction(v: StorageVolume): number {
  return v.total > 0 ? Math.min(1, Math.max(0, (v.total - v.free) / v.total)) : 0;
}

function percent(fraction: number): string {
  const pct = fraction * 100;
  // Never round a nearly full disk up to 100%, nor a nearly empty one down to 0%.
  if (pct > 99 && pct < 100) return formatPercentage(99);
  if (pct > 0 && pct < 1) return `<${formatPercentage(1)}`;
  return formatPercentage(Math.round(pct));
}

export function percentUsed(v: StorageVolume): string {
  return percent(usedFraction(v));
}

export function percentFree(v: StorageVolume): string {
  return percent(v.total > 0 ? 1 - usedFraction(v) : 0);
}

/** The segment's text after its label. */
export function segmentText(v: StorageVolume, mode: StorageMode): string {
  if (v.error !== null) return tr`unavailable`;
  switch (mode) {
    case "free":
      return tr`${{ available: formatBytes(v.available) }} free`;
    case "used":
      return tr`${{ percent: percentUsed(v) }} used`;
    case "freeOfTotal":
      return tr`${{ available: formatBytes(v.available) }} free of ${{ total: formatBytes(v.total) }}`;
    case "torrents":
      return tr`torrents ${{ size: formatBytes(v.torrentsSize) }}`;
  }
}

/** Below this share of the disk available, it reads as nearly full. */
const LOW_FRACTION = 0.05;

export type StorageTone = "ok" | "warn" | "err";

/**
 * `err`: the disk can't be read, or the torrents still downloading need more than is
 * available; `warn`: under 5% is available.
 */
export function volumeTone(v: StorageVolume): StorageTone {
  if (v.error !== null) return "err";
  if (v.torrentsLeft > v.available) return "err";
  if (v.total > 0 && v.available / v.total < LOW_FRACTION) return "warn";
  return "ok";
}

/** A sentence on what's wrong, for the hover, or null when nothing is. */
export function volumeProblem(v: StorageVolume): string | null {
  if (v.error !== null) return tr`Can't read this disk: ${{ error: v.error }}`;
  if (v.torrentsLeft > v.available)
    return tr`The torrents here still need ${{ torrentsLeft: formatBytes(v.torrentsLeft) }}, but only ${{ available: formatBytes(v.available) }} is available.`;
  if (v.total > 0 && v.available / v.total < LOW_FRACTION) return tr`Nearly full: ${{ percent: percent(v.available / v.total) }} available.`;
  return null;
}
