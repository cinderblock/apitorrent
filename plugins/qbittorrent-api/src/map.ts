/**
 * apitorrent's torrents in qBittorrent's shapes (Web API v2, as of qBittorrent 4.6).
 *
 * The approximations, where apitorrent keeps something different:
 *
 * - **hash** is the v1 info-hash, or the first 40 hex digits of the v2 one for a v2-only
 *   torrent, as qBittorrent reports them.
 * - **completion_on** is `-1` until finished, then when it completed, or when it was added
 *   for a torrent that finished without its date being recorded.
 *   **last_activity** is now while data moves, otherwise when it was added.
 * - A torrent's session totals equal its all-time totals (the server's are its own), and
 *   **auto_tmm** is always false.
 * - A peer's **relevance**, the share of the pieces we miss that it has, is only known of peers
 *   that have everything; for the others it is 0.
 */

import type {
  AppInfo,
  AppStats,
  PeerInfo,
  SeedLimits,
  TopFolder,
  TorrentDetail,
  TorrentState,
  TorrentSummary,
  TrackerInfo,
} from "@apitorrent/plugin-sdk";

import { joinPath } from "./paths";

/** qBittorrent's "infinite" ETA (100 days). */
export const ETA_INFINITY = 8_640_000;

export function qbHash(t: Pick<TorrentSummary, "infoHashV1" | "infoHashV2" | "id">): string {
  return (t.infoHashV1 ?? t.infoHashV2?.slice(0, 40) ?? t.id).toLowerCase();
}

/** Whether a hash a client sent names this torrent (any of its forms, any case). */
export function hashMatches(t: TorrentSummary, hash: string): boolean {
  const h = hash.toLowerCase();
  return h === qbHash(t) || h === t.id.toLowerCase() || h === t.infoHashV2?.toLowerCase();
}

export function qbState(t: TorrentSummary): string {
  const done = t.progress >= 1;
  const active: Record<TorrentState, string> = {
    metadata: t.forced ? "forcedMetaDL" : "metaDL",
    checking: done ? "checkingUP" : "checkingDL",
    downloading: t.forced ? "forcedDL" : t.downloadRate > 0 ? "downloading" : "stalledDL",
    seeding: t.forced ? "forcedUP" : t.uploadRate > 0 ? "uploading" : "stalledUP",
    paused: done ? "pausedUP" : "pausedDL",
    queued: done ? "queuedUP" : "queuedDL",
    moving: "moving",
    error: "error",
  };
  if (t.error && t.state !== "paused") return "error";
  return active[t.state];
}

/** Effective limits as qBittorrent's per-torrent numbers: `-1` for none. */
function limits(l: SeedLimits) {
  return {
    ratio: l.ratio > 0 ? l.ratio : -1,
    minutes: l.seedMinutes > 0 ? l.seedMinutes : -1,
    idle: l.idleMinutes > 0 ? l.idleMinutes : -1,
  };
}

export function ratio(t: TorrentSummary): number {
  const base = t.downloaded > 0 ? t.downloaded : t.size;
  return base > 0 ? Math.round((t.uploaded / base) * 10_000) / 10_000 : 0;
}

/** Bytes of the wanted files still missing. */
function amountLeft(t: TorrentSummary, d: TorrentDetail | undefined): number {
  const wanted = d ? d.files.filter((f) => f.priority > 0).reduce((n, f) => n + f.length, 0) : t.size;
  return Math.max(0, Math.round(wanted * (1 - t.progress)));
}

function wantedSize(t: TorrentSummary, d: TorrentDetail | undefined): number {
  if (!d || d.files.length === 0) return t.size;
  return d.files.filter((f) => f.priority > 0).reduce((n, f) => n + f.length, 0);
}

/**
 * Where the torrent's content is: the file of a single-file torrent, else its top folder.
 * Without metadata yet, the save path and the name.
 */
export function contentPath(t: TorrentSummary, d: TorrentDetail | undefined): string {
  const files = d?.files ?? [];
  // Until it is complete, its files may be in another folder.
  const dir = t.unfinishedDir ?? t.savePath;
  if (files.length === 0) return t.root === "" ? dir : joinPath(dir, t.root ?? t.name);
  if (files.length === 1) return files[0]!.unfinishedPath ?? joinPath(dir, files[0]!.path);
  const tops = new Set(files.map((f) => f.path.split("/")[0]));
  if (tops.size === 1 && files.every((f) => f.path.includes("/"))) {
    return joinPath(dir, [...tops][0]!);
  }
  return dir;
}

