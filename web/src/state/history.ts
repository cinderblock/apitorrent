/**
 * Lightweight rolling history for bandwidth and connections sparklines.
 * Sampled on a steady interval from the live torrent map and session stats, so idle
 * periods flatten cleanly to zero without extra server requests.
 */

import type { TorrentMap } from "./torrents";

export interface RateSeries {
  down: number[];
  up: number[];
}

export interface ActivityHistory {
  sessionDown: number[];
  sessionUp: number[];
  connections: number[];
  perTorrent: Map<string, RateSeries>;
}

/** What the activity chart draws, and the numbers beside it. */
export interface ChartSamples {
  down: readonly number[];
  up: readonly number[];
  connections: readonly number[];
  totalDown: number;
  totalUp: number;
  connectionsNow: number | null;
}

export const RATE_SAMPLE_SECS = 2;
export const CONN_SAMPLE_SECS = 3;
/** Retain up to 30 minutes of session rate samples (2s cadence) so window changes show past data immediately. */
export const SESSION_RATE_CAP = 900;
/** Retain up to 30 minutes of connection samples (3s cadence). */
export const SESSION_CONN_CAP = 600;
const TORRENT_WINDOW = 24;

export function createHistory(): ActivityHistory {
  return {
    sessionDown: [],
    sessionUp: [],
    connections: [],
    perTorrent: new Map(),
  };
}

/** Clear session-level sparkline series without disturbing per-torrent tracking. */
export function clearSessionHistory(history: ActivityHistory): void {
  history.sessionDown.length = 0;
  history.sessionUp.length = 0;
  history.connections.length = 0;
}

/** Return the most recent samples covering `windowSecs` at `sampleSecs` per tick. */
export function sliceHistoryWindow(
  series: readonly number[],
  windowSecs: number,
  sampleSecs: number,
): readonly number[] {
  const count = Math.max(2, Math.round(windowSecs / sampleSecs));
  if (series.length <= count) return series;
  return series.slice(series.length - count);
}

/** The highest sample, or 0 without any. */
export function seriesPeak(series: readonly number[]): number {
  let peak = 0;
  for (const v of series) if (v > peak) peak = v;
  return peak;
}

function pushCapped(arr: number[], value: number, limit: number): void {
  arr.push(value);
  if (arr.length > limit) arr.splice(0, arr.length - limit);
}

/** Record one tick of torrent transfer rates (session totals + per-torrent series). */
export function recordRates(history: ActivityHistory, torrents: TorrentMap): void {
  let totalDown = 0;
  let totalUp = 0;

  for (const t of torrents.values()) {
    totalDown += t.downloadRate;
    totalUp += t.uploadRate;
    const existing = history.perTorrent.get(t.id);
    if (existing) {
      pushCapped(existing.down, t.downloadRate, TORRENT_WINDOW);
      pushCapped(existing.up, t.uploadRate, TORRENT_WINDOW);
      // Drop series that have been completely idle for the full window to keep memory small.
      if (existing.down.every((v) => v === 0) && existing.up.every((v) => v === 0)) {
        history.perTorrent.delete(t.id);
      }
    } else if (t.downloadRate > 0 || t.uploadRate > 0) {
      // Seed with a leading zero so the first active tick draws a rising edge.
      history.perTorrent.set(t.id, {
        down: [0, t.downloadRate],
        up: [0, t.uploadRate],
      });
    }
  }

  // Prune removed torrents.
  for (const id of history.perTorrent.keys()) {
    if (!torrents.has(id)) history.perTorrent.delete(id);
  }

  pushCapped(history.sessionDown, totalDown, SESSION_RATE_CAP);
  pushCapped(history.sessionUp, totalUp, SESSION_RATE_CAP);
}

/** Record one sample of session peer connections. */
export function recordConnections(history: ActivityHistory, count: number): void {
  pushCapped(history.connections, Math.max(0, count), SESSION_CONN_CAP);
}
