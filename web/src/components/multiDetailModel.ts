// Pure aggregation, diffing, and comparison model for the multi-torrent bottom DetailPane.
// Keeps General (Summary + Compare), Trackers, and Peers computations testable without React.

import { plural, t as tr } from "@lingui/core/macro";

import type { PeerInfo } from "../api/generated/PeerInfo";
import type { SeedLimits } from "../api/generated/SeedLimits";
import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentLimits } from "../api/generated/TorrentLimits";
import type { TorrentSettings } from "../api/generated/TorrentSettings";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatRate, STATE_LABEL } from "../format";
import { peerIpFromAddress } from "../state/detailHeight";
import { whyStopped } from "./certificateModel";
import { clientName } from "./clients";
import { describeSeedLimits } from "./SeedLimitsFields";
import { parseTrackerUrl, trackerState, type ParsedTrackerUrl } from "./trackerView";

/** Maximum number of selected torrents eligible for side-by-side Compare columns. */
export const COMPARE_MAX_TORRENTS = 8;

/** Maximum number of selected torrents whose per-torrent details auto-load for Files/Peers/Trackers. */
export const AUTO_LOAD_DETAIL_CAP = 25;

/** Distinct value chips shown inline in a mixed row before offering a "+N more" expansion. */
export const CHIP_PREVIEW_LIMIT = 5;

export type BucketTone = "normal" | "ok" | "warn" | "err";

export interface ValueBucket<T = string> {
  key: string;
  label: string;
  value: T;
  ids: string[];
  count: number;
  tone?: BucketTone;
}

export type BucketSummary<T = string> =
  | { kind: "empty" }
  | { kind: "same"; bucket: ValueBucket<T> }
  | { kind: "mixed"; buckets: ValueBucket<T>[] };

export interface SetMemberSummary {
  key: string;
  label: string;
  ids: string[];
  count: number;
  /** True when every selected torrent has this member. */
  all: boolean;
}

export interface NumericSummary {
  total: number;
  min: number;
  max: number;
  allSame: boolean;
}

export interface SelectionOverview {
  count: number;
  totalSize: number;
  sizeRange: NumericSummary;
  weightedProgress: number;
  progressRange: NumericSummary;
  totalDownloaded: number;
  totalUploaded: number;
  totalDownRate: number;
  totalUpRate: number;
  totalPeers: number;
  totalSeeds: number;
  totalLibraryBytes: number;
  errorCount: number;
  lowSpaceCount: number;
  waitingCount: number;
}

/** Human-readable status bucket for a torrent, accounting for errors, imports, low space, and force start. */
export function torrentStatusInfo(t: TorrentSummary): { key: string; label: string; detail: string; tone: BucketTone } {
  const error = whyStopped(t);
  if (error) {
    return {
      key: "error",
      label: tr`Error`,
      detail: tr`Error: ${error}`,
      tone: "err",
    };
  }
  if (t.waitingIn) {
    const client = clientName(t.waitingIn.client);
    const state = STATE_LABEL[t.state];
    return {
      key: `waiting:${t.waitingIn.client}`,
      label: tr`In ${client}`,
      detail: tr`${state} here, in ${client}`,
      tone: "warn",
    };
  }
  if (t.allSkipped) {
    return {
      key: "allSkipped",
      label: tr`All files skipped`,
      detail: tr`Every file matched a pattern to skip`,
      tone: "warn",
    };
  }
  if (t.lowSpaceOn) {
    return {
      key: `lowSpace:${t.lowSpaceOn}`,
      label: tr`Low space (${{ folder: t.lowSpaceOn }})`,
      detail: tr`Waiting for free space on the disk holding ${{ folder: t.lowSpaceOn }}`,
      tone: "warn",
    };
  }
  const reserving = t.reservation === "reserving";
  const base = reserving ? tr`Reserving disk space` : STATE_LABEL[t.state];
  const label = t.forced ? tr`${base} (forced)` : base;
  const tone: BucketTone = t.state === "seeding" ? "ok" : "normal";
  const state = reserving ? "reserving" : t.state;
  return {
    key: t.forced ? `forced:${state}` : `state:${state}`,
    label,
    detail: label,
    tone,
  };
}