function trackerUrl(d: TorrentDetail | undefined): string {
  const working = d?.trackerStatus.find((s) => !s.error && answered(s));
  return working?.url ?? "";
}

const secs = (ms: number) => Math.floor(ms / 1000);

/** The month qBittorrent measures a torrent's popularity by, in seconds. */
const MONTH = 2_629_746;

/** Whether every file that isn't skipped downloads front to back. */
export function sequential(d: TorrentDetail | undefined): boolean {
  const wanted = d?.files.filter((f) => f.priority > 0) ?? [];
  return wanted.length > 0 && wanted.every((f) => f.sequential);
}

/** Whether torrents wait in a queue at all. */
export function queueing(app: AppInfo): boolean {
  const q = app.queue;
  return q.maxActiveDownloads > 0 || q.maxActiveSeeds > 0 || q.maxActive > 0;
}

/** Places in the queue as qBittorrent counts them: from 1, only for unfinished torrents. */
export function queuePlaces(app: AppInfo, torrents: TorrentSummary[]): Map<string, number> {
  if (!queueing(app)) return new Map();
  const waiting = torrents.filter((t) => t.progress < 1).sort((a, b) => a.queuePosition - b.queuePosition);
  return new Map(waiting.map((t, i) => [t.id, i + 1]));
}

