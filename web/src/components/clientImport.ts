// The import wizard's filters and choices, apart from the dialog so they can be tested.
// The matching follows the server's `client_import::matches`: a filter field that is set
// must match, and a list matches when any entry does.

import type { ImportOptions } from "../api/generated/ImportOptions";
import type { ImportPreviewTorrent } from "../api/generated/ImportPreviewTorrent";
import type { ImportSettingsView } from "../api/generated/ImportSettingsView";
import type { ProxySettings } from "../api/generated/ProxySettings";
import type { SeedLimits } from "../api/generated/SeedLimits";
import { formatRate } from "../format";

export interface WizardFilter {
  /** Labels to show; empty shows every label. `""` is "no label". */
  labels: string[];
  /** One tracker host, or "" for any. `example.org` also matches its subdomains. */
  tracker: string;
  state: "any" | "complete" | "incomplete";
  /** Whether it runs in the client it comes from. */
  there: "any" | "paused" | "running";
  /** Words that must all appear in the name, ignoring case. */
  name: string;
}

export const NO_FILTER: WizardFilter = { labels: [], tracker: "", state: "any", there: "any", name: "" };

/** `host` is `wanted` or one of its subdomains. */
export function hostMatches(host: string, wanted: string): boolean {
  const h = host.toLowerCase();
  const w = wanted.toLowerCase().replace(/^\.+/, "");
  return h === w || h.endsWith(`.${w}`);
}

export function complete(t: ImportPreviewTorrent): boolean {
  return t.progress !== null && t.progress >= 1;
}

export function matches(t: ImportPreviewTorrent, f: WizardFilter): boolean {
  if (f.labels.length > 0) {
    const label = (t.label ?? "").toLowerCase();
    if (!f.labels.some((l) => l.toLowerCase() === label)) return false;
  }
  if (f.tracker && !t.trackers.some((h) => hostMatches(h, f.tracker))) return false;
  if (f.state !== "any" && complete(t) !== (f.state === "complete")) return false;
  if (f.there !== "any" && t.paused !== (f.there === "paused")) return false;
  const words = f.name.toLowerCase().split(/\s+/).filter((w) => w !== "");
  if (words.length > 0) {
    const name = t.name.toLowerCase();
    if (!words.every((w) => name.includes(w))) return false;
  }
  return true;
}

/** Whether the torrent can be ticked: not already in the space, and no problem. */
export function importable(t: ImportPreviewTorrent): boolean {
  return !t.present && t.problem === null;
}

/**
 * Storage roots for a new space that holds `paths`: each save path, without the ones
 * inside another. Separators are compared as they are; the server checks again.
 */
export function rootsFor(paths: string[]): string[] {
  const norm = (p: string) => p.replace(/[\\/]+$/, "");
  const unique = [...new Set(paths.map(norm).filter((p) => p !== ""))].sort();
  const inside = (p: string, root: string) => p !== root && (p.startsWith(`${root}/`) || p.startsWith(`${root}\\`));
  return unique.filter((p) => !unique.some((r) => inside(p, r)));
}

/** `path` is one of `roots` or inside one; with no roots, anything is. */
export function within(path: string, roots: string[]): boolean {
  const norm = (p: string) => p.replace(/[\\/]+$/, "");
  const p = norm(path);
  return roots.length === 0 || roots.map(norm).some((r) => p === r || p.startsWith(`${r}/`) || p.startsWith(`${r}\\`));
}

