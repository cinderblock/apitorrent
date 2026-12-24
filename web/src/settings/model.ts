// The Settings page's model: its sections, which of them have unsaved changes, what's wrong
// with a draft before it is saved, the nav filter, and rate units. No React here.

import { t } from "@lingui/core/macro";

import { CLIENTS } from "../components/clients";
import type { Settings } from "../api/generated/Settings";
import { isFullPath, moveProblems, skipFilesProblem, trimMove, unfinishedProblem } from "../components/fileSettings";
import { trimUnpack, unpackProblem } from "../components/unpackModel";
import { tiersProblem } from "../components/trackerTiers";
import { crossSeedProblem } from "../components/crossSeedModel";
import { altSpeedsProblem } from "./altSpeeds";
import { backupProblem } from "./backupSettings";
import { i2pProblem, routerWayFor } from "./i2p";
import { networkProblem, trimNetworks } from "./networks";
import { blocklistProblem } from "./blocklist";
import { mediaProblem, trimMedia } from "./media";
import { countriesProblem } from "./peerCountries";
import { trimWatchFolder, watchFolderProblems } from "./watchFolders";
import { proxyWayFor, proxyWayProblem } from "./ways";
import { LANGUAGES } from "../i18n/languages";
import { listAnd } from "../i18n/list";

export type SectionId =
  | "transfers"
  | "seeding"
  | "groups"
  | "network"
  | "bans"
  | "files"
  | "library"
  | "media"
  | "https"
  | "updates"
  | "log"
  | "passkeys"
  | "import"
  | "appearance";

/** The app path of a section, or of the page. */
export function settingsPath(id?: SectionId): string {
  return id ? `/settings/${id}` : "/settings";
}

export type SectionGroup = "server" | "space" | "device";

/** What the person may see and do here. */
export type Access = {
  /** Changes the instance's settings; sees the server-only sections. */
  serverAdmin: boolean;
  /** Administers this space: its passkeys and imports from other clients. */
  spaceAdmin: boolean;
};

export type Section = {
  id: SectionId;
  title: string;
  group: SectionGroup;
  /** One line under the title, and the nav's second line on a phone. */
  summary: string;
  /** More words the nav filter matches (field labels, synonyms). */
  keywords: string;
  /** The `Settings` fields this section edits, saved with the Save bar. Empty: it acts at once. */
  fields: readonly (keyof Settings)[];
  visible: (a: Access) => boolean;
};

const always = () => true;