/** A torrent as `torrents/info` lists it. `place` is its place in the queue, 0 without one. */
export function torrentInfo(
  t: TorrentSummary,
  d: TorrentDetail | undefined,
  now: number,
  place = 0,
) {
  const eff = d?.effectiveSeedLimits ?? { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" as const };
  const lim = limits(eff);
  const left = amountLeft(t, d);
  const size = wantedSize(t, d);
  const addedOn = secs(t.addedAt);
  const completedOn = t.progress < 1 ? -1 : t.completedAt != null ? secs(t.completedAt) : addedOn;
  const moving = t.downloadRate > 0 || t.uploadRate > 0;
  const active = Math.max(0, secs(now - t.addedAt));
  const eta = t.progress < 1 && t.downloadRate > 0 ? Math.ceil(left / t.downloadRate) : ETA_INFINITY;
  return {
    added_on: addedOn,
    amount_left: left,
    auto_tmm: false,
    availability: -1,
    category: t.label ?? "",
    completed: Math.max(0, size - left),
    completion_on: completedOn,
    content_path: contentPath(t, d),
    dl_limit: d && d.limits.downloadRate > 0 ? d.limits.downloadRate : -1,
    dlspeed: t.downloadRate,
    download_path: t.unfinishedDir ?? "",
    downloaded: t.downloaded,
    downloaded_session: t.downloaded,
    eta,
    f_l_piece_prio: d?.firstLast ?? false,
    force_start: t.forced,
    hash: qbHash(t),
    inactive_seeding_time_limit: lim.idle,
    infohash_v1: t.infoHashV1 ?? "",
    infohash_v2: t.infoHashV2 ?? "",
    last_activity: moving ? secs(now) : addedOn,
    magnet_uri: d?.magnet ?? "",
    max_inactive_seeding_time: lim.idle,
    max_ratio: lim.ratio,
    max_seeding_time: lim.minutes,
    name: t.name,
    num_complete: Math.max(0, ...(d?.trackerStatus.map((s) => s.seeders ?? 0) ?? [0])),
    num_incomplete: Math.max(0, ...(d?.trackerStatus.map((s) => s.leechers ?? 0) ?? [0])),
    num_leechs: Math.max(0, t.peers - t.seeds),
    num_seeds: t.seeds,
    popularity: active > 0 ? (ratio(t) * MONTH) / active : 0,
    priority: place,
    private: t.private,
    progress: t.progress,
    ratio: ratio(t),
    ratio_limit: lim.ratio,
    save_path: t.savePath,
    seeding_time: d?.seedingSecs ?? 0,
    seeding_time_limit: lim.minutes,
    seen_complete: completedOn,
    seq_dl: sequential(d),
    size,
    state: qbState(t),
    super_seeding: d?.superSeed ?? false,
    tags: t.tags.join(", "),
    time_active: active,
    total_size: t.size,
    tracker: trackerUrl(d),
    trackers_count: d?.trackers.flat().length ?? 0,
    up_limit: d && d.limits.uploadRate > 0 ? d.limits.uploadRate : -1,
    uploaded: t.uploaded,
    uploaded_session: t.uploaded,
    upspeed: t.uploadRate,
  };
}

export type TorrentInfo = ReturnType<typeof torrentInfo>;

/** Seconds until the next announce; 0 when none is planned. */
function nextAnnounce(d: TorrentDetail, now: number): number {
  const at = d.trackerStatus.map((s) => s.nextAnnounceAt).filter((n) => n !== null);
  return at.length ? Math.max(0, secs(Math.min(...at) - now)) : 0;
}

/** `torrents/properties`. */
export function torrentProperties(t: TorrentSummary, d: TorrentDetail, now: number) {
  const info = torrentInfo(t, d, now);
  const elapsed = Math.max(0, secs(now - t.addedAt));
  return {
    addition_date: info.added_on,
    comment: d.comment ?? "",
    completion_date: info.completion_on,
    created_by: d.createdBy ?? "",
    creation_date: d.creationDate ?? -1, // already in seconds
    dl_limit: info.dl_limit,
    dl_speed: t.downloadRate,
    dl_speed_avg: elapsed > 0 ? Math.round(t.downloaded / elapsed) : 0,
    download_path: info.download_path,
    eta: info.eta,
    hash: info.hash,
    infohash_v1: info.infohash_v1,
    infohash_v2: info.infohash_v2,
    is_private: t.private,
    isPrivate: t.private,
    last_seen: info.last_activity,
    name: t.name,
    nb_connections: t.peers,
    nb_connections_limit: d.limits.maxConnections ?? -1,
    peers: Math.max(0, t.peers - t.seeds),
    peers_total: info.num_incomplete,
    piece_size: d.pieceLength,
    pieces_have: t.piecesHave,
    pieces_num: t.piecesTotal,
    reannounce: nextAnnounce(d, now),
    save_path: t.savePath,
    seeding_time: d.seedingSecs,
    seeds: t.seeds,
    seeds_total: info.num_complete,
    share_ratio: info.ratio,
    time_elapsed: elapsed,
    total_downloaded: t.downloaded,
    total_downloaded_session: t.downloaded,
    total_size: t.size,
    total_uploaded: t.uploaded,
    total_uploaded_session: t.uploaded,
    total_wasted: 0,
    up_limit: info.up_limit,
    up_speed: t.uploadRate,
    up_speed_avg: elapsed > 0 ? Math.round(t.uploaded / elapsed) : 0,
  };
}

/** apitorrent's normal file priority, of 0 (skip) to 7. */
const NORMAL_PRIORITY = 4;

/** qBittorrent's file priorities: 0 skip, 1 normal, 6 high, 7 maximal. */
function filePriority(p: number): number {
  if (p <= 0) return 0;
  if (p >= 7) return 7;
  return p > NORMAL_PRIORITY ? 6 : 1;
}

const FILE_PRIORITIES = new Map([[0, 0], [1, NORMAL_PRIORITY], [6, 6], [7, 7]]);

/** One of qBittorrent's file priorities as apitorrent's; `undefined` for anything else. */
export function fromFilePriority(p: number): number | undefined {
  return FILE_PRIORITIES.get(p);
}

/** `torrents/files`. */
export function torrentFiles(d: TorrentDetail) {
  let offset = 0;
  const pieceLength = Math.max(1, d.pieceLength);
  return d.files.map((f) => {
    const first = Math.floor(offset / pieceLength);
    const last = Math.max(first, Math.floor((offset + Math.max(0, f.length - 1)) / pieceLength));
    offset += f.length;
    return {
      availability: -1,
      index: f.index,
      is_seed: f.progress >= 1,
      name: f.path,
      piece_range: [first, last],
      priority: filePriority(f.priority),
      progress: f.progress,
      size: f.length,
    };
  });
}

/** qBittorrent's tracker statuses. */
const TRACKER_DISABLED = 0;
const TRACKER_NOT_CONTACTED = 1;
const TRACKER_WORKING = 2;
const TRACKER_NOT_WORKING = 4;

/** Whether a tracker has answered. One over WebSocket counts the swarm, but lists no peers. */
function answered(s: TrackerInfo): boolean {
  return s.peers !== null || s.seeders !== null || s.leechers !== null;
}

/** `torrents/trackers`: the DHT, PeX and LSD pseudo-entries first, as qBittorrent lists them. */
export function torrentTrackers(t: TorrentSummary, d: TorrentDetail) {
  // On I2P alone, there is peer exchange but neither of the others.
  const onlyI2p = t.network === "i2p";
  const pseudo = ["** [DHT] **", "** [PeX] **", "** [LSD] **"].map((url) => ({
    msg: "",
    num_downloaded: 0,
    num_leeches: 0,
    num_peers: 0,
    num_seeds: 0,
    status: t.private || (onlyI2p && url !== "** [PeX] **") ? TRACKER_DISABLED : TRACKER_WORKING,
    tier: -1,
    url,
  }));
  const real = d.trackerStatus.map((s) => ({
    msg: s.error ?? s.warning ?? "",
    num_downloaded: -1,
    num_leeches: s.leechers ?? -1,
    num_peers: s.peers ?? -1,
    num_seeds: s.seeders ?? -1,
    status: s.unused ? TRACKER_DISABLED : s.error ? TRACKER_NOT_WORKING : answered(s) ? TRACKER_WORKING : TRACKER_NOT_CONTACTED,
    tier: s.tier,
    url: s.url,
  }));
  return [...pseudo, ...real];
}

/** `torrents/pieceStates`: 0 missing (or not wanted), 1 downloading, 2 here. */
export function pieceStates(pieces: Uint8Array | null): number[] {
  return Array.from(pieces ?? [], (p) => (p === 3 ? 0 : p));
}

/** An `ip:port` as its parts, without the brackets of an IPv6 address. */
export function splitAddress(address: string): { ip: string; port: number } | undefined {
  const m = /^(?:\[([^\]]+)\]|([^:]+)):(\d{1,5})$/.exec(address.trim());
  return m ? { ip: m[1] ?? m[2]!, port: Number(m[3]) } : undefined;
}