/** A slug the server accepts: lowercase letters, digits and inner hyphens, at most 40. */
export function validSlug(slug: string): boolean {
  return /^[a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?$/.test(slug);
}

// What comes over: the import's options, and what the ticked torrents have of each.

/** The server's default: everything per torrent, none of the client's own settings. */
export const DEFAULT_OPTIONS: ImportOptions = {
  labels: true,
  labelRenames: [],
  queueOrder: true,
  addedDates: true,
  totals: true,
  skippedFiles: true,
  trackers: true,
  torrentLimits: true,
  seedLimits: true,
  moveCompleted: true,
  sequential: true,
  firstLast: true,
  superSeed: true,
  settings: { downloadRate: false, uploadRate: false, maxConnections: false, queueSlots: false, ignoreSlow: false, seedLimits: false, encryption: false, discovery: false, proxy: false },
};

const sameLimits = (a: SeedLimits | null, b: SeedLimits | null) =>
  a === null || b === null ? a === b : a.ratio === b.ratio && a.seedMinutes === b.seedMinutes && a.action === b.action;

/** What the ticked torrents carry, option by option. */
export interface Carried {
  torrents: number;
  size: number;
  /** Label there (`""`: none) → how many. Sorted by label. */
  labels: [string, number][];
  downloaded: number;
  uploaded: number;
  /** With seeding time or totals at all. */
  withTotals: number;
  withSkippedFiles: number;
  skippedFiles: number;
  renamedFiles: number;
  withRenamedFiles: number;
  editedTrackers: number;
  withLimits: number;
  /** Seed limits of their own, different from the client's global ones. */
  ownSeedLimits: number;
  /** Moved somewhere when they complete. */
  moveCompleted: number;
  /** Downloaded in order there. */
  sequential: number;
  /** First and last pieces first there. */
  firstLast: number;
  /** Super-seeding there. */
  superSeed: number;
  /** Private trackers' hosts → how many torrents. */
  privateHosts: [string, number][];
  /** An option that doesn't carry over → how many torrents have it. */
  notCarried: [string, number][];
  /** Torrents running there. */
  running: number;
  /** `.torrent` files the client left but doesn't list. */
  leftovers: number;
}

export function carried(torrents: ImportPreviewTorrent[], global: SeedLimits | null): Carried {
  const count = <K>(m: Map<K, number>, k: K) => m.set(k, (m.get(k) ?? 0) + 1);
  const labels = new Map<string, number>();
  const hosts = new Map<string, number>();
  const notes = new Map<string, number>();
  const c: Carried = {
    torrents: torrents.length,
    size: 0,
    labels: [],
    downloaded: 0,
    uploaded: 0,
    withTotals: 0,
    withSkippedFiles: 0,
    skippedFiles: 0,
    renamedFiles: 0,
    withRenamedFiles: 0,
    editedTrackers: 0,
    withLimits: 0,
    ownSeedLimits: 0,
    moveCompleted: 0,
    sequential: 0,
    firstLast: 0,
    superSeed: 0,
    privateHosts: [],
    notCarried: [],
    running: 0,
    leftovers: 0,
  };
  for (const t of torrents) {
    c.size += t.size;
    count(labels, t.label ?? "");
    c.downloaded += t.downloaded;
    c.uploaded += t.uploaded;
    if (t.downloaded > 0 || t.uploaded > 0 || t.seedingSecs > 0) c.withTotals++;
    if (t.skippedFiles > 0) c.withSkippedFiles++;
    c.skippedFiles += t.skippedFiles;
    if (t.renamedFiles > 0) c.withRenamedFiles++;
    c.renamedFiles += t.renamedFiles;
    if (t.editedTrackers) c.editedTrackers++;
    if (t.limits.downloadRate > 0 || t.limits.uploadRate > 0 || t.limits.maxConnections !== null || t.limits.uploadSlots !== null) c.withLimits++;
    if (!sameLimits(t.seedLimits, global)) c.ownSeedLimits++;
    if (t.moveCompleted) c.moveCompleted++;
    if (t.sequential) c.sequential++;
    if (t.firstLast) c.firstLast++;
    if (t.superSeed) c.superSeed++;
    if (t.private) for (const h of t.trackers) count(hosts, h);
    for (const n of t.notCarried) count(notes, n);
    if (!t.paused) c.running++;
    if (t.leftover) c.leftovers++;
  }
  const byKey = <V>(m: Map<string, V>) => [...m.entries()].sort(([a], [b]) => a.localeCompare(b));
  c.labels = byKey(labels);
  c.privateHosts = byKey(hosts);
  c.notCarried = byKey(notes);
  return c;
}

/** What a label becomes here: itself, a new name, or none (null). */
export function labelAfter(o: ImportOptions, label: string): string | null {
  if (label === "" || !o.labels) return null;
  const r = o.labelRenames.find((x) => x.from.toLowerCase() === label.toLowerCase());
  if (!r) return label;
  const to = r.to?.trim() ?? "";
  return to === "" ? null : to;
}

/** Options with `label` renamed to `to` (null or empty: dropped; `label` itself: unchanged). */
export function renameLabel(o: ImportOptions, label: string, to: string | null): ImportOptions {
  const rest = o.labelRenames.filter((x) => x.from.toLowerCase() !== label.toLowerCase());
  return { ...o, labelRenames: to === label ? rest : [...rest, { from: label, to }] };
}

/** One of the client's settings, as the options name it. */
export type SettingKey = keyof ImportOptions["settings"];

/** Encryption in words, for the tick boxes. */
const ENCRYPTION: Record<ImportSettingsView["encryption"], string> = {
  disabled: "off",
  enabled: "on when the peer can",
  preferPlaintext: "the handshake only, when the peer allows",
  required: "required",
};

export type SettingRow = {
  key: SettingKey;
  label: string;
  value: string;
  /** Changed there from the client's default. */
  changed: boolean;
  note?: string;
};

/**
 * The client's settings an import can take, as rows: the instance-wide ones (slow torrents,
 * encryption) only for the default space.
 */
export function settingRows(s: ImportSettingsView, defaultSpace: boolean): SettingRow[] {
  const rate = (b: number | null) => (b === null || b === 0 ? "no limit" : `${formatRate(b)}`);
  const n = (v: number | null) => (v === null ? "no limit" : String(v));
  const row = (key: SettingKey, label: string, value: string, note?: string): SettingRow => ({
    key,
    label,
    value,
    changed: s.changed[key],
    ...(note ? { note } : {}),
  });
  const rows: SettingRow[] = [
    row("downloadRate", "Download speed", rate(s.downloadRate)),
    row("uploadRate", "Upload speed", rate(s.uploadRate)),
    row("maxConnections", "Connections", n(s.maxConnections)),
    row("queueSlots", "Active torrents", `${n(s.maxActiveDownloading)} downloading, ${n(s.maxActiveSeeding)} seeding, ${n(s.maxActive)} in all`),
  ];
  if (defaultSpace) rows.push(row("ignoreSlow", "Slow torrents", s.dontCountSlow ? "don't count against the limits" : "count"));
  rows.push(row("seedLimits", "Stop seeding at", describeSeedLimits(s.seedLimits)));
  if (defaultSpace) {
    rows.push(row("encryption", "Encryption", ENCRYPTION[s.encryption], s.encryptionNote ?? undefined));
    const d = s.discovery;
    const onOff = (on: boolean) => (on ? "on" : "off");
    rows.push(
      row(
        "discovery",
        "Peer discovery and port forwarding",
        `DHT ${onOff(d.dht)}, local discovery ${onOff(d.lsd)}, UPnP ${onOff(d.upnp)}, NAT-PMP ${onOff(d.natpmp)}`,
        "Applies when the daemon next restarts.",
      ),
    );
  }
  // The proxy is the instance's, so only an import into the default space takes it.
  if (defaultSpace) rows.push(row("proxy", "Proxy", describeProxy(s.proxy)));
  return rows;
}

const THEN: Record<SeedLimits["action"], string> = { pause: "pause", remove: "remove", removeWithData: "remove with its files" };

/** Seed limits in words: "ratio 2, then pause". */
export function describeSeedLimits(l: SeedLimits | null): string {
  const at = l === null ? [] : [l.ratio > 0 && `ratio ${l.ratio}`, l.seedMinutes > 0 && `${l.seedMinutes} minutes of seeding`].filter((w): w is string => !!w);
  return l === null || at.length === 0 ? "off" : `${at.join(" or ")}, then ${THEN[l.action]}`;
}

const PROXY_NAMES: Record<ProxySettings["type"], string> = { none: "none", socks4: "SOCKS4", socks5: "SOCKS5", http: "HTTP" };

/** A proxy in words: "SOCKS5 proxy.example:1080 as me (with a password); peers and trackers through it, forced". */
export function describeProxy(p: ProxySettings | null): string {
  if (p === null || p.type === "none") return "none";
  let out = `${PROXY_NAMES[p.type]} ${p.host}:${p.port}`;
  if (p.username !== "") out += ` as ${p.username}`;
  if (p.passwordSet) out += " (with a password)";
  const through = [p.proxyHostnames && "names", (p.proxyPeers || p.force) && "peers", (p.proxyTrackers || p.force) && "trackers"].filter((w): w is string => !!w);
  if (through.length > 0) out += `; ${through.length === 1 ? through[0] : `${through.slice(0, -1).join(", ")} and ${through[through.length - 1]}`} through it`;
  if (p.force) out += "; forced";
  return out;
}
