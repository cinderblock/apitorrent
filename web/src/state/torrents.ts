// The client side of the sync protocol: a snapshot, then patches that each advance the
// revision by exactly one. Anything else means we missed something and must resubscribe.

import type { SyncMessage } from "../api/generated/SyncMessage";
import type { TorrentSummary } from "../api/generated/TorrentSummary";

export type TorrentMap = ReadonlyMap<string, TorrentSummary>;

export interface SyncState {
  /** `null` until the first snapshot arrives. */
  revision: number | null;
  /** What the list shows. While a snapshot arrives in parts, the parts so far, laid over
   * whatever was shown before (so a resync doesn't empty the list). */
  torrents: TorrentMap;
  /** While a snapshot arrives in parts: how many torrents of how many have come. */
  loading: { received: number; total: number } | null;
  /** The snapshot being assembled, exactly; it replaces `torrents` when complete. */
  pending: TorrentMap | null;
}

export const initialSyncState: SyncState = { revision: null, torrents: new Map(), loading: null, pending: null };

export type ApplyResult =
  | { ok: true; state: SyncState }
  /** A gap in revisions: the caller must reconnect to get a fresh snapshot. */
  | { ok: false; reason: string };

/** Lay a snapshot's part over the list and the snapshot so far; done once `total` came.
 * Rows are counted as they come, not by id, so ids repeated across spaces can't stall it. */
function snapshotPart(
  state: SyncState,
  revision: number,
  before: TorrentMap,
  received: number,
  part: readonly TorrentSummary[],
  total: number,
): SyncState {
  const pending = new Map(before);
  for (const t of part) pending.set(t.id, t);
  const now = received + part.length;
  if (now >= total) return { revision, torrents: pending, loading: null, pending: null };
  const shown = new Map(state.torrents);
  for (const t of part) shown.set(t.id, t);
  return { revision, torrents: shown, loading: { received: now, total }, pending };
}

export function applySync(state: SyncState, msg: SyncMessage): ApplyResult {
  switch (msg.type) {
    case "snapshot":
      return { ok: true, state: snapshotPart(state, msg.revision, new Map(), 0, msg.torrents, msg.total ?? 0) };
    case "snapshotPart":
      if (state.pending === null || state.loading === null || state.revision === null) {
        return { ok: false, reason: "snapshot part without a snapshot" };
      }
      return { ok: true, state: snapshotPart(state, state.revision, state.pending, state.loading.received, msg.torrents, state.loading.total) };
    case "patch": {
      if (state.revision === null) {
        return { ok: false, reason: "patch before snapshot" };
      }
      if (state.pending !== null) {
        return { ok: false, reason: "patch before the snapshot's last part" };
      }
      if (msg.revision !== state.revision + 1) {
        return {
          ok: false,
          reason: `expected revision ${state.revision + 1}, got ${msg.revision}`,
        };
      }
      const torrents = new Map(state.torrents);
      for (const t of msg.upserted) torrents.set(t.id, t);
      for (const id of msg.removed) torrents.delete(id);
      return { ok: true, state: { revision: msg.revision, torrents, loading: null, pending: null } };
    }
  }
}

export type StateFilter =
  | "all"
  | "downloading"
  | "seeding"
  | "paused"
  | "queued"
  | "metadata"
  | "checking"
  | "moving"
  | "error"
  | "active";

export function matchesFilter(t: TorrentSummary, filter: StateFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "active":
      return t.downloadRate > 0 || t.uploadRate > 0;
    default:
      return t.state === filter;
  }
}

export type SortKey =
  | "queuePosition"
  | "name"
  | "size"
  | "remaining"
  | "progress"
  | "state"
  | "downloadRate"
  | "uploadRate"
  | "activity"
  | "peers"
  | "seeds"
  | "trackerSeeds"
  | "trackerLeechers"
  | "ratio"
  | "addedAt"
  | "eta"
  | "downloaded"
  | "uploaded"
  | "seedingSecs"
  | "downloadLimit"
  | "uploadLimit"
  | "libraryBytes"
  | "tracker"
  | "label"
  | "group"
  | "savePath"
  | "pieces"
  | "private"
  | "infoHash"
  | "error";

