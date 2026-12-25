// Sharing films, music, and pictures: which torrents, and how the media server for TVs is
// doing, in words. No React here.

import { plural, t } from "@lingui/core/macro";

import type { MediaCacheStatus } from "../api/generated/MediaCacheStatus";
import type { MediaFolder } from "../api/generated/MediaFolder";
import type { MediaFolderStatus } from "../api/generated/MediaFolderStatus";
import type { MediaSettings } from "../api/generated/MediaSettings";
import type { MediaShare } from "../api/generated/MediaShare";
import type { TvStatus } from "../api/generated/TvStatus";
import { formatBytes } from "../format";

export const TV_PORT = 8743;
export const GIB = 1024 ** 3;

/** What a space shares. */
export type Shares = "nothing" | "labels" | "everything";

export function sharesOf(shared: readonly MediaShare[], space: number): { shares: Shares; labels: string[] } {
  const here = shared.filter((s) => s.space === space);
  if (here.some((s) => s.label === null)) return { shares: "everything", labels: [] };
  const labels = here.flatMap((s) => (s.label === null ? [] : [s.label]));
  return { shares: labels.length > 0 ? "labels" : "nothing", labels };
}

/** `shared` with what `space` shares replaced. It keeps its place, so that putting a change
    back leaves nothing to save. */
export function withShares(shared: readonly MediaShare[], space: number, now: "everything" | readonly string[]): MediaShare[] {
  const mine: MediaShare[] = now === "everything" ? [{ space, label: null }] : now.map((label) => ({ space, label }));
  const at = shared.findIndex((s) => s.space === space);
  if (at < 0) return [...shared, ...mine];
  return [...shared.slice(0, at), ...mine, ...shared.slice(at).filter((s) => s.space !== space)];
}

/** `folders` with one more that `space` shares; the same when it does already. */
export function withFolder(folders: readonly MediaFolder[], space: number, path: string): MediaFolder[] {
  const there = folders.some((f) => f.space === space && f.path === path);
  return there ? [...folders] : [...folders, { path, space }];
}

/** What was found in a shared folder; null until it is saved and looked through. */
export function folderLine(path: string, status: readonly MediaFolderStatus[]): Line | null {
  const s = status.find((f) => f.path === path);
  if (!s) return null;
  if (s.problem !== null) return { text: t`Can't read this folder: ${{ problem: s.problem }}`, problem: true };
  if (s.files === null) return { text: t`Looking for films, music, and pictures…`, problem: false };
  if (s.files === 0) return { text: t`No films, music, or pictures found`, problem: false };
  return {
    text: plural(s.files, { one: "# film, song, or picture found, including any that belong to torrents", other: "# films, songs, and pictures found, including any that belong to torrents" }),
    problem: false,
  };
}

/** What has to be fixed before the setting can be saved, as the daemon would say. */
export function mediaProblem({ tvs, cache }: MediaSettings): string | null {
  if (cache.enabled && cache.maxSize < GIB) return t`Set the size limit for copies from other servers to at least 1 GiB.`;
  if (tvs.enabled && tvs.interface.trim() === "") return t`Choose the network your TVs are on, under Shared media.`;
  return null;
}

/** The setting as it is sent. No port typed is the usual one. */
export function trimMedia(m: MediaSettings): MediaSettings {
  return {
    ...m,
    tvs: { ...m.tvs, interface: m.tvs.interface.trim(), name: m.tvs.name.trim(), port: m.tvs.port || TV_PORT },
    cache: { ...m.cache, folder: m.cache.folder.trim() },
  };
}

export type Line = { text: string; problem: boolean };

/** What is kept of what TVs played from other servers. */
export function cacheLines(s: MediaCacheStatus): Line[] {
  const lines: Line[] = [];
  if (s.files > 0) {
    const size = formatBytes(s.size);
    lines.push({ text: plural(s.files, { one: `# file is ready to play without the other server. The copies take ${{ size }}.`, other: `# files are ready to play without the other server. The copies take ${{ size }}.` }), problem: false });
  }
  if (s.downloading > 0) lines.push({ text: plural(s.downloading, { one: "# file is downloading.", other: "# files are downloading." }), problem: false });
  if (lines.length === 0 && s.folder !== null) lines.push({ text: t`No copies yet. apitorrent saves a copy when a film or song from another server plays.`, problem: false });
  if (s.problem !== null) lines.push({ text: t`Couldn't save a copy. ${{ problem: s.problem }}`, problem: true });
  return lines;
}

/** How the media server for TVs is doing; empty when it is off. `on`: its interface. */
export function tvLines(s: TvStatus, on: string): Line[] {
  switch (s.state) {
    case "off":
      return [];
    case "noNetwork":
      return [{ text: t`${on} was not found, is down, or has no IPv4 address. TVs can find this server again once ${on} is up and has an IPv4 address.`, problem: true }];
    case "failed":
      return [{ text: t`TVs can't find this server: ${{ why: s.problem ?? "" }}. apitorrent keeps trying.`, problem: true }];
    case "on": {
      const lines: Line[] = [{ text: t`TVs can find this server now. Its address is ${{ address: s.address ?? "" }}.`, problem: false }];
      if (s.playing > 0) lines.push({ text: plural(s.playing, { one: "# device is playing.", other: "# devices are playing." }), problem: false });
      if (s.public) {
        lines.push({
          text: t`This is a public internet address. Only devices on that network can connect, but in a data center those can be other people's servers.`,
          problem: true,
        });
      }
      return lines;
    }
  }
}