export const SECTIONS: readonly Section[] = [
  {
    id: "transfers",
    title: t`Transfers`,
    group: "server",
    summary: t`Speed limits, their schedule, how many downloads run at once, saved credentials, and Usenet servers`,
    keywords: t`bandwidth download upload rate speed limit queue active slow torrents alternative schedule turtle scheduler time week link credentials usenet news server nzb nntp provider unpack extract archive rar zip 7z par2 repair`,
    fields: ["downloadRate", "uploadRate", "altSpeeds", "queue", "downloads", "usenet"],
    visible: always,
  },
  {
    id: "seeding",
    title: t({ message: "Seeding", context: "settings section" }),
    group: "server",
    summary: t`When a finished torrent has shared enough`,
    keywords: t`ratio seed time hours idle inactive pause remove limits`,
    fields: ["seedLimits"],
    visible: always,
  },
  {
    id: "groups",
    title: t`Groups`,
    group: "server",
    summary: t`Shared limits for torrents by label`,
    keywords: t`labels group limits bandwidth connections seeding ratio`,
    fields: ["groups"],
    visible: always,
  },
  {
    id: "network",
    title: t`Network`,
    group: "server",
    summary: t`Which way each connection goes, the interface torrents use, ports, peer discovery, trackers to add, connections, encryption, WebTorrent, proxy, I2P, peer countries, and AI assistants`,
    keywords: t`tracker trackers announce list add default new torrents tier interface bind binding adapter wireguard openvpn tun kill switch dns peer port dht udp tcp utp lsd local peer discovery upnp nat-pmp natpmp port forwarding router connections half open connecting encryption mse obfuscation webtorrent webrtc websocket browser stun ice proxy socks socks4 socks5 http vpn diagram picture route routes path direct anonymous force i2p i2pd sam tunnel tunnels eepsite country countries geoip geolocation flag database ai assistant assistants mcp model context protocol claude agent llm chatbot`,
    fields: ["networks", "peerPort", "dhtPort", "discovery", "newTorrentTrackers", "maxConnections", "maxHalfOpen", "connectRate", "encryption", "webrtc", "proxy", "i2p", "peerCountries", "mcp"],
    visible: always,
  },
  {
    id: "bans",
    title: t`Blocked peers`,
    group: "server",
    summary: t`A blocklist of addresses, and peers banned for bad data or by hand`,
    keywords: t`ban block ip address unban blocklist ipfilter ip filter p2p dat cidr list refresh url`,
    fields: ["blocklist"],
    visible: always,
  },
  {
    id: "files",
    title: t`Files`,
    group: "server",
    summary: t`Watch folders, files to skip, the top folder, file names, download order, unfinished files, free space, moving finished files, unpacking archives, a folder for other programs, the trash, backups, and where other computers find downloads`,
    keywords: t`watch folder watched auto add automatic autoadd drop directory magnet skip exclude ignore pattern glob nfo sample top folder subfolder root directory strip create content layout naming portable native names storage roots share smb nfs unc network path locators web http https nginx download links order sequential first move completed finished public destination rules open files handles ulimit unpack extract unzip archive archives rar zip 7z 7zip password mount fuse read-only media server jellyfin plex kodi emby run program script command external hook on added on finished incomplete unfinished temporary temp folder part extension suffix ending disk full free space reserve preallocate preallocation allocate allocation sparse fragmentation minimum floor trash recycle bin delete remove undo restore put back empty orphaned orphan leftover unused files without torrent clean up backup backups back up export schedule snapshot encrypt encrypted encryption passphrase age`,
    fields: ["watchFolders", "skipFiles", "topFolder", "naming", "fileOrder", "unfinished", "reserveSpace", "minFreeSpace", "moveCompleted", "unpack", "unpackPasswords", "unpackPasswordCount", "readOnlyFolder", "trash", "backup", "maxOpenFiles"],
    visible: always,
  },
  {
    id: "library",
    title: t`Library`,
    group: "server",
    summary: t`Reuse, share, and deduplicate files across torrents, and cross-seed them on other trackers`,
    keywords: t`reuse hard link copy dedupe deduplicate identical fingerprint share folders media repack partial cross seed cross-seed crossseed cross-seeding indexer indexers search tracker trackers match`,
    fields: ["library", "crossSeed"],
    visible: always,
  },
  {
    id: "media",
    title: t({ message: "Media", context: "settings section" }),
    group: "server",
    summary: t`Share films, music, and pictures with TVs (DLNA) and between your servers`,
    keywords: t`dlna upnp av tv tvs television televisions console consoles media server servers share shared sharing films movies videos shows series music audio pictures photos images stream streaming play player playback vlc kodi seedbox seedboxes remote other cache caching copy copies keep offline buffer buffering prefetch`,
    fields: ["media"],
    visible: (a) => a.serverAdmin,
  },
  {
    id: "https",
    title: "HTTPS",
    group: "server",
    summary: t`The server's certificate and pairing code`,
    keywords: t`tls certificate acme pairing code ssl`,
    fields: [],
    visible: always,
  },
  {
    id: "updates",
    title: t`Updates`,
    group: "server",
    summary: t`New releases of apitorrent`,
    keywords: t`update upgrade version release install automatic`,
    fields: [],
    visible: (a) => a.serverAdmin,
  },
  {
    id: "log",
    title: t`Log`,
    group: "server",
    summary: t`What the server has been doing, as it happens`,
    keywords: t`log logs messages errors warnings events debug journal console diagnose troubleshoot download`,
    fields: [],
    visible: (a) => a.serverAdmin,
  },
  {
    id: "passkeys",
    title: t`Tracker passkeys`,
    group: "space",
    summary: t`Change a private tracker's passkey on every torrent`,
    keywords: t`passkey private tracker announce token`,
    fields: [],
    visible: (a) => a.spaceAdmin,
  },
  {
    id: "import",
    title: t`Import`,
    group: "space",
    summary: t`Bring in torrents from another client, and take them over`,
    keywords: `${t`import migrate take over client`} ${CLIENTS.map((c) => c.name).join(" ")}`,
    fields: [],
    visible: (a) => a.spaceAdmin,
  },
  {
    id: "appearance",
    title: t`Appearance`,
    group: "device",
    summary: t`Light or dark, the language, where details open, and how selection shows, on this device`,
    keywords: `${t`theme dark light mode colour color language translation details panel window popup select selection checkbox checkboxes bulk multiple`} ${LANGUAGES.map((l) => l.name).join(" ")}`,
    fields: [],
    visible: always,
  },
];

export function sectionById(id: string): Section | undefined {
  return SECTIONS.find((s) => s.id === id);
}

export function visibleSections(a: Access): Section[] {
  return SECTIONS.filter((s) => s.visible(a));
}

