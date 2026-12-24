// The client side of the sync protocol: a snapshot, then patches that each advance the
// revision by exactly one. Anything else means we missed something and must resubscribe.


import type { SyncMessage } from "../api/generated/SyncMessage";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatLocale } from "../i18n/format";
import { downloadOf, isPaused } from "./downloads";

export type TorrentMap = ReadonlyMap<string, TorrentSummary>;

export interface SyncState {
  /** `null` until the first snapshot arrives. */
  revision: number | null;
  /** What the list shows. While a snapshot arrives in parts, the parts so far, laid over
   * whatever was shown before (so a resync doesn't empty the list). */
  torrents: TorrentMap;
  /** While a snapshot arrives in parts: how many torrents of how many have come. */
  loading: { received: number; total: number } | null;
  /** A whole snapshot has arrived at some point, so `torrents` holds the full list, even
   * while a newer snapshot is loading over it. */
  complete: boolean;
  /** The snapshot being assembled, exactly; it replaces `torrents` when complete. */
  pending: TorrentMap | null;
}

export const initialSyncState: SyncState = { revision: null, torrents: new Map(), loading: null, complete: false, pending: null };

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
  if (now >= total) return { revision, torrents: pending, loading: null, complete: true, pending: null };
  const shown = new Map(state.torrents);
  for (const t of part) shown.set(t.id, t);
  return { revision, torrents: shown, loading: { received: now, total }, complete: state.complete, pending };
}