/** Format a torrent's transfer limits concisely for tables and chips. */
export function formatLimitsBrief(l: TorrentLimits): string {
  const parts: string[] = [];
  if (l.downloadRate > 0) parts.push(`↓ ${formatRate(l.downloadRate)}`);
  if (l.uploadRate > 0) parts.push(`↑ ${formatRate(l.uploadRate)}`);
  if (l.maxConnections != null) parts.push(plural({ count: l.maxConnections }, { one: "# peer", other: "# peers" }));
  if (l.uploadSlots != null) parts.push(plural({ count: l.uploadSlots }, { one: "# slot", other: "# slots" }));
  return parts.length > 0 ? parts.join(", ") : tr`None`;
}

/** Stable key for comparing two `TorrentLimits` values. */
export function limitsKey(l: TorrentLimits): string {
  return `${l.downloadRate}|${l.uploadRate}|${l.maxConnections ?? ""}|${l.uploadSlots ?? ""}`;
}

/** Format a torrent's own seed limits (or inherited). */
export function formatSeedLimitsBrief(l: SeedLimits | null): string {
  return l === null ? tr`From group or settings` : describeSeedLimits(l);
}

export function seedLimitsKey(l: SeedLimits | null): string {
  return l === null ? "inherit" : `${l.ratio}|${l.seedMinutes}|${l.idleMinutes}|${l.action}`;
}

/** Group items by key into either a single shared bucket or frequency-sorted buckets. */
export function summarizeBuckets<Item, Val>(
  items: readonly Item[],
  idOf: (item: Item) => string,
  extract: (item: Item) => { key: string; label: string; value: Val; tone?: BucketTone },
): BucketSummary<Val> {
  if (items.length === 0) return { kind: "empty" };
  const map = new Map<string, ValueBucket<Val>>();
  for (const item of items) {
    const id = idOf(item);
    const { key, label, value, tone } = extract(item);
    const existing = map.get(key);
    if (existing) {
      existing.ids.push(id);
      existing.count++;
    } else {
      map.set(key, { key, label, value, ids: [id], count: 1, tone });
    }
  }
  const buckets = [...map.values()].sort((a, b) => b.count - a.count || a.label.localeCompare(b.label));
  return buckets.length === 1 ? { kind: "same", bucket: buckets[0]! } : { kind: "mixed", buckets };
}

/** Count membership across multi-valued fields like tags or tracker hosts. */
export function summarizeSetMembers<Item>(
  items: readonly Item[],
  idOf: (item: Item) => string,
  extract: (item: Item) => readonly string[],
): SetMemberSummary[] {
  const total = items.length;
  const map = new Map<string, string[]>();
  for (const item of items) {
    const id = idOf(item);
    for (const val of new Set(extract(item))) {
      const list = map.get(val);
      if (list) list.push(id);
      else map.set(val, [id]);
    }
  }
  return [...map.entries()]
    .map(([label, ids]) => ({ key: label, label, ids, count: ids.length, all: ids.length === total }))
    .sort((a, b) => b.count - a.count || a.label.localeCompare(b.label));
}

export function summarizeNumbers(values: readonly number[]): NumericSummary {
  if (values.length === 0) return { total: 0, min: 0, max: 0, allSame: true };
  let total = 0;
  let min = values[0]!;
  let max = values[0]!;
  for (const v of values) {
    total += v;
    if (v < min) min = v;
    if (v > max) max = v;
  }
  return { total, min, max, allSame: min === max };
}

