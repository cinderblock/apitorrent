// Helpers for rendering a torrent's tracker list: parsing announce URLs into readable
// host/scheme parts and summarising announce status across tiers.

import type { TrackerInfo } from "../api/generated/TrackerInfo";

export type ParsedTrackerUrl = {
  /** Lower-case protocol without the colon ("http", "udp", "wss"), or "" when unparseable. */
  scheme: string;
  /** Hostname without port (brackets stripped for display if present). */
  host: string;
  /** Explicit port string, or null when omitted / default. */
  port: string | null;
  /** Host plus `:port` when an explicit port is in the URL. */
  authority: string;
  /** Path and query portion, e.g. `/announce`. */
  pathAndQuery: string;
  raw: string;
};

export function parseTrackerUrl(raw: string): ParsedTrackerUrl {
  const trimmed = raw.trim();
  try {
    const u = new URL(trimmed);
    const scheme = u.protocol.replace(/:$/, "").toLowerCase();
    const host = u.hostname;
    const port = u.port || null;
    const authority = port ? `${host}:${port}` : host;
    const pathAndQuery = `${u.pathname === "/" && !u.search ? "" : u.pathname}${u.search}`;
    return { scheme, host, port, authority, pathAndQuery, raw: trimmed };
  } catch {
    return { scheme: "", host: trimmed, port: null, authority: trimmed, pathAndQuery: "", raw: trimmed };
  }
}

/** `unused`: the torrent can't use it as things are. */
export type TrackerStateKind = "working" | "error" | "pending" | "unused";

export function trackerState(t: TrackerInfo): TrackerStateKind {
  if (t.unused) return "unused";
  if (t.error) return "error";
  // A WebSocket tracker counts the swarm, but lists no peers.
  if (t.peers != null || t.seeders != null || t.leechers != null) return "working";
  return "pending";
}

export type TrackerSummary = {
  total: number;
  tiers: number;
  working: number;
  errors: number;
  pending: number;
  bestSeeds: number | null;
  bestLeechers: number | null;
  bestPeers: number | null;
};

export function summarizeTrackers(list: readonly TrackerInfo[]): TrackerSummary {
  const tierSet = new Set<number>();
  let working = 0;
  let errors = 0;
  let pending = 0;
  let bestSeeds: number | null = null;
  let bestLeechers: number | null = null;
  let bestPeers: number | null = null;

  for (const t of list) {
    tierSet.add(t.tier);
    const st = trackerState(t);
    if (st === "working") working += 1;
    else if (st === "error") errors += 1;
    else if (st === "pending") pending += 1;

    if (t.seeders != null) bestSeeds = bestSeeds === null ? t.seeders : Math.max(bestSeeds, t.seeders);
    if (t.leechers != null) bestLeechers = bestLeechers === null ? t.leechers : Math.max(bestLeechers, t.leechers);
    if (t.peers != null) bestPeers = bestPeers === null ? t.peers : Math.max(bestPeers, t.peers);
  }

  return {
    total: list.length,
    tiers: tierSet.size,
    working,
    errors,
    pending,
    bestSeeds,
    bestLeechers,
    bestPeers,
  };
}
