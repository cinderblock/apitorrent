// Pure state and matching helpers for the Add Torrent dialog.

import { t as tr } from "@lingui/core/macro";

import type { AddOptions } from "../api/generated/AddOptions";
import type { AddSource } from "../api/generated/AddSource";
import type { AddTorrentRequest } from "../api/generated/AddTorrentRequest";
import type { FileOrder } from "../api/generated/FileOrder";
import type { MoveCompleted } from "../api/generated/MoveCompleted";
import type { PreviewFile } from "../api/generated/PreviewFile";
import type { SearchResult } from "../api/generated/SearchResult";
import type { SeedLimits } from "../api/generated/SeedLimits";
import type { SpaceMatchReason } from "../api/generated/SpaceMatchReason";
import type { SpaceMatchRules } from "../api/generated/SpaceMatchRules";
import type { SpaceSuggestion } from "../api/generated/SpaceSuggestion";
import type { SpaceView } from "../api/generated/SpaceView";
import type { TorrentLimits } from "../api/generated/TorrentLimits";
import type { TorrentNetwork } from "../api/generated/TorrentNetwork";
import type { TopFolder } from "../api/generated/TopFolder";
import type { TorrentPreview } from "../api/generated/TorrentPreview";
import type { Unpack } from "../api/generated/Unpack";
import type { UnwantedPolicy } from "../api/generated/UnwantedPolicy";
import { NO_MOVE, fileOrderOf, trimMove, type FileOrderBy } from "./fileSettings";
import { NO_SEED_LIMITS } from "./SeedLimitsFields";
import { NO_UNPACK, trimUnpack } from "./unpackModel";

export interface AddAdvancedState {
  /** Leave out the files the server's patterns skip. */
  skipFiles: boolean;
  topFolder: "follow" | TopFolder;
  fileOrder: "follow" | FileOrderBy;
  sequential: boolean;
  firstLast: boolean;
  superSeed: boolean;
  queueTop: boolean;
  unwantedPolicy: UnwantedPolicy;
  /** KiB/s; empty for no limit of its own. */
  downloadKib: string;
  /** KiB/s; empty for no limit of its own. */
  uploadKib: string;
  /** Empty for server default. */
  maxConnections: string;
  /** Empty for server default. */
  uploadSlots: string;
  seedMode: "follow" | "custom";
  seedLimits: SeedLimits;
  moveMode: "follow" | "off" | "custom";
  moveCompleted: MoveCompleted;
  unpackMode: "follow" | "off" | "custom";
  unpack: Unpack;
  /** `follow`: as its trackers suggest. */
  network: "follow" | TorrentNetwork;
}

/** The options `AddAdvancedState` holds, as they are sent. */
type AdvancedOptions = Omit<AddOptions, "savePath" | "paused" | "label" | "tags">;

export const DEFAULT_ADVANCED: AddAdvancedState = {
  skipFiles: true,
  topFolder: "follow",
  fileOrder: "follow",
  sequential: false,
  firstLast: false,
  superSeed: false,
  queueTop: false,
  unwantedPolicy: "hold",
  downloadKib: "",
  uploadKib: "",
  maxConnections: "",
  uploadSlots: "",
  seedMode: "follow",
  seedLimits: NO_SEED_LIMITS,
  moveMode: "follow",
  moveCompleted: { ...NO_MOVE, enabled: true },
  unpackMode: "follow",
  unpack: { ...NO_UNPACK, enabled: true },
  network: "follow",
};

export interface FolderPreset {
  path: string;
  label: string;
  kind: "default" | "root" | "labelRule" | "recent";
}

export interface EffectiveSavePath {
  path: string;
  source: "custom" | "labelRule" | "spaceDefault" | "serverDefault";
  ruleLabel?: string;
}

/**
 * The unique `magnet:?` links and `http(s)` URLs in free-form text (one per line, or with
 * spaces between), in order.
 */