export function applySync(state: SyncState, msg: Exclude<SyncMessage, { type: "downloads" }>): ApplyResult {
  switch (msg.type) {
    case "snapshot":
      return { ok: true, state: snapshotPart(state, msg.revision, new Map(), 0, msg.torrents, msg.total ?? 0) };
    case "snapshotPart":
      if (state.pending === null || state.loading === null || state.revision === null) {
        // oxlint-disable-next-line lingui/no-unlocalized-strings -- for the console
        return { ok: false, reason: "snapshot part without a snapshot" };
      }
      return { ok: true, state: snapshotPart(state, state.revision, state.pending, state.loading.received, msg.torrents, state.loading.total) };
    case "patch": {
      if (state.revision === null) {
        // oxlint-disable-next-line lingui/no-unlocalized-strings -- for the console
        return { ok: false, reason: "patch before snapshot" };
      }
      if (state.pending !== null) {
        // oxlint-disable-next-line lingui/no-unlocalized-strings -- for the console
        return { ok: false, reason: "patch before the snapshot's last part" };
      }
      if (msg.revision !== state.revision + 1) {
        return {
          ok: false,
          // oxlint-disable-next-line lingui/no-unlocalized-strings -- for the console
          reason: `expected revision ${state.revision + 1}, got ${msg.revision}`,
        };
      }
      const torrents = new Map(state.torrents);
      for (const t of msg.upserted) torrents.set(t.id, t);
      for (const id of msg.removed) torrents.delete(id);
      return { ok: true, state: { revision: msg.revision, torrents, loading: null, complete: true, pending: null } };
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

export type ExcludeStateFilter = Exclude<StateFilter, "all">;
export type CategoryFilterKind = "label" | "tag" | "group" | "tracker";

export function matchesFilter(t: TorrentSummary, filter: StateFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "active":
      return t.downloadRate > 0 || t.uploadRate > 0;
    case "paused":
      return isPaused(t);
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
  | "speed"
  | "activity"
  | "peers"
  | "seeds"
  | "trackerSeeds"
  | "trackerLeechers"
  | "ratio"
  | "addedAt"
  | "completedAt"
  | "importedAt"
  | "eta"
  | "downloaded"
  | "uploaded"
  | "seedingSecs"
  | "downloadLimit"
  | "uploadLimit"
  | "libraryBytes"
  | "tracker"
  | "label"
  | "tags"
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

const collator = new Intl.Collator(formatLocale(), { numeric: true, sensitivity: "base" });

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

/** The order of two tag lists, first tag first; no tags come last. */
function byTags(a: readonly string[], b: readonly string[]): number {
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    const order = collator.compare(a[i]!, b[i]!);
    if (order !== 0) return order;
  }
  if (a.length === 0 || b.length === 0) return byNumber(b.length, a.length);
  return byNumber(a.length, b.length);
}

function compare(a: TorrentSummary, b: TorrentSummary, key: SortKey): number {
  switch (key) {
    case "name":
      return collator.compare(a.name, b.name);
    case "label":
      return byOptionalText(a.label, b.label);
    case "tags":
      return byTags(a.tags ?? [], b.tags ?? []);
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
      return collator.compare(a.state, b.state) || byNumber(a.progress, b.progress);
    case "ratio":
      return byNumber(ratio(a), ratio(b));
    case "speed":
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
    case "completedAt":
      return byOptionalNumber(a.completedAt, b.completedAt);
    case "importedAt":
      return byOptionalNumber(a.importedAt, b.importedAt);
    case "private":
      return Number(a.private) - Number(b.private);
    default:
      return a[key] - b[key];
  }
}

export interface View {
  filter: StateFilter;
  excludeFilters?: readonly ExcludeStateFilter[];
  label: string | null;
  excludeLabels?: readonly string[];
  /** Tags a torrent must have: all of them. */
  tags?: readonly string[];
  excludeTags?: readonly string[];
  tracker?: string | null;
  excludeTrackers?: readonly string[];
  group?: string | null;
  excludeGroups?: readonly string[];
  search: string;
  sort: Sort;
}

export interface SearchQuery {
  include: string[];
  exclude: string[];
}

/**
 * Split a search box string into positive and negated (`-term` / `-"phrase"`) terms.
 * Hyphens inside words (like `ubuntu-24.04`) stay literal; a lone `-` is ignored.
 */
export function parseSearchQuery(raw: string): SearchQuery {
  const include: string[] = [];
  const exclude: string[] = [];
  const s = raw.trim();
  let i = 0;
  while (i < s.length) {
    while (i < s.length && /\s/.test(s[i]!)) i++;
    if (i >= s.length) break;

    let negated = false;
    if (s[i] === "-") {
      negated = true;
      i++;
      if (i >= s.length || /\s/.test(s[i]!)) continue;
    }

    let term = "";
    if (s[i] === '"') {
      i++;
      const start = i;
      while (i < s.length && s[i] !== '"') i++;
      term = s.slice(start, i);
      if (i < s.length && s[i] === '"') i++;
    } else {
      const start = i;
      while (i < s.length && !/\s/.test(s[i]!)) i++;
      term = s.slice(start, i);
    }

    const lowered = term.toLocaleLowerCase();
    if (lowered.length === 0) continue;
    (negated ? exclude : include).push(lowered);
  }
  return { include, exclude };
}

/** Whether `haystacks` satisfies every included term and none of the excluded terms. */
export function matchesSearch(haystacks: readonly (string | null | undefined)[], query: SearchQuery): boolean {
  if (query.include.length === 0 && query.exclude.length === 0) return true;
  const lowered: string[] = [];
  for (const h of haystacks) {
    if (h) lowered.push(h.toLocaleLowerCase());
  }
  for (const term of query.include) {
    if (!lowered.some((h) => h.includes(term))) return false;
  }
  for (const term of query.exclude) {
    if (lowered.some((h) => h.includes(term))) return false;
  }
  return true;
}

/** Set the positive status filter, clearing incompatible status exclusions. */
export function setStatusFilter(view: View, filter: StateFilter): View {
  if (filter === "all") {
    return { ...view, filter: "all", excludeFilters: [] };
  }
  const prev = view.excludeFilters ?? [];
  // Concrete states are mutually exclusive, whereas `active` can combine with any state
  // (e.g. "Seeding" + not "Active" for idle seeds, or "Active" + not "Seeding").
  const excludeFilters = prev.filter((f) => f !== filter && (filter === "active" || f === "active"));
  return { ...view, filter, excludeFilters };
}

/** Toggle excluding a status in the sidebar/menu. */
export function toggleExcludeStatus(view: View, status: ExcludeStateFilter): View {
  const prev = view.excludeFilters ?? [];
  if (prev.includes(status)) {
    return { ...view, excludeFilters: prev.filter((f) => f !== status) };
  }
  const dropInclude =
    view.filter === status || (view.filter !== "all" && view.filter !== "active" && status !== "active");
  return {
    ...view,
    filter: dropInclude ? "all" : view.filter,
    excludeFilters: [...prev, status],
  };
}

/** Whether a torrent has this label, tag, group, or tracker. */
export function hasCategory(t: TorrentSummary, kind: CategoryFilterKind, value: string): boolean {
  switch (kind) {
    case "label":
      return t.label === value;
    case "tag":
      return t.tags?.includes(value) ?? false;
    case "group":
      return t.group === value;
    case "tracker":
      return t.trackers?.includes(value) ?? false;
  }
}

/** What the view asks for in one section of the sidebar: the values shown, and left out. */
export function categoryFilter(view: View, kind: CategoryFilterKind): { included: readonly string[]; excluded: readonly string[] } {
  const one = (value: string | null | undefined) => (value ? [value] : []);
  switch (kind) {
    case "label":
      return { included: one(view.label), excluded: view.excludeLabels ?? [] };
    case "tag":
      return { included: view.tags ?? [], excluded: view.excludeTags ?? [] };
    case "group":
      return { included: one(view.group), excluded: view.excludeGroups ?? [] };
    case "tracker":
      return { included: one(view.tracker), excluded: view.excludeTrackers ?? [] };
  }
}

/** Ask for one more tag, or stop asking for it; the others stay. */
export function toggleTagFilter(view: View, tag: string): View {
  const tags = view.tags ?? [];
  if (tags.includes(tag)) return { ...view, tags: tags.filter((t) => t !== tag) };
  return { ...view, tags: [...tags, tag], excludeTags: (view.excludeTags ?? []).filter((t) => t !== tag) };
}

/** Set a positive label, tag, group, or tracker filter (or `null` to clear that section). */
export function setCategoryFilter(view: View, kind: CategoryFilterKind, value: string | null): View {
  if (kind === "label") {
    return { ...view, label: value, excludeLabels: [] };
  }
  if (kind === "group") {
    return { ...view, group: value, excludeGroups: [] };
  }
  if (kind === "tag") {
    if (value === null) return { ...view, tags: [], excludeTags: [] };
    // A torrent can have many tags, so keep exclusions on *other* tags.
    return { ...view, tags: [value], excludeTags: (view.excludeTags ?? []).filter((t) => t !== value) };
  }
  if (value === null) {
    return { ...view, tracker: null, excludeTrackers: [] };
  }
  // A torrent can have multiple trackers, so keep exclusions on *other* trackers.
  const excludeTrackers = (view.excludeTrackers ?? []).filter((t) => t !== value);
  return { ...view, tracker: value, excludeTrackers };
}

/** Toggle excluding a label, tag, group, or tracker. */
export function toggleExcludeCategory(view: View, kind: CategoryFilterKind, value: string): View {
  if (kind === "label") {
    const prev = view.excludeLabels ?? [];
    if (prev.includes(value)) return { ...view, excludeLabels: prev.filter((v) => v !== value) };
    return { ...view, label: null, excludeLabels: [...prev, value] };
  }
  if (kind === "group") {
    const prev = view.excludeGroups ?? [];
    if (prev.includes(value)) return { ...view, excludeGroups: prev.filter((v) => v !== value) };
    return { ...view, group: null, excludeGroups: [...prev, value] };
  }
  if (kind === "tag") {
    const prev = view.excludeTags ?? [];
    if (prev.includes(value)) return { ...view, excludeTags: prev.filter((v) => v !== value) };
    return { ...view, tags: (view.tags ?? []).filter((t) => t !== value), excludeTags: [...prev, value] };
  }
  const prev = view.excludeTrackers ?? [];
  if (prev.includes(value)) return { ...view, excludeTrackers: prev.filter((v) => v !== value) };
  return {
    ...view,
    tracker: view.tracker === value ? null : view.tracker,
    excludeTrackers: [...prev, value],
  };
}

/** Clear all filters, exclusions, and search text while preserving sort. */
export function clearAllViewFilters(view: View): View {
  return {
    ...view,
    filter: "all",
    excludeFilters: [],
    label: null,
    excludeLabels: [],
    tags: [],
    excludeTags: [],
    group: null,
    excludeGroups: [],
    tracker: null,
    excludeTrackers: [],
    search: "",
  };
}

/** Whether a torrent passes the view's filters. */
function viewFilter(view: View): (t: TorrentSummary) => boolean {
  const query = parseSearchQuery(view.search);
  const tracker = view.tracker ?? null;
  const group = view.group ?? null;
  const excludeFilters = view.excludeFilters ?? [];
  const excludeLabels = view.excludeLabels ?? [];
  const wantedTags = view.tags ?? [];
  const excludeTags = view.excludeTags ?? [];
  const excludeGroups = view.excludeGroups ?? [];
  const excludeTrackers = view.excludeTrackers ?? [];
  return (t) =>
    matchesFilter(t, view.filter) &&
    (excludeFilters.length === 0 || !excludeFilters.some((f) => matchesFilter(t, f))) &&
    (view.label === null || t.label === view.label) &&
    (excludeLabels.length === 0 || t.label === null || !excludeLabels.includes(t.label)) &&
    wantedTags.every((tag) => hasCategory(t, "tag", tag)) &&
    !excludeTags.some((tag) => hasCategory(t, "tag", tag)) &&
    (tracker === null || (t.trackers?.includes(tracker) ?? false)) &&
    (excludeTrackers.length === 0 || !excludeTrackers.some((ex) => t.trackers?.includes(ex) ?? false)) &&
    (group === null || t.group === group) &&
    (excludeGroups.length === 0 || t.group === null || !excludeGroups.includes(t.group)) &&
    matchesSearch([t.name, t.label, ...(t.tags ?? []), t.group, ...(t.trackers ?? []), downloadOf(t)?.host], query);
}

/** How many torrents the view's filters leave. */
export function countVisible(torrents: TorrentMap, view: View): number {
  const shown = viewFilter(view);
  let n = 0;
  for (const t of torrents.values()) if (shown(t)) n++;
  return n;
}

/** The rows to show, in order. Ties fall back to name, then id, so the order is stable. */
export function visibleTorrents(torrents: TorrentMap, view: View): TorrentSummary[] {
  const rows = [...torrents.values()].filter(viewFilter(view));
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
    if (matchesFilter(t, t.state)) counts[t.state]++;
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

export function tags(torrents: TorrentMap): Array<[string, number]> {
  const counts = new Map<string, number>();
  for (const t of torrents.values()) {
    for (const tag of t.tags ?? []) counts.set(tag, (counts.get(tag) ?? 0) + 1);
  }
  return [...counts.entries()].sort((a, b) => collator.compare(a[0], b[0]) || (a[0] < b[0] ? -1 : 1));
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