/** Whether it is what qBittorrent takes for a peer: an IPv4 or a bracketed IPv6 address, and a port. */
export function isPeer(address: string): boolean {
  const a = splitAddress(address);
  if (!a || a.port < 1 || a.port > 65535) return false;
  if (address.trim().startsWith("[")) return a.ip.includes(":") && URL.canParse(`http://[${a.ip}]/`);
  const parts = a.ip.split(".");
  return parts.length === 4 && parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255);
}

/** qBittorrent's peer flags, in its order, with its words for them and when they apply. */
const PEER_FLAGS: [string, string, (has: (flag: string) => boolean) => boolean][] = [
  ["D", "Interested (local) and unchoked (peer)", (has) => has("I") && !has("c")],
  ["d", "Interested (local) and choked (peer)", (has) => has("I") && has("c")],
  ["U", "Interested (peer) and unchoked (local)", (has) => has("i") && !has("C")],
  ["u", "Interested (peer) and choked (local)", (has) => has("i") && has("C")],
  ["K", "Not interested (local) and unchoked (peer)", (has) => !has("I") && !has("c")],
  ["?", "Not interested (peer) and unchoked (local)", (has) => !has("i") && !has("C")],
  ["I", "Incoming connection", (has) => !has("O")],
  ["E", "Encrypted traffic", (has) => has("E")],
  ["P", "μTP", (has) => has("U")],
];

/** A peer as `sync/torrentPeers` lists it. */
function peer(t: TorrentSummary, p: PeerInfo) {
  const flags = PEER_FLAGS.filter(([, , applies]) => applies((f) => p.flags.includes(f)));
  // A peer on I2P has a name there, and no IP address or port.
  const where = p.address.endsWith(".b32.i2p") ? { i2p_dest: p.address } : (splitAddress(p.address) ?? { ip: p.address, port: 0 });
  return {
    client: p.client,
    connection: p.flags.includes("U") ? "μTP" : p.flags.includes("W") ? "WebRTC" : "BT",
    country_code: p.country?.toLowerCase() ?? "",
    dl_speed: p.downloadRate,
    downloaded: p.downloaded,
    // Which files it is sending: apitorrent doesn't keep that.
    files: "",
    flags: flags.map(([f]) => f).join(" "),
    flags_desc: flags.map(([f, words]) => `${f} = ${words}`).join("\n"),
    ...where,
    peer_id_client: "",
    progress: p.progress,
    relevance: p.progress >= 1 && t.progress < 1 ? 1 : 0,
    up_speed: p.uploadRate,
    uploaded: p.uploaded,
  };
}

/** `sync/torrentPeers`, as a full update. */
export function torrentPeers(t: TorrentSummary, d: TorrentDetail, rid: number) {
  return {
    full_update: true,
    peers: Object.fromEntries(d.peers.map((p) => [p.address, peer(t, p)])),
    rid,
    show_flags: d.countriesFrom !== null,
  };
}

/** A torrent, and its details unless it was removed meanwhile. */
export interface Detailed {
  t: TorrentSummary;
  d: TorrentDetail | undefined;
}