export function buildSelectionOverview(torrents: readonly TorrentSummary[]): SelectionOverview {
  const sizes = torrents.map((t) => t.size);
  const progresses = torrents.map((t) => t.progress);
  const sizeRange = summarizeNumbers(sizes);
  const progressRange = summarizeNumbers(progresses);

  let weightedDone = 0;
  let totalDownloaded = 0;
  let totalUploaded = 0;
  let totalDownRate = 0;
  let totalUpRate = 0;
  let totalPeers = 0;
  let totalSeeds = 0;
  let totalLibraryBytes = 0;
  let errorCount = 0;
  let lowSpaceCount = 0;
  let waitingCount = 0;

  for (const t of torrents) {
    weightedDone += t.size * t.progress;
    totalDownloaded += t.downloaded;
    totalUploaded += t.uploaded;
    totalDownRate += t.downloadRate;
    totalUpRate += t.uploadRate;
    totalPeers += t.peers;
    totalSeeds += t.seeds;
    totalLibraryBytes += t.libraryBytes;
    if (t.error) errorCount++;
    if (t.lowSpaceOn) lowSpaceCount++;
    if (t.waitingIn) waitingCount++;
  }

  const weightedProgress =
    sizeRange.total > 0
      ? weightedDone / sizeRange.total
      : torrents.length > 0
        ? progressRange.total / torrents.length
        : 0;

  return {
    count: torrents.length,
    totalSize: sizeRange.total,
    sizeRange,
    weightedProgress,
    progressRange,
    totalDownloaded,
    totalUploaded,
    totalDownRate,
    totalUpRate,
    totalPeers,
    totalSeeds,
    totalLibraryBytes,
    errorCount,
    lowSpaceCount,
    waitingCount,
  };
}

export interface AggregatedTracker {
  url: string;
  parsed: ParsedTrackerUrl;
  torrentIds: string[];
  count: number;
  tiers: number[];
  workingCount: number;
  errorCount: number;
  pendingCount: number;
  /** Number of torrents with live tracker status loaded for this URL. */
  statusLoadedCount: number;
  errors: string[];
  warnings: string[];
  maxSeeders: number | null;
  maxLeechers: number | null;
  maxPeers: number | null;
}

/**
 * Aggregate trackers across all selected torrents using `TorrentSettings` (all selected torrents)
 * enriched with live `TrackerInfo` from whichever `TorrentDetail`s have been loaded.
 */
export function aggregateTrackers(
  torrents: readonly TorrentSummary[],
  settingsById: ReadonlyMap<string, TorrentSettings>,
  detailsById: ReadonlyMap<string, TorrentDetail>,
): AggregatedTracker[] {
  interface Acc {
    url: string;
    torrentIds: Set<string>;
    tiers: Set<number>;
    workingCount: number;
    errorCount: number;
    pendingCount: number;
    statusLoadedCount: number;
    errors: Set<string>;
    warnings: Set<string>;
    maxSeeders: number | null;
    maxLeechers: number | null;
    maxPeers: number | null;
  }

  const map = new Map<string, Acc>();
  const ensure = (url: string): Acc => {
    let a = map.get(url);
    if (!a) {
      a = {
        url,
        torrentIds: new Set(),
        tiers: new Set(),
        workingCount: 0,
        errorCount: 0,
        pendingCount: 0,
        statusLoadedCount: 0,
        errors: new Set(),
        warnings: new Set(),
        maxSeeders: null,
        maxLeechers: null,
        maxPeers: null,
      };
      map.set(url, a);
    }
    return a;
  };

  for (const t of torrents) {
    const detail = detailsById.get(t.id);
    const settings = settingsById.get(t.id);

    if (detail) {
      // Live status has exact tiers, errors, and swarm counts.
      const seenUrl = new Set<string>();
      for (const info of detail.trackerStatus) {
        const a = ensure(info.url);
        a.torrentIds.add(t.id);
        a.tiers.add(info.tier);
        if (!seenUrl.has(info.url)) {
          seenUrl.add(info.url);
          a.statusLoadedCount++;
          const st = trackerState(info);
          if (st === "working") a.workingCount++;
          else if (st === "error") a.errorCount++;
          else if (st === "pending") a.pendingCount++;
        }
        if (info.error) a.errors.add(info.error);
        if (info.warning) a.warnings.add(info.warning);
        if (info.seeders != null) a.maxSeeders = a.maxSeeders == null ? info.seeders : Math.max(a.maxSeeders, info.seeders);
        if (info.leechers != null) a.maxLeechers = a.maxLeechers == null ? info.leechers : Math.max(a.maxLeechers, info.leechers);
        if (info.peers != null) a.maxPeers = a.maxPeers == null ? info.peers : Math.max(a.maxPeers, info.peers);
      }
      // Also capture any configured tier URLs not yet present in trackerStatus.
      detail.trackers.forEach((tierUrls, tierIdx) => {
        for (const url of tierUrls) {
          const a = ensure(url);
          a.torrentIds.add(t.id);
          a.tiers.add(tierIdx);
        }
      });
    } else if (settings) {
      settings.trackers.forEach((tierUrls, tierIdx) => {
        for (const url of tierUrls) {
          const a = ensure(url);
          a.torrentIds.add(t.id);
          a.tiers.add(tierIdx);
        }
      });
    } else {
      for (const host of t.trackers ?? []) {
        const a = ensure(host);
        a.torrentIds.add(t.id);
      }
    }
  }

  return [...map.values()]
    .map((a): AggregatedTracker => ({
      url: a.url,
      parsed: parseTrackerUrl(a.url),
      torrentIds: [...a.torrentIds],
      count: a.torrentIds.size,
      tiers: [...a.tiers].sort((x, y) => x - y),
      workingCount: a.workingCount,
      errorCount: a.errorCount,
      pendingCount: a.pendingCount,
      statusLoadedCount: a.statusLoadedCount,
      errors: [...a.errors],
      warnings: [...a.warnings],
      maxSeeders: a.maxSeeders,
      maxLeechers: a.maxLeechers,
      maxPeers: a.maxPeers,
    }))
    .sort((a, b) => b.count - a.count || (a.tiers[0] ?? 999) - (b.tiers[0] ?? 999) || a.url.localeCompare(b.url));
}

