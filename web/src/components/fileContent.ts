// A torrent's files from the server itself: saving them to this device, playing one, and the
// playlist that opens one in another player. A web server that already serves the files is used
// first (`webLinks.ts`).

import { t as tr } from "@lingui/core/macro";

import { api, archivePath, checkContent, fileContentPath } from "../api/client";
import type { CreatedLink } from "../api/generated/CreatedLink";
import type { StorageRoot } from "../api/generated/StorageRoot";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { desktop, isDesktop, mediaUrl } from "../desktop/bridge";
import { saveInApp } from "../desktop/saves";
import { placeOf } from "./fileSettings";
import { saveFile } from "./saveFile";
import { webUrl } from "./webLinks";

const VIDEO = new Set(["mp4", "m4v", "webm", "mkv", "mov", "avi", "ts", "m2ts", "mts", "mpg", "mpeg", "vob", "wmv", "flv", "ogv"]);
const AUDIO = new Set(["mp3", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "wav", "weba", "mka"]);

/** What a file is to a player, by its name as the server goes by it; null when it isn't media. */
export function mediaKind(path: string): "video" | "audio" | null {
  const ext = /\.([^./\\]+)$/.exec(path)?.[1]?.toLowerCase() ?? "";
  if (VIDEO.has(ext)) return "video";
  return AUDIO.has(ext) ? "audio" : null;
}

/** Whether all of a file is here, so that it can be saved. */
export function isFinished(f: Pick<TorrentFile, "priority" | "progress">): boolean {
  return f.priority > 0 && f.progress >= 1;
}

/** File numbers the way the archive asks for them: `0-9,12`. */
export function fileRanges(indexes: readonly number[]): string {
  const sorted = [...new Set(indexes)].sort((a, b) => a - b);
  const parts: string[] = [];
  for (let i = 0; i < sorted.length; ) {
    let end = i;
    while (sorted[end + 1] === sorted[end]! + 1) end++;
    parts.push(end === i ? `${sorted[i]}` : `${sorted[i]}-${sorted[end]}`);
    i = end + 1;
  }
  return parts.join(",");
}

export function baseName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

/** Where a finished file is on a web server that the storage roots name, if it is on one. */
export function fileWebUrl(roots: StorageRoot[], f: TorrentFile, savePath: string): string | null {
  if (f.movedTo === null && !(f.placement === "save" && f.progress >= 1)) return null;
  const { dir, name } = placeOf(f, savePath);
  return webUrl(roots, dir, name, false);
}

/** Save what is at an API path as `name`: a download in a browser, the system's dialog in the app. */
async function save(path: string, name: string): Promise<void> {
  if (isDesktop()) {
    await saveInApp(path, name);
    return;
  }
  // The browser would only say that a download failed, not why.
  await checkContent(path);
  const a = document.createElement("a");
  a.href = path;
  a.download = name;
  a.click();
}

export function saveTorrentFile(torrentId: string, f: Pick<TorrentFile, "index" | "path">): Promise<void> {
  return save(fileContentPath(torrentId, f.index), baseName(f.path));
}

/** Save several files as one zip. `indexes` null: all that are finished. */
export function saveArchive(torrentId: string, indexes: readonly number[] | null, name: string): Promise<void> {
  return save(archivePath(torrentId, indexes && fileRanges(indexes)), `${name}.zip`);
}

/** Save what is finished of a torrent: its only file as it is, several as a zip. */
export async function saveTorrentFiles(t: Pick<TorrentSummary, "id" | "name">): Promise<void> {
  const { files } = await api.detail(t.id);
  if (!files.some(isFinished)) throw new Error(tr`None of its files are finished yet.`);
  await (files.length === 1 ? saveTorrentFile(t.id, files[0]!) : saveArchive(t.id, null, t.name));
}

/** Where the page's player finds a file. */
export function playerUrl(torrentId: string, index: number): string {
  const path = fileContentPath(torrentId, index);
  return isDesktop() ? mediaUrl(path) : path;
}

/** The page's player of a file closed. A browser ends its connection by itself. */
export function closePlayer(torrentId: string, index: number): void {
  // Nothing to tell anyone when it fails: the app gives up on a silent player anyway.
  if (isDesktop()) void desktop.closeMedia(fileContentPath(torrentId, index)).catch(() => {});
}

const PROBE_STEP = 2 ** 20;
const PROBES = 16;

/**
 * Bytes to ask for to learn why playing stopped at `share` of an unfinished file. A player reads
 * ahead of the place it shows, so what it missed is there or some way on. One that hasn't
 * started (`share` 0) missed the start, or the end, where many films keep their index.
 */
export function probePlaces(length: number, share: number): number[] {
  const last = Math.max(0, length - 1);
  if (share <= 0) return last > 0 ? [0, last] : [0];
  const at = Math.min(Math.floor(length * share), last);
  return Array.from({ length: PROBES }, (_, i) => at + i * PROBE_STEP).filter((p) => p <= last);
}

/** Throws what the server says about the first of a file's bytes from `share` on it can't send. */
export async function tryFile(torrentId: string, file: { index: number; length: number; finished: boolean }, share: number): Promise<void> {
  const places = probePlaces(file.length, share);
  // One at a time: the first that is refused is the reason.
  for (const at of file.finished ? places.slice(0, 1) : places) await checkContent(fileContentPath(torrentId, file.index), at);
}

/** A playlist holding one link, which opens in the system's player. */
export function playlist(name: string, url: string): string {
  // oxlint-disable-next-line lingui/no-unlocalized-strings -- a file format, not text
  return `#EXTM3U\n#EXTINF:-1,${name.replace(/[\r\n]+/g, " ")}\n${url}\n`;
}

/** Save a playlist for a link that was just made. */
export async function savePlaylist({ link, url }: CreatedLink): Promise<void> {
  const name = `${link.name.replace(/(?!^)\.[^.]+$/, "")}.m3u8`;
  const text = playlist(link.name, url);
  if (isDesktop()) await desktop.savePlaylist(name, text);
  else saveFile(new Blob([text], { type: "application/vnd.apple.mpegurl" }), name);
}
