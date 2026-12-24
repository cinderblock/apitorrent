// Downloads that aren't torrents, as rows of the same list. A row looks like a torrent's to
// what sorts, filters, and shows rows; `downloadOf` tells the two apart where it matters.

import { api } from "../api/client";
import type { BulkReport } from "../api/generated/BulkReport";
import type { DownloadSummary } from "../api/generated/DownloadSummary";
import type { TagEdit } from "../api/generated/TagEdit";
import type { TorrentState } from "../api/generated/TorrentState";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import type { RemovedFiles } from "../components/trash";
import { eachOf } from "./bulkEdit";
import type { TorrentMap } from "./torrents";

interface DownloadRow extends TorrentSummary {
  download: DownloadSummary;
}

/** Row ids of downloads, which no torrent's id begins with. */
const PREFIX = "download/";

export const isDownloadId = (id: string) => id.startsWith(PREFIX);

/** The id the server knows a row by. */
export const serverId = (id: string) => (isDownloadId(id) ? id.slice(PREFIX.length) : id);

/** The download a row stands for, or `null` for a torrent's row. */
export function downloadOf(row: object): DownloadSummary | null {
  return "download" in row ? (row as DownloadRow).download : null;
}

/** Whether a row waits for someone to resume it. A complete download doesn't. */
export function isPaused(row: TorrentSummary): boolean {
  return row.state === "paused" && downloadOf(row)?.state !== "complete";
}

/** Whether a row could be paused. */
export function isRunning(row: TorrentSummary): boolean {
  return row.state !== "paused" && downloadOf(row)?.state !== "error";
}

/** Whether resuming a row does something: it is paused, or a download that stopped. */
export function isResumable(row: TorrentSummary): boolean {
  return isPaused(row) || downloadOf(row)?.state === "error";
}

const STATE: Record<DownloadSummary["state"], TorrentState> = {
  downloading: "downloading",
  retrying: "downloading",
  checking: "checking",
  // `stateLabel` tells it from checking.
  unpacking: "checking",
  queued: "queued",
  paused: "paused",
  // It does nothing any more. `isPaused` and `matchesFilter` know that it isn't paused.
  complete: "paused",
  error: "error",
};

/** How much of it is done, from 0 to 1: of the step a Usenet post is at, once it is all here. */
function progressOf(d: DownloadSummary): number {
  if (d.state === "complete") return 1;
  return d.stepDone ?? (d.size ? Math.min(1, d.done / d.size) : 0);
}

export function downloadRow(d: DownloadSummary): TorrentSummary {
  const row: DownloadRow = {
    download: d,
    id: PREFIX + d.id,
    space: d.space,
    name: d.name,
    root: null,
    unfinishedDir: null,
    lowSpaceOn: null,
    reservation: null,
    allSkipped: false,
    infoHashV1: null,
    infoHashV2: null,
    state: STATE[d.state],
    progress: progressOf(d),
    size: d.size ?? d.done,
    piecesHave: 0,
    piecesTotal: 0,
    downloaded: d.done,
    uploaded: 0,
    downloadRate: d.downloadRate,
    uploadRate: 0,
    peers: 0,
    seeds: 0,
    addedAt: d.addedAt,
    completedAt: d.completedAt,
    importedAt: null,
    label: d.label,
    tags: d.tags,
    savePath: d.savePath,
    private: false,
    network: "internet",
    error: d.state === "error" ? d.message : null,
    certificateProblem: null,
    queuePosition: d.queuePosition,
    forced: d.forced,
    group: null,
    supersededBy: null,
    supersededByUpdate: false,
    waitingIn: null,
    leftoverIn: null,
    trackers: [],
    trackerSeeds: null,
    trackerLeechers: null,
    downloadLimit: d.rateLimit,
    uploadLimit: 0,
    seedingSecs: 0,
    libraryBytes: 0,
  };
  return row;
}

/** The list with the downloads in it. */
export function withDownloads(torrents: TorrentMap, downloads: readonly DownloadSummary[]): TorrentMap {
  if (downloads.length === 0) return torrents;
  const all = new Map(torrents);
  for (const d of downloads) {
    const row = downloadRow(d);
    all.set(row.id, row);
  }
  return all;
}

/** What can be done to a row of either kind, by its id. */
export const rowActions = {
  pause: (id: string) => (isDownloadId(id) ? api.pauseDownload(serverId(id)) : api.pause(id)),
  resume: (id: string) => (isDownloadId(id) ? api.resumeDownload(serverId(id), false) : api.resume(id)),
  forceStart: (id: string, on: boolean) => (isDownloadId(id) ? api.resumeDownload(serverId(id), on) : api.forceStart(id, on)),
  queueMove: (id: string, to: "top" | "up" | "down" | "bottom") => api.queueMove(serverId(id), to),
  setLabel: (id: string, label: string | null) =>
    isDownloadId(id) ? api.editDownload(serverId(id), { label: label ?? "" }) : api.setLabel(id, label),
  remove: (id: string, files: RemovedFiles) => (isDownloadId(id) ? api.removeDownload(serverId(id), files) : api.remove(id, files)),
};

/** Change the tags of rows of either kind. */
export async function editRowTags(ids: readonly string[], edit: TagEdit): Promise<BulkReport> {
  const torrents = ids.filter((id) => !isDownloadId(id));
  const downloads = ids.filter(isDownloadId);
  const [a, b] = await Promise.all([
    torrents.length > 0 ? api.editTags(torrents, edit) : { updated: [], failed: [] },
    eachOf(downloads, (id) => api.editDownload(serverId(id), { tags: edit })),
  ]);
  return { updated: [...a.updated, ...b.updated], failed: [...a.failed, ...b.failed] };
}
