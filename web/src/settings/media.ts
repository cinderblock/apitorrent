// Sharing films, music, and pictures: which torrents, and how the media server for TVs is
// doing, in words. No React here.

import { plural, t } from "@lingui/core/macro";

import type { MediaCacheStatus } from "../api/generated/MediaCacheStatus";
import type { MediaCoverStatus } from "../api/generated/MediaCoverStatus";
import type { MediaFolder } from "../api/generated/MediaFolder";
import type { MediaFolderStatus } from "../api/generated/MediaFolderStatus";
import type { MediaRemote } from "../api/generated/MediaRemote";
import type { MediaSettings } from "../api/generated/MediaSettings";
import type { MediaShare } from "../api/generated/MediaShare";
import type { MediaUdpStatus } from "../api/generated/MediaUdpStatus";
import type { TvNetworkStatus } from "../api/generated/TvNetworkStatus";
import type { TvSettings } from "../api/generated/TvSettings";
import type { TvStatus } from "../api/generated/TvStatus";
import { formatBytes, formatDateTime, formatRate } from "../format";

export const TV_PORT = 8743;
export const UDP_PORT = 8744;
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

/** The network interfaces the media server for TVs is for, each once. */
export function tvInterfaces(tvs: Pick<TvSettings, "interface" | "moreInterfaces">): string[] {
  const all = [tvs.interface, ...tvs.moreInterfaces].map((i) => i.trim()).filter((i) => i !== "");
  return [...new Set(all)];
}

/** The setting for these interfaces. */
export function withTvInterfaces(names: readonly string[]): Pick<TvSettings, "interface" | "moreInterfaces"> {
  return { interface: names[0] ?? "", moreInterfaces: names.slice(1) };
}

/** What has to be fixed before the setting can be saved, as the daemon would say. */
export function mediaProblem({ tvs }: MediaSettings): string | null {
  if (tvs.enabled && tvInterfaces(tvs).length === 0) return t`Choose at least one network for your TVs, under Shared media.`;
  return null;
}

/** The setting as it is sent. No port typed is the usual one. */
export function trimMedia(m: MediaSettings): MediaSettings {
  return {
    ...m,
    tvs: { ...m.tvs, ...withTvInterfaces(tvInterfaces(m.tvs)), name: m.tvs.name.trim(), port: m.tvs.port || TV_PORT },
    cache: { ...m.cache, folder: m.cache.folder.trim() },
    covers: m.covers.token === undefined ? m.covers : { ...m.covers, token: m.covers.token.trim() },
    udp: { ...m.udp, port: m.udp.port || UDP_PORT },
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

/** How looking for covers is going. */
export function coverLines(s: MediaCoverStatus): Line[] {
  const { found, titles } = s;
  const lines: Line[] = [];
  if (s.looking) lines.push({ text: t`Looking for covers… Found ${found} of ${titles} so far.`, problem: false });
  else if (titles > 0) lines.push({ text: t`Found covers for ${found} of ${titles} films and shows.`, problem: false });
  else if (s.problem === null) lines.push({ text: t`No films or shows to look up yet.`, problem: false });
  if (s.problem !== null) lines.push({ text: t`Can't look for covers: ${{ problem: s.problem }}`, problem: true });
  return lines;
}

/** How sending to other servers over UDP is doing; empty when it is off. */
export function udpLines(s: MediaUdpStatus): Line[] {
  if (s.problem !== null) return [{ text: t`Can't send over UDP: ${{ problem: s.problem }}. apitorrent keeps trying.`, problem: true }];
  if (s.port === null) return [];
  return [{ text: t`Listening on UDP port ${{ port: String(s.port) }}.`, problem: false }];
}

/** What another computer or server that gets the shared media does now. */
export function remoteState(r: MediaRemote): string {
  const address = r.addresses.join(", ");
  if (r.transfers > 0) {
    const speed = formatRate(r.speed);
    if (speed === "") return address ? t`Connected from ${address}, not sending right now.` : t`Connected, not sending right now.`;
    return address ? t`Sending ${speed} to ${address}.` : t`Sending ${speed}.`;
  }
  if (r.lastUsedAt === null) return t`Hasn't connected yet.`;
  const when = formatDateTime(r.lastUsedAt);
  return address ? t`Not connected. Last seen ${when} from ${address}.` : t`Not connected. Last seen ${when}.`;
}

/** How much went to it. */
export function remoteUsage(r: MediaRemote): string {
  const [day, month, total] = [r.lastDay, r.lastMonth, r.total].map(formatBytes);
  return t`Sent: ${{ day: day! }} in the last 24 hours, ${{ month: month! }} in the last 30 days, and ${{ total: total! }} in total.`;
}

/** How the media server for TVs is doing on each of its networks; empty when it is off. */
export function tvLines(s: TvStatus): Line[] {
  const lines = s.networks.flatMap(networkLines);
  if (s.playing > 0) lines.push({ text: plural(s.playing, { one: "# device is playing.", other: "# devices are playing." }), problem: false });
  return lines;
}

function networkLines(s: TvNetworkStatus): Line[] {
  const on = s.interface;
  switch (s.state) {
    case "off":
      return [];
    case "noNetwork":
      return [{ text: t`${on} was not found, is down, or has no IPv4 address. TVs on ${on} can find this server once ${on} is up and has an IPv4 address.`, problem: true }];
    case "failed":
      return [{ text: t`TVs on ${on} can't find this server: ${{ why: s.problem ?? "" }}. apitorrent keeps trying.`, problem: true }];
    case "on": {
      const lines: Line[] = [{ text: t`TVs on ${on} can find this server at ${{ address: s.address ?? "" }}.`, problem: false }];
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

/** Whether a space shares anything, so that TVs have something to show. */
export function sharesAnything(media: MediaSettings, space: number): boolean {
  return media.shared.some((s) => s.space === space) || media.folders.some((f) => f.space === space);
}