export interface AggregatedPeer {
  address: string;
  ip: string;
  client: string;
  torrentIds: string[];
  torrentNames: string[];
  downloadRate: number;
  uploadRate: number;
  progress: number;
  flags: string;
}

/** Deduplicate connected peers across multiple loaded torrents, summing transfer rates. */
export function aggregatePeers(details: readonly TorrentDetail[]): AggregatedPeer[] {
  interface Acc {
    address: string;
    ip: string;
    client: string;
    torrentIds: string[];
    torrentNames: string[];
    downloadRate: number;
    uploadRate: number;
    progressSum: number;
    flagChars: Set<string>;
  }

  const map = new Map<string, Acc>();
  for (const d of details) {
    const seen = new Set<string>();
    for (const p of d.peers as readonly PeerInfo[]) {
      if (seen.has(p.address)) continue;
      seen.add(p.address);
      const existing = map.get(p.address);
      if (existing) {
        if (!existing.client && p.client) existing.client = p.client;
        existing.torrentIds.push(d.summary.id);
        existing.torrentNames.push(d.summary.name);
        existing.downloadRate += p.downloadRate;
        existing.uploadRate += p.uploadRate;
        existing.progressSum += p.progress;
        for (const ch of p.flags) existing.flagChars.add(ch);
      } else {
        map.set(p.address, {
          address: p.address,
          ip: peerIpFromAddress(p.address),
          client: p.client,
          torrentIds: [d.summary.id],
          torrentNames: [d.summary.name],
          downloadRate: p.downloadRate,
          uploadRate: p.uploadRate,
          progressSum: p.progress,
          flagChars: new Set(p.flags),
        });
      }
    }
  }

  return [...map.values()]
    .map((a): AggregatedPeer => ({
      address: a.address,
      ip: a.ip,
      client: a.client,
      torrentIds: a.torrentIds,
      torrentNames: a.torrentNames,
      downloadRate: a.downloadRate,
      uploadRate: a.uploadRate,
      progress: a.torrentIds.length > 0 ? a.progressSum / a.torrentIds.length : 0,
      flags: [...a.flagChars].join(""),
    }))
    .sort(
      (a, b) =>
        b.downloadRate + b.uploadRate - (a.downloadRate + a.uploadRate) ||
        b.torrentIds.length - a.torrentIds.length ||
        a.address.localeCompare(b.address),
    );
}