export function extractLinks(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/\s+/)) {
    const trimmed = part.trim();
    if (!trimmed.toLowerCase().startsWith("magnet:?") && !isWebUrl(trimmed)) continue;
    if (!seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return out;
}

/** Whether a link is an `http(s)` URL with a host name, not a magnet link. */
export function isWebUrl(link: string): boolean {
  return /^https?:\/\/[^/?#]/i.test(link) && URL.canParse(link);
}

/** What to call a URL before the server has looked at it: the file it names, or its host. */
export function urlName(url: string): string {
  const { hostname, pathname } = new URL(url);
  const file = pathname.split("/").filter(Boolean).at(-1);
  if (!file) return hostname;
  try {
    return decodeURIComponent(file);
  } catch {
    return file;
  }
}

/** Something to add that the server looks at first: a link, or a search result. */
export interface Wanted {
  /** The link itself, or the search's id and the result's. */
  key: string;
  kind: "magnet" | "url" | "result";
  source: AddSource;
  /** A search result that is a Usenet post. */
  usenet?: boolean;
  /** What is known before the server has looked at it. */
  name: string;
  trackers: string[];
  totalSize: number | null;
}

export function wantedLink(link: string): Wanted {
  return isWebUrl(link)
    ? { key: link, kind: "url", source: { kind: "url", url: link }, name: urlName(link), trackers: [], totalSize: null }
    : { key: link, kind: "magnet", source: { kind: "magnet", uri: link }, ...parseMagnetQuick(link) };
}

/** A result of the search with id `search`. */
export function wantedResult(search: string, { id, kind, title, size }: SearchResult): Wanted {
  return {
    key: `${search}/${id}`,
    kind: "result",
    source: { kind: "search", search, result: id },
    usenet: kind === "usenet",
    name: title,
    trackers: [],
    totalSize: size,
  };
}

/** Extract a lowercase hostname from a tracker URL or bare domain. */
export function normalizeTrackerHost(raw: string): string | null {
  const s = raw.trim();
  if (!s) return null;
  if (s.includes("://")) {
    try {
      const host = new URL(s).hostname.replace(/\.+$/, "").toLowerCase();
      return host || null;
    } catch {
      return null;
    }
  }
  const stripped = s.replace(/^\*?\./, "").split("/")[0] ?? "";
  const host = stripped.split(":")[0]?.trim().replace(/\.+$/, "").toLowerCase() ?? "";
  return host || null;
}

/** Quick client-side parse of a magnet URI for instant display before `/torrents/inspect` returns. */
export function parseMagnetQuick(uri: string): {
  name: string;
  trackers: string[];
  totalSize: number | null;
} {
  const q = uri.indexOf("?");
  if (q === -1) return { name: tr`Magnet link`, trackers: [], totalSize: null };
  const params = new URLSearchParams(uri.slice(q + 1));
  const dn = params.get("dn")?.trim() || "";
  const xt = params.get("xt")?.trim() || "";
  const xlRaw = params.get("xl");
  const xl = xlRaw ? Number(xlRaw) : Number.NaN;
  const trackers: string[] = [];
  for (const tr of params.getAll("tr")) {
    const host = normalizeTrackerHost(tr);
    if (host && !trackers.includes(host)) trackers.push(host);
  }
  const fallbackName = xt.replace(/^urn:bt(?:ih|mh):/i, "") || tr`Magnet link`;
  return {
    name: dn || fallbackName,
    trackers,
    totalSize: Number.isFinite(xl) && xl > 0 ? xl : null,
  };
}

/** Split comma- or newline-separated rule entries, trimming and dropping empties. */
export function parseRuleList(raw: string): string[] {
  return raw
    .split(/[\r\n,]+/)
    .map((s) => s.trim())
    .filter((s) => s !== "");
}

/** Format one match reason as a short human-readable pill label. */
export function formatMatchReason(reason: SpaceMatchReason): string {
  switch (reason.kind) {
    case "tracker":
      return tr`tracker ${{ rule: reason.rule }}`;
    case "keyword":
      return `"${reason.rule}"`;
    case "fileType":
      return `.${reason.rule}`;
  }
}

/**
 * Combine server suggestions across one or more inspected torrents into a single
 * recommended space, aggregating scores and deduplicating reasons.
 */
export function combineSpaceSuggestions(
  previews: readonly TorrentPreview[],
  writableIds: ReadonlySet<number>,
): SpaceSuggestion | null {
  const bySpace = new Map<number, SpaceSuggestion>();
  for (const p of previews) {
    const s = p.suggestedSpace;
    if (!s || !writableIds.has(s.spaceId)) continue;
    const prev = bySpace.get(s.spaceId);
    if (!prev) {
      bySpace.set(s.spaceId, { ...s, reasons: [...s.reasons] });
      continue;
    }
    const mergedReasons = [...prev.reasons];
    for (const r of s.reasons) {
      if (!mergedReasons.some((m) => m.kind === r.kind && m.rule === r.rule)) {
        mergedReasons.push(r);
      }
    }
    bySpace.set(s.spaceId, {
      ...prev,
      score: prev.score + s.score,
      reasons: mergedReasons,
      defaultLabel: prev.defaultLabel ?? s.defaultLabel,
    });
  }
  let best: SpaceSuggestion | null = null;
  for (const cand of bySpace.values()) {
    if (
      !best ||
      cand.score > best.score ||
      (cand.score === best.score && cand.reasons.length > best.reasons.length) ||
      (cand.score === best.score &&
        cand.reasons.length === best.reasons.length &&
        cand.spaceId < best.spaceId)
    ) {
      best = cand;
    }
  }
  return best;
}

function isAbsolutePath(path: string): boolean {
  return path.startsWith("/") || /^[a-zA-Z]:[\\/]/.test(path) || path.startsWith("\\\\");
}

function joinPath(base: string, rel: string): string {
  if (!base) return rel;
  const sep = base.includes("\\") && !base.includes("/") ? "\\" : "/";
  const cleanBase = base.replace(/[\\/]+$/, "");
  const cleanRel = rel.replace(/^[\\/]+/, "").replace(/[\\/]+/g, sep);
  return `${cleanBase}${sep}${cleanRel}`;
}

/** Resolve the folder a torrent will land in for `space`, given optional `customPath` and `label`. */
export function resolveEffectiveSavePath(
  space: SpaceView | null,
  customPath: string,
  label: string,
): EffectiveSavePath {
  const typed = customPath.trim();
  if (typed) return { path: typed, source: "custom" };
  const trimmedLabel = label.trim();
  if (space && trimmedLabel) {
    const rule = space.folderRules.find((r) => r.label === trimmedLabel);
    if (rule) {
      const resolved = isAbsolutePath(rule.folder) ? rule.folder : joinPath(space.downloadDir, rule.folder);
      return { path: resolved, source: "labelRule", ruleLabel: rule.label };
    }
  }
  if (space?.downloadDir) return { path: space.downloadDir, source: "spaceDefault" };
  return { path: "", source: "serverDefault" };
}

function normalizeForPrefix(path: string): string {
  const unified = path.trim().replace(/\\/g, "/").replace(/\/+$/, "");
  // Keep root `/` intact.
  return unified === "" && path.trim().startsWith("/") ? "/" : unified;
}

/** Whether `path` lies inside at least one of `roots` (always true when `roots` is empty). */
export function isPathWithinRoots(path: string, roots: readonly string[]): boolean {
  if (roots.length === 0) return true;
  const p = normalizeForPrefix(path);
  if (!p) return true;
  const caseInsensitive = /^[a-zA-Z]:\//.test(p);
  const cmpP = caseInsensitive ? p.toLowerCase() : p;
  return roots.some((root) => {
    const r = normalizeForPrefix(root);
    if (!r) return false;
    const cmpR = caseInsensitive ? r.toLowerCase() : r;
    if (cmpR === "/") return cmpP.startsWith("/");
    return cmpP === cmpR || cmpP.startsWith(`${cmpR}/`);
  });
}

/** Build deduplicated quick-pick folder presets for the selected space. */
export function buildFolderPresets(space: SpaceView | null, recentFolders: readonly string[]): FolderPreset[] {
  const out: FolderPreset[] = [];
  const seen = new Set<string>();
  const add = (path: string, label: string, kind: FolderPreset["kind"]) => {
    const trimmed = path.trim();
    if (!trimmed) return;
    const key = normalizeForPrefix(trimmed);
    if (seen.has(key)) return;
    seen.add(key);
    out.push({ path: trimmed, label, kind });
  };

  if (space) {
    if (space.downloadDir) add(space.downloadDir, tr`Default`, "default");
    for (const root of space.storageRoots) {
      add(root, shortFolderName(root), "root");
    }
    for (const rule of space.folderRules) {
      const full = isAbsolutePath(rule.folder) ? rule.folder : joinPath(space.downloadDir, rule.folder);
      add(full, tr`Label: ${{ label: rule.label }}`, "labelRule");
    }
  }

  let recentAdded = 0;
  const roots = space?.storageRoots ?? [];
  for (const folder of recentFolders) {
    if (recentAdded >= 5) break;
    if (!isPathWithinRoots(folder, roots)) continue;
    const before = out.length;
    add(folder, shortFolderName(folder), "recent");
    if (out.length > before) recentAdded++;
  }
  return out;
}

function shortFolderName(path: string): string {
  const parts = path.split(/[\\/]+/).filter(Boolean);
  return parts.length >= 2 ? `${parts[parts.length - 2]}/${parts[parts.length - 1]}` : (parts[0] ?? path);
}

/** Count how many advanced options differ from their defaults. */
export function countCustomizedAdvanced(adv: AddAdvancedState): number {
  let n = 0;
  if (!adv.skipFiles) n++;
  if (adv.topFolder !== "follow") n++;
  if (adv.fileOrder !== "follow") n++;
  if (adv.sequential) n++;
  if (adv.firstLast) n++;
  if (adv.superSeed) n++;
  if (adv.queueTop) n++;
  if (adv.unwantedPolicy !== "hold") n++;
  if (adv.downloadKib.trim() !== "" && Number(adv.downloadKib) > 0) n++;
  if (adv.uploadKib.trim() !== "" && Number(adv.uploadKib) > 0) n++;
  if (adv.maxConnections.trim() !== "" && Number(adv.maxConnections) > 0) n++;
  if (adv.uploadSlots.trim() !== "" && Number(adv.uploadSlots) > 0) n++;
  if (adv.seedMode === "custom") n++;
  if (adv.moveMode !== "follow") n++;
  if (adv.network !== "follow") n++;
  return n;
}

function positiveInt(raw: string): number | null {
  const t = raw.trim();
  if (!t) return null;
  const n = Math.floor(Number(t));
  return Number.isFinite(n) && n > 0 ? n : null;
}

/** The advanced options as they are sent, leaving out those at their defaults. In the server's
    order, so unchanged watch folders compare as equal. */
export function advancedOptions(adv: AddAdvancedState): AdvancedOptions {
  const downKib = positiveInt(adv.downloadKib) ?? 0;
  const upKib = positiveInt(adv.uploadKib) ?? 0;
  const maxConnections = positiveInt(adv.maxConnections);
  const uploadSlots = positiveInt(adv.uploadSlots);
  const hasLimits = downKib > 0 || upKib > 0 || maxConnections !== null || uploadSlots !== null;
  const limits: TorrentLimits | undefined = hasLimits
    ? {
        downloadRate: downKib * 1024,
        uploadRate: upKib * 1024,
        maxConnections,
        uploadSlots,
      }
    : undefined;

  const fileOrder: FileOrder | undefined =
    adv.fileOrder === "follow" ? undefined : fileOrderOf(adv.fileOrder);

  const seedLimits: SeedLimits | undefined = adv.seedMode === "custom" ? adv.seedLimits : undefined;

  const moveCompleted: MoveCompleted | undefined =
    adv.moveMode === "follow"
      ? undefined
      : adv.moveMode === "off"
        ? { ...NO_MOVE, enabled: false }
        : { ...adv.moveCompleted, enabled: true };

  return {
    ...(adv.skipFiles ? {} : { skipFiles: false }),
    ...(adv.topFolder === "follow" ? {} : { topFolder: adv.topFolder }),
    unwantedPolicy: adv.unwantedPolicy,
    ...(limits ? { limits } : {}),
    ...(seedLimits ? { seedLimits } : {}),
    ...(fileOrder ? { fileOrder } : {}),
    ...(adv.sequential ? { sequential: true } : {}),
    ...(adv.firstLast ? { firstLast: true } : {}),
    ...(adv.superSeed ? { superSeed: true } : {}),
    ...(moveCompleted ? { moveCompleted } : {}),
    ...(adv.unpackMode === "follow" ? {} : { unpack: adv.unpackMode === "off" ? NO_UNPACK : { ...adv.unpack, enabled: true } }),
    ...(adv.queueTop ? { queueTop: true } : {}),
    ...(adv.network === "follow" ? {} : { network: adv.network }),
  };
}

/** The reverse of `advancedOptions`: the fields for options that were saved. */
export function advancedFrom(o: AdvancedOptions): AddAdvancedState {
  const kib = (rate: number | undefined) => (rate ? String(Math.max(1, Math.round(rate / 1024))) : "");
  const move = o.moveCompleted;
  return {
    ...DEFAULT_ADVANCED,
    skipFiles: o.skipFiles ?? true,
    topFolder: o.topFolder ?? "follow",
    fileOrder: o.fileOrder && o.fileOrder.by !== "manual" ? o.fileOrder.by : "follow",
    sequential: o.sequential ?? false,
    firstLast: o.firstLast ?? false,
    superSeed: o.superSeed ?? false,
    queueTop: o.queueTop ?? false,
    network: o.network ?? "follow",
    unwantedPolicy: o.unwantedPolicy ?? "hold",
    downloadKib: kib(o.limits?.downloadRate),
    uploadKib: kib(o.limits?.uploadRate),
    maxConnections: o.limits?.maxConnections ? String(o.limits.maxConnections) : "",
    uploadSlots: o.limits?.uploadSlots ? String(o.limits.uploadSlots) : "",
    ...(o.seedLimits ? { seedMode: "custom", seedLimits: o.seedLimits } : {}),
    ...(move ? (move.enabled ? { moveMode: "custom", moveCompleted: move } : { moveMode: "off" }) : {}),
    ...(o.unpack ? (o.unpack.enabled ? { unpackMode: "custom", unpack: o.unpack } : { unpackMode: "off" }) : {}),
  };
}

/** Build the wire payload fields for `AddTorrentRequest` (excluding `source`). */
export function buildAddOptions(
  base: { savePath: string; paused: boolean; label: string; tags?: readonly string[] },
  adv: AddAdvancedState,
  files: FileChoice | null,
): Omit<AddTorrentRequest, "source"> {
  const { moveCompleted, unpack, ...options } = advancedOptions(adv);
  return {
    savePath: base.savePath.trim() || null,
    paused: base.paused,
    label: base.label.trim() || null,
    ...(base.tags && base.tags.length > 0 ? { tags: [...base.tags] } : {}),
    filePriorities: files?.filePriorities ?? null,
    ...options,
    ...(files?.skipFiles === undefined ? {} : { skipFiles: files.skipFiles }),
    unwantedPolicy: adv.unwantedPolicy,
    ...(moveCompleted ? { moveCompleted: trimMove(moveCompleted) } : {}),
    ...(unpack ? { unpack: trimUnpack(unpack) } : {}),
  };
}

/** Which files to download, as it is sent. */
type FileChoice = Pick<AddTorrentRequest, "filePriorities" | "skipFiles">;

/** A file's priority in the dialog: as picked, else skipped by the server's patterns (unless
 * they are left out this time), else normal. */
export function filePriority(file: PreviewFile, picked: ReadonlyMap<number, number>, skip: boolean): number {
  return picked.get(file.index) ?? (skip && file.skippedBy ? 0 : 4);
}

/**
 * What to send for the files picked: `null` when that is what the server does by itself. The
 * array matches `preview.fileCount`, pad slots included. As long as every file its patterns skip
 * stays skipped, the server skips those itself, so that it remembers why.
 */
export function fileChoice(
  preview: TorrentPreview | null | undefined,
  picked: ReadonlyMap<number, number>,
  skip: boolean,
): FileChoice | null {
  if (!preview || !preview.hasMetadata || preview.fileCount === 0) return null;
  const matched = skip ? preview.files.filter((f) => f.skippedBy) : [];
  const asMatched = matched.every((f) => filePriority(f, picked, skip) === 0);
  const wanted = (f: PreviewFile) => (asMatched && skip && f.skippedBy ? 4 : filePriority(f, picked, skip));
  if (asMatched && preview.files.every((f) => wanted(f) === 4)) return null;
  const filePriorities = new Array<number>(preview.fileCount).fill(4);
  for (const f of preview.files) filePriorities[f.index] = wanted(f);
  return { filePriorities, skipFiles: asMatched && matched.length > 0 };
}

/** Count selected files and bytes for a preview, and those the server's patterns skip. */
export function selectedFilesSummary(
  preview: TorrentPreview,
  picked: ReadonlyMap<number, number>,
  skip: boolean,
): { selectedCount: number; totalCount: number; selectedBytes: number; totalBytes: number; skippedByPattern: number } {
  let selectedCount = 0;
  let skippedByPattern = 0;
  let selectedBytes = 0;
  let totalBytes = 0;
  for (const f of preview.files) {
    totalBytes += f.length;
    if (filePriority(f, picked, skip) > 0) {
      selectedCount++;
      selectedBytes += f.length;
    } else if (skip && f.skippedBy) {
      skippedByPattern++;
    }
  }
  return {
    selectedCount,
    totalCount: preview.files.length,
    selectedBytes,
    totalBytes,
    skippedByPattern,
  };
}

/** Return updated match rules with `tracker` appended (if not already covered). */
export function addTrackerToMatchRules(existing: SpaceMatchRules, tracker: string): SpaceMatchRules {
  const norm = normalizeTrackerHost(tracker);
  if (!norm) return existing;
  if (existing.trackers.some((t) => normalizeTrackerHost(t) === norm)) return existing;
  return {
    ...existing,
    trackers: [...existing.trackers, norm],
  };
}

/** Whether a file is an NZB file, which lists what to download from Usenet. */
export const isNzbName = (name: string) => /\.nzb$/i.test(name);

/** Whether a file is one that can be added. */
export const isAddable = (name: string) => /\.(torrent|nzb)$/i.test(name);
