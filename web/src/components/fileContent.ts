// A torrent's files from the server itself: saving them to this device, playing one, and the
// playlist that opens one in another player. A web server that already serves the files is used
// first (`webLinks.ts`).

import { t as tr } from "@lingui/core/macro";

import { api, archivePath, checkContent, fileContentPath } from "../api/client";
import type { ArchiveFile } from "../api/generated/ArchiveFile";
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

/** A file that can be read: one of a torrent's, or one in an archive in it. */
export interface ReadableFile {
  torrentId: string;
  /** The torrent's file, or the first part of the archive. */
  index: number;
  /** Its number in the archive. */
  number: number | null;
  path: string;
  length: number;
  progress: number;
  finished: boolean;
  /** Any place in it can be read at once. */
  seekable: boolean;
}

export function ownFile(torrentId: string, f: TorrentFile): ReadableFile {
  const { index, path, length, progress } = f;
  return { torrentId, index, number: null, path, length, progress, finished: isFinished(f), seekable: true };
}

export function innerFile(torrentId: string, first: number, f: ArchiveFile): ReadableFile {
  const { number, path, size: length, progress, seekable } = f;
  return { torrentId, index: first, number, path, length, progress, finished: progress >= 1, seekable };
}

function contentPath(f: Pick<ReadableFile, "torrentId" | "index" | "number">): string {
  return fileContentPath(f.torrentId, f.index, f.number);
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

export function saveTorrentFile(f: ReadableFile): Promise<void> {
  return save(contentPath(f), baseName(f.path));
}

/** A list longer than this may not fit in an address on its way through a proxy. */
const MOST_RANGES = 4000;

/**
 * Save finished files as one zip: `indexes`, which are all that are finished when `all`. They
 * are named even then, so that one that finishes meanwhile doesn't make it another zip, which
 * couldn't go on where it broke off.
 */
export function saveArchive(torrentId: string, indexes: readonly number[], all: boolean, name: string): Promise<void> {
  const ranges = fileRanges(indexes);
  return save(archivePath(torrentId, all && ranges.length > MOST_RANGES ? null : ranges), `${name}.zip`);
}

/** Save what is finished of a torrent: its only file as it is, several as a zip. */
export async function saveTorrentFiles(t: Pick<TorrentSummary, "id" | "name">): Promise<void> {
  const { files } = await api.detail(t.id);
  const done = files.filter(isFinished).map((f) => f.index);
  if (done.length === 0) throw new Error(tr`None of its files are finished yet.`);
  await (files.length === 1 ? saveTorrentFile(ownFile(t.id, files[0]!)) : saveArchive(t.id, done, true, t.name));
}

/** Where the page's player finds a file. */
export function playerUrl(f: ReadableFile): string {
  const path = contentPath(f);
  return isDesktop() ? mediaUrl(path) : path;
}

/** The page's player of a file closed. A browser ends its connection by itself. */
export function closePlayer(f: Pick<ReadableFile, "torrentId" | "index" | "number">): void {
  // Nothing to tell anyone when it fails: the app gives up on a silent player anyway.
  if (isDesktop()) void desktop.closeMedia(contentPath(f)).catch(() => {});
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
export async function tryFile(file: ReadableFile, share: number): Promise<void> {
  const places = probePlaces(file.length, share);
  // One at a time: the first that is refused is the reason.
  for (const at of file.finished || !file.seekable ? places.slice(0, 1) : places) await checkContent(contentPath(file), at);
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
