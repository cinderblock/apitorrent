/** Usenet downloads in SABnzbd's shapes. */

import type { AppStats, DownloadSummary } from "@apitorrent/plugin-sdk";

/** The category of a download that has none. */
export const NO_CATEGORY = "*";

/** What SABnzbd says when the disk is the reason, word for word: clients look for it, and don't blame the release. */
export const DISK_MESSAGE = "Unpacking failed, write error or disk is full?";

const MIB = 1024 * 1024;
const GIB = 1024 * MIB;

/** The label a category stands for. */
export function labelOf(category: string | undefined): string | undefined {
  const c = (category ?? "").trim();
  return c === "" || c === NO_CATEGORY || c.toLowerCase() === "default" || c.toLowerCase() === "none" ? undefined : c;
}

export const categoryOf = (d: DownloadSummary) => d.label ?? NO_CATEGORY;

/**
 * Where SABnzbd would list a download: a post is in the queue until all of it is here, and in the
 * history from then on. One that waits for something only a person can give (a password, a news
 * server that lets it in) stays in the queue, so that clients don't take the release for a bad one.
 */
export function inHistory(d: DownloadSummary): boolean {
  switch (d.state) {
    case "checking":
    case "unpacking":
    case "complete":
      return true;
    case "error":
      return d.problem !== "needsPassword" && d.problem !== "newsServer";
    default:
      return false;
  }
}

/** The status of a download in the queue. */
export function queueStatus(d: DownloadSummary): string {
  if (d.state === "queued") return "Queued";
  if (d.state === "paused" || d.state === "error") return "Paused";
  return "Downloading";
}

/** The status of a download in the history. */
export function historyStatus(d: DownloadSummary): string {
  if (d.state === "checking") return "Verifying";
  if (d.state === "unpacking") return "Extracting";
  return d.state === "complete" ? "Completed" : "Failed";
}

/** `H:MM:SS`, with a day's hours in front of it from the first day on: `D:HH:MM:SS`. */
export function duration(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  const two = (n: number) => String(n).padStart(2, "0");
  const clock = `${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
  const hours = Math.floor(s / 3600);
  return hours < 24 ? `${hours}:${clock}` : `${Math.floor(hours / 24)}:${two(hours % 24)}:${clock}`;
}

/** `1.5 GB`, with SABnzbd's units, which are powers of 1024. */
export function units(bytes: number): string {
  let n = bytes;
  let unit = 0;
  while (n >= 1024 && unit < 4) {
    n /= 1024;
    unit++;
  }
  return `${n.toFixed(unit === 0 ? 0 : 1)} ${["B", "KB", "MB", "GB", "TB"][unit]}`;
}

const mb = (bytes: number) => (bytes / MIB).toFixed(2);

function left(d: DownloadSummary): number {
  return Math.max(0, (d.size ?? 0) - d.done);
}

/** The time `bytes` take at `rate`; none while nothing arrives. */
const eta = (bytes: number, rate: number) => duration(rate > 0 ? bytes / rate : 0);

export function queueSlot(d: DownloadSummary, index: number) {
  const size = d.size ?? 0;
  return {
    status: queueStatus(d),
    index,
    password: "",
    avg_age: "0d",
    script: "None",
    direct_unpack: null,
    mb: mb(size),
    mbleft: mb(left(d)),
    mbmissing: "0.00",
    size: units(size),
    sizeleft: units(left(d)),
    // Clients read this prefix as "it needs a password".
    filename: d.problem === "needsPassword" ? `ENCRYPTED / ${d.name}` : d.name,
    labels: d.problem === "needsPassword" ? ["ENCRYPTED"] : [],
    priority: d.forced ? "Force" : "Normal",
    cat: categoryOf(d),
    timeleft: eta(left(d), d.downloadRate),
    percentage: String(size > 0 ? Math.floor((Math.min(d.done, size) / size) * 100) : 0),
    nzo_id: d.id,
    unpackopts: "3",
    time_added: Math.floor(d.addedAt / 1000),
  };
}

/** The queue, with the slots a request asked for out of `all`, which is everything in it. */
export function queue(all: DownloadSummary[], matching: DownloadSummary[], slots: DownloadSummary[], start: number, stats: AppStats, version: string) {
  const rate = all.reduce((n, d) => n + d.downloadRate, 0);
  const size = all.reduce((n, d) => n + (d.size ?? 0), 0);
  const remaining = all.reduce((n, d) => n + left(d), 0);
  const free = stats.freeSpace ?? 0;
  const paused = all.length > 0 && all.every((d) => queueStatus(d) === "Paused");
  return {
    version,
    paused,
    pause_int: "0",
    paused_all: false,
    status: paused ? "Paused" : all.some((d) => queueStatus(d) === "Downloading") ? "Downloading" : "Idle",
    speed: units(rate).replace(/B$/, "").trim(),
    kbpersec: (rate / 1024).toFixed(2),
    speedlimit: "100",
    speedlimit_abs: "",
    mb: mb(size),
    mbleft: mb(remaining),
    size: units(size),
    sizeleft: units(remaining),
    timeleft: eta(remaining, rate),
    diskspace1: (free / GIB).toFixed(2),
    diskspace2: (free / GIB).toFixed(2),
    diskspace1_norm: units(free),
    diskspace2_norm: units(free),
    have_warnings: "0",
    noofslots: matching.length,
    noofslots_total: all.length,
    start,
    limit: slots.length,
    finish: start + slots.length,
    slots: slots.map((d, i) => queueSlot(d, start + i)),
  };
}

/** `path` and a name in it, in the style of separators `path` has. */
export function join(path: string, name: string): string {
  const sep = path.includes("\\") && !path.includes("/") ? "\\" : "/";
  return path.endsWith(sep) ? `${path}${name}` : `${path}${sep}${name}`;
}

function failMessage(d: DownloadSummary): string {
  if (d.state !== "error") return "";
  return d.problem === "disk" ? DISK_MESSAGE : (d.message ?? "The download failed");
}

export function historySlot(d: DownloadSummary) {
  const status = historyStatus(d);
  const ended = d.completedAt ?? Date.now();
  const folder = join(d.savePath, d.name);
  return {
    nzo_id: d.id,
    name: d.name,
    nzb_name: `${d.name}.nzb`,
    category: categoryOf(d),
    status,
    fail_message: failMessage(d),
    action_line: d.stepDone === null || d.state === "complete" ? "" : `${status}: ${Math.floor(d.stepDone * 100)}%`,
    bytes: d.size ?? 0,
    downloaded: d.done,
    size: units(d.size ?? 0),
    download_time: Math.max(0, Math.round((ended - d.addedAt) / 1000)),
    postproc_time: 0,
    completed: Math.floor(ended / 1000),
    time_added: Math.floor(d.addedAt / 1000),
    // Clients import from here, so it is only there once they may.
    storage: status === "Completed" || status === "Failed" ? folder : "",
    path: folder,
    pp: "D",
    script: "None",
    script_line: "",
    stage_log: [],
    loaded: status !== "Completed" && status !== "Failed",
    archive: false,
  };
}

/** The name and the password in `Name{{password}}`, which is how indexers and clients write them. */
export function nameAndPassword(name: string): { name: string; password?: string } {
  const m = /^(.*?)\s*\{\{(.+)\}\}\s*$/s.exec(name);
  return m ? { name: m[1]!, password: m[2]! } : { name };
}

/** The name an NZB file's own name gives. */
export const nameOfFile = (file: string) => file.replace(/^.*[\\/]/, "").replace(/\.nzb$/i, "").trim();