/** Sections where every word of the query starts a word of the title, summary or keywords. */
export function filterSections(sections: readonly Section[], query: string): Section[] {
  const words = query.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((w) => w !== "");
  if (words.length === 0) return [...sections];
  return sections.filter((s) => {
    const hay = `${s.title} ${s.summary} ${s.keywords}`.toLowerCase().split(/[^\p{L}\p{N}]+/u);
    return words.every((w) => hay.some((h) => h.startsWith(w)));
  });
}

function same(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** The sections with unsaved changes, in nav order. */
export function dirtySections(saved: Settings, draft: Settings): SectionId[] {
  return SECTIONS.filter((s) => s.fields.some((f) => !same(saved[f], draft[f]))).map((s) => s.id);
}

export type Problem = { section: SectionId; message: string };

/** What is wrong with the read-only folder, or null. */
export function readOnlyFolderProblem(f: Settings["readOnlyFolder"]): string | null {
  const path = f.path.trim();
  if (path === "") return f.enabled ? t`The folder for other programs needs a path.` : null;
  return isFullPath(path) ? null : t`The folder for other programs must be a full path: ${path}`;
}

/** What has to be fixed before the draft can be saved: the daemon's own checks
    (`settings::validate`), so the page can point at the section. */
export function draftProblems(draft: Settings): Problem[] {
  const out: Problem[] = [];
  if (draft.peerPort !== 0 && draft.peerPort === draft.dhtPort) {
    out.push({ section: "network", message: t`The peer port and the DHT port must differ.` });
  }
  const names = new Set<string>();
  const labels = new Map<string, string>();
  draft.groups.forEach((g, i) => {
    const name = g.name.trim();
    if (name === "") out.push({ section: "groups", message: t`Group ${{ number: i + 1 }} needs a name.` });
    else if (names.has(name)) out.push({ section: "groups", message: t`Two groups are called "${name}".` });
    names.add(name);
    if (g.moveCompleted) {
      for (const p of moveProblems(g.moveCompleted)) out.push({ section: "groups", message: `${name || t`Group ${{ number: i + 1 }}`}: ${p}` });
    }
    const unpack = g.unpack && unpackProblem(g.unpack);
    if (unpack) out.push({ section: "groups", message: `${name || t`Group ${{ number: i + 1 }}`}: ${unpack}` });
    for (const l of g.labels) {
      const other = labels.get(l);
      const group = name || t`group ${{ number: i + 1 }}`;
      if (other !== undefined) out.push({ section: "groups", message: t`Label "${{ label: l }}" is in two groups (${other} and ${group}).` });
      else labels.set(l, group);
    }
  });
  for (const p of watchFolderProblems(draft.watchFolders)) out.push({ section: "files", message: p });
  const skip = skipFilesProblem(draft.skipFiles);
  if (skip) out.push({ section: "files", message: skip });
  const unfinished = unfinishedProblem(draft.unfinished);
  if (unfinished) out.push({ section: "files", message: unfinished });
  for (const p of moveProblems(draft.moveCompleted)) out.push({ section: "files", message: p });
  const unpack = unpackProblem(draft.unpack);
  if (unpack) out.push({ section: "files", message: unpack });
  const folder = readOnlyFolderProblem(draft.readOnlyFolder);
  if (folder) out.push({ section: "files", message: folder });
  const backup = backupProblem(draft.backup);
  if (backup) out.push({ section: "files", message: backup });
  const crossSeed = draft.crossSeed && crossSeedProblem(draft.crossSeed);
  if (crossSeed) out.push({ section: "library", message: crossSeed });
  const trackers = tiersProblem(draft.newTorrentTrackers);
  if (trackers) out.push({ section: "network", message: `${t`Trackers for new torrents`}: ${trackers}` });
  const networks = networkProblem(draft.networks);
  if (networks) out.push({ section: "network", message: networks });
  if (draft.proxy.type !== "none") {
    if (draft.proxy.host.trim() === "") out.push({ section: "network", message: t`The proxy needs a host.` });
    if (draft.proxy.port === 0) out.push({ section: "network", message: t`The proxy needs a port.` });
    const way = proxyWayProblem(draft.proxy.way);
    if (way) out.push({ section: "network", message: way });
  }
  if (!isStunServer(draft.webrtc.stunServer)) out.push({ section: "network", message: t`The STUN server must be a host name or an IP address, with an optional port (host or host:port).` });
  const i2p = i2pProblem(draft.i2p);
  if (i2p) out.push({ section: "network", message: i2p });
  const altSpeeds = altSpeedsProblem(draft.altSpeeds);
  if (altSpeeds) out.push({ section: "transfers", message: altSpeeds });
  const blocklist = blocklistProblem(draft.blocklist);
  if (blocklist) out.push({ section: "bans", message: blocklist });
  const countries = countriesProblem(draft.peerCountries);
  if (countries) out.push({ section: "network", message: countries });
  const media = mediaProblem(draft.media);
  if (media) out.push({ section: "media", message: media });
  return out;
}

/** Whether the daemon takes this as a STUN server: empty, `host`, `host:port`, or those after `stun:`. */
export function isStunServer(text: string): boolean {
  const server = text.trim().replace(/^stun:/, "");
  if (text.trim() === "") return true;
  // A bare IPv6 address has no port.
  if (/^[0-9a-f:.]*:[0-9a-f.]*:[0-9a-f:.]*$/i.test(server)) return true;
  const m = /^(?:\[[0-9a-f:.]+\]|[^\s:/?@[\]]+)(?::(\d{1,5}))?$/i.exec(server);
  return m !== null && (m[1] === undefined || (Number(m[1]) > 0 && Number(m[1]) <= 65535));
}

/** The draft as it is sent: names, hosts, paths, the interfaces and the blocklist's source trimmed. */
export function forSaving(draft: Settings): Settings {
  return {
    ...draft,
    groups: draft.groups.map((g) => ({ ...g, name: g.name.trim(), moveCompleted: g.moveCompleted && trimMove(g.moveCompleted), unpack: g.unpack && trimUnpack(g.unpack) })),
    moveCompleted: trimMove(draft.moveCompleted),
    unpack: trimUnpack(draft.unpack),
    readOnlyFolder: { ...draft.readOnlyFolder, path: draft.readOnlyFolder.path.trim() },
    unfinished: { ...draft.unfinished, folder: draft.unfinished.folder.trim() },
    watchFolders: draft.watchFolders.map(trimWatchFolder),
    backup: { ...draft.backup, folder: draft.backup.folder.trim() },
    crossSeed: draft.crossSeed && { ...draft.crossSeed, folder: draft.crossSeed.folder.trim() },
    proxy: { ...draft.proxy, host: draft.proxy.host.trim(), way: proxyWayFor(draft.proxy) },
    webrtc: { ...draft.webrtc, stunServer: draft.webrtc.stunServer.trim() },
    i2p: { ...draft.i2p, host: draft.i2p.host.trim(), way: routerWayFor(draft.i2p) },
    networks: trimNetworks(draft.networks),
    blocklist: { ...draft.blocklist, source: draft.blocklist.source.trim() },
    peerCountries: { ...draft.peerCountries, file: draft.peerCountries.file.trim() },
    media: trimMedia(draft.media),
  };
}

/** "Transfers and Network", "Transfers, Seeding, and Network". */
export function listTitles(ids: readonly SectionId[]): string {
  return listAnd(ids.map((id) => sectionById(id)?.title ?? id));
}

// Rates

export type RateUnit = "KiB" | "MiB";

export const RATE_UNIT_BYTES: Record<RateUnit, number> = { KiB: 1024, MiB: 1024 * 1024 };

/** The unit a stored rate reads best in: MiB/s from 1 MiB/s up when that's at most one decimal. */
export function pickRateUnit(bytesPerSecond: number): RateUnit {
  const mib = bytesPerSecond / RATE_UNIT_BYTES.MiB;
  return mib >= 1 && Math.abs(mib * 10 - Math.round(mib * 10)) < 1e-9 ? "MiB" : "KiB";
}

/** The number to show for a rate in a unit, at most two decimals. */
export function rateIn(bytesPerSecond: number, unit: RateUnit): number {
  return Math.round((bytesPerSecond / RATE_UNIT_BYTES[unit]) * 100) / 100;
}

/** Bytes per second from a typed number in a unit; whole KiB/s, as the daemon stores them. */
export function rateFrom(value: number, unit: RateUnit): number {
  if (!Number.isFinite(value) || value <= 0) return 0;
  return Math.max(1, Math.round((value * RATE_UNIT_BYTES[unit]) / 1024)) * 1024;
}

/** A typed number: empty or junk is 0, never negative. */
export function parseAmount(text: string): number {
  const n = Number(text.trim().replace(",", "."));
  return Number.isFinite(n) && n > 0 ? n : 0;
}

/** Labels typed comma-separated: trimmed, blanks and repeats dropped. */
export function parseLabels(text: string): string[] {
  return distinct(text.split(","));
}

/** Entries typed one per line: trimmed, blanks and repeats dropped. */
export function parseLines(text: string): string[] {
  return distinct(text.split("\n"));
}

function distinct(parts: readonly string[]): string[] {
  return [...new Set(parts.map((p) => p.trim()).filter(Boolean))];
}