/** The torrents of each tracker, by its URL: `trackers` of `sync/maindata`. */
export function trackerTorrents(torrents: Detailed[]) {
  const out: Record<string, string[]> = {};
  for (const { t, d } of torrents) {
    for (const url of d?.trackers.flat() ?? []) (out[url] ??= []).push(qbHash(t));
  }
  return out;
}

/**
 * How the server is doing, for `server_state`. For what apitorrent doesn't measure, these are
 * the values qBittorrent sends when there is nothing to report: nothing wasted, and a disk
 * cache at rest.
 */
export function serverStats(s: AppStats) {
  return {
    alltime_dl: s.totalDownloaded,
    alltime_ul: s.totalUploaded,
    average_time_queue: 0,
    // -1 when the disk can't be read, as in qBittorrent.
    free_space_on_disk: s.freeSpace ?? -1,
    global_ratio: s.totalDownloaded > 0 && s.totalUploaded > 0 ? (s.totalUploaded / s.totalDownloaded).toFixed(2) : "-",
    queued_io_jobs: 0,
    read_cache_hits: "0",
    read_cache_overload: "0",
    total_buffers_size: 0,
    total_peer_connections: s.connections,
    total_queued_size: 0,
    total_wasted_session: 0,
    write_cache_overload: "0",
  };
}

/** The server's speed limits now in force, in bytes per second; 0 means unlimited. */
export function rateLimits(app: AppInfo) {
  const l = app.speeds.alt.on ? app.speeds.alt : app.speeds;
  return { download: l.downloadRate, upload: l.uploadRate };
}

/** `app/preferences`: what the *arr apps and friends read, from apitorrent's settings. */
const CONTENT_LAYOUTS: Record<TopFolder, string> = { asIs: "Original", always: "Subfolder", never: "NoSubfolder" };

/** The top folder a client asks for: `contentLayout`, or `root_folder` from before 4.3.2. */
export function topFolder(layout: string | undefined, rootFolder: string | undefined): TopFolder | undefined {
  const named = (Object.keys(CONTENT_LAYOUTS) as TopFolder[]).find((k) => CONTENT_LAYOUTS[k].toLowerCase() === layout?.toLowerCase());
  if (named) return named;
  if (rootFolder === "true") return "asIs";
  return rootFolder === "false" ? "never" : undefined;
}

export function preferences(app: AppInfo) {
  const l = app.seedLimits;
  const action = { pause: 0, remove: 1, removeWithData: 3 }[l.action] ?? 0;
  const q = app.queue;
  const limit = (n: number) => (n > 0 ? n : -1);
  const { speeds, unfinished, skipFiles, topFolder } = app;
  return {
    alt_dl_limit: speeds.alt.downloadRate,
    alt_up_limit: speeds.alt.uploadRate,
    auto_tmm_enabled: false,
    create_subfolder_enabled: topFolder !== "never",
    dht: true,
    dl_limit: speeds.downloadRate,
    excluded_file_names: skipFiles.patterns.join("\n"),
    excluded_file_names_enabled: skipFiles.enabled,
    incomplete_files_ext: unfinished.ending,
    listen_port: app.peerPort,
    lsd: true,
    max_active_downloads: limit(q.maxActiveDownloads),
    max_active_torrents: limit(q.maxActive),
    max_active_uploads: limit(q.maxActiveSeeds),
    max_inactive_seeding_time: l.idleMinutes > 0 ? l.idleMinutes : -1,
    max_inactive_seeding_time_enabled: l.idleMinutes > 0,
    max_ratio: l.ratio > 0 ? l.ratio : -1,
    max_ratio_act: action,
    max_ratio_enabled: l.ratio > 0,
    max_seeding_time: l.seedMinutes > 0 ? l.seedMinutes : -1,
    max_seeding_time_enabled: l.seedMinutes > 0,
    pex: true,
    preallocate_all: app.reserveSpace,
    queueing_enabled: queueing(app),
    save_path: app.downloadDir,
    scheduler_enabled: speeds.alt.scheduled,
    // SSL torrents share the ordinary port.
    ssl_enabled: true,
    ssl_listen_port: app.peerPort,
    start_paused_enabled: false,
    temp_path: unfinished.folder,
    temp_path_enabled: unfinished.folder !== "",
    torrent_content_layout: CONTENT_LAYOUTS[topFolder],
    up_limit: speeds.uploadRate,
    web_ui_address: "*",
  };
}