export interface Sort {
  key: SortKey;
  descending: boolean;
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

function ratio(t: TorrentSummary): number {
  return t.downloaded > 0 ? t.uploaded / t.downloaded : t.uploaded > 0 ? Infinity : 0;
}

/** Bytes left to download. */
export function remainingBytes(t: TorrentSummary): number {
  return Math.max(0, Math.round(t.size * (1 - Math.max(0, Math.min(1, t.progress)))));
}

/** Primary tracker hostname, or null when the torrent has no trackers (or older daemon). */
export function primaryTracker(t: TorrentSummary): string | null {
  return t.trackers?.[0] ?? null;
}

/** Seconds left at the current rate; Infinity when not downloading. */
export function etaSeconds(t: TorrentSummary): number {
  if (t.state !== "downloading" || t.downloadRate <= 0) return Infinity;
  return (t.size * (1 - t.progress)) / t.downloadRate;
}

/** Infinity minus Infinity is NaN, which would break the sort. */
function byNumber(a: number, b: number): number {
  return a === b ? 0 : a < b ? -1 : 1;
}

function byOptionalText(a: string | null | undefined, b: string | null | undefined): number {
  const av = a ?? null;
  const bv = b ?? null;
  return av === bv ? 0 : av === null ? 1 : bv === null ? -1 : collator.compare(av, bv);
}

function byOptionalNumber(a: number | null | undefined, b: number | null | undefined): number {
  const av = a ?? -1;
  const bv = b ?? -1;
  return byNumber(av, bv);
}

function compare(a: TorrentSummary, b: TorrentSummary, key: SortKey): number {
  switch (key) {
    case "name":
      return collator.compare(a.name, b.name);
    case "label":
      return byOptionalText(a.label, b.label);
    case "group":
      return byOptionalText(a.group, b.group);
    case "tracker":
      return byOptionalText(primaryTracker(a), primaryTracker(b));
    case "error":
      return byOptionalText(a.error, b.error);
    case "infoHash":
      return collator.compare(a.infoHashV1 ?? a.infoHashV2 ?? a.id, b.infoHashV1 ?? b.infoHashV2 ?? b.id);
    case "savePath":
      return collator.compare(a.savePath, b.savePath);
    case "remaining":
      return byNumber(remainingBytes(a), remainingBytes(b));
    case "eta":
      return byNumber(etaSeconds(a), etaSeconds(b));
    case "state":
      return collator.compare(a.state, b.state);
    case "ratio":
      return byNumber(ratio(a), ratio(b));
    case "activity":
      return byNumber(a.downloadRate + a.uploadRate, b.downloadRate + b.uploadRate);
    case "peers":
      return a.peers - b.peers;
    case "seeds":
      return a.seeds - b.seeds || byOptionalNumber(a.trackerSeeds, b.trackerSeeds);
    case "trackerSeeds":
      return byOptionalNumber(a.trackerSeeds, b.trackerSeeds);
    case "trackerLeechers":
      return byOptionalNumber(a.trackerLeechers, b.trackerLeechers);
    case "downloadLimit":
      return byNumber(a.downloadLimit ?? 0, b.downloadLimit ?? 0);
    case "uploadLimit":
      return byNumber(a.uploadLimit ?? 0, b.uploadLimit ?? 0);
    case "seedingSecs":
      return byNumber(a.seedingSecs ?? 0, b.seedingSecs ?? 0);
    case "libraryBytes":
      return byNumber(a.libraryBytes ?? 0, b.libraryBytes ?? 0);
    case "pieces":
      return byNumber(a.piecesHave, b.piecesHave) || byNumber(a.piecesTotal, b.piecesTotal);
    case "private":
      return Number(a.private) - Number(b.private);
    default:
      return a[key] - b[key];
  }
}

export interface View {
  filter: StateFilter;
  label: string | null;
  tracker?: string | null;
  group?: string | null;
  search: string;
  sort: Sort;
}

/** The rows to show, in order. Ties fall back to name, then id, so the order is stable. */
export function visibleTorrents(torrents: TorrentMap, view: View): TorrentSummary[] {
  const needle = view.search.trim().toLocaleLowerCase();
  const tracker = view.tracker ?? null;
  const group = view.group ?? null;
  const rows = [...torrents.values()].filter(
    (t) =>
      matchesFilter(t, view.filter) &&
      (view.label === null || t.label === view.label) &&
      (tracker === null || (t.trackers?.includes(tracker) ?? false)) &&
      (group === null || t.group === group) &&
      (needle === "" ||
        t.name.toLocaleLowerCase().includes(needle) ||
        (t.label?.toLocaleLowerCase().includes(needle) ?? false) ||
        (t.trackers?.some((h) => h.toLocaleLowerCase().includes(needle)) ?? false)),
  );
  const dir = view.sort.descending ? -1 : 1;
  rows.sort(
    (a, b) =>
      dir * compare(a, b, view.sort.key) ||
      collator.compare(a.name, b.name) ||
      (a.id < b.id ? -1 : 1),
  );
  return rows;
}

export function countByFilter(torrents: TorrentMap): Record<StateFilter, number> {
  const counts: Record<StateFilter, number> = {
    all: 0,
    downloading: 0,
    seeding: 0,
    paused: 0,
    queued: 0,
    metadata: 0,
    checking: 0,
    moving: 0,
    error: 0,
    active: 0,
  };
  for (const t of torrents.values()) {
    counts.all++;
    counts[t.state]++;
    if (matchesFilter(t, "active")) counts.active++;
  }
  return counts;
}

export function labels(torrents: TorrentMap): Array<[string, number]> {
  const counts = new Map<string, number>();
  for (const t of torrents.values()) {
    if (t.label) counts.set(t.label, (counts.get(t.label) ?? 0) + 1);
  }
  return [...counts.entries()].sort((a, b) => collator.compare(a[0], b[0]));
}

export function trackers(torrents: TorrentMap): Array<[string, number]> {
  const counts = new Map<string, number>();
  for (const t of torrents.values()) {
    for (const host of t.trackers ?? []) {
      counts.set(host, (counts.get(host) ?? 0) + 1);
    }
  }
  return [...counts.entries()].sort((a, b) => collator.compare(a[0], b[0]));
}

export function groups(torrents: TorrentMap): Array<[string, number]> {
  const counts = new Map<string, number>();
  for (const t of torrents.values()) {
    if (t.group) counts.set(t.group, (counts.get(t.group) ?? 0) + 1);
  }
  return [...counts.entries()].sort((a, b) => collator.compare(a[0], b[0]));
}
