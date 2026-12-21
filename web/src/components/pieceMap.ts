// The piece map: reading what the server sends, and grouping pieces into squares. A byte per
// piece, as in `PieceMapUpdate`: its state in the high two bits, and how many connected peers
// have a missing one, besides the seeds, in the low six.

import type { PieceMapUpdate } from "../api/generated/PieceMapUpdate";

export const MISSING = 0;
export const DOWNLOADING = 1;
export const HERE = 2;
export const SKIPPED = 3;

/** Stands for pieces that didn't change. */
const UNCHANGED = 0xff;

export type PieceMap = {
  revision: number;
  /** Connected peers that have every piece. */
  seeds: number;
  pieces: Uint8Array;
};

/** The map after an update. `null` when the update is about a map we don't have. */
export function applyUpdate(old: PieceMap | null, update: PieceMapUpdate): PieceMap | null {
  if (!update.whole && old?.pieces.length !== update.count) return null;
  const runs = atob(update.runs);
  const unchanged = !update.whole && old !== null;
  if (unchanged && update.revision === old.revision && update.seeds === old.seeds) return old;
  const pieces = unchanged ? old.pieces.slice() : new Uint8Array(update.count);
  let at = 0;
  let i = 0;
  while (i < runs.length) {
    let length = 0;
    let shift = 0;
    let byte: number;
    do {
      byte = runs.charCodeAt(i++);
      length |= (byte & 0x7f) << shift;
      shift += 7;
    } while (byte >= 0x80);
    const value = runs.charCodeAt(i++);
    if (value !== UNCHANGED) pieces.fill(value, at, at + length);
    at += length;
  }
  return { revision: update.revision, seeds: update.seeds, pieces };
}

/** Pieces `from` up to but not including `to`, as one square or as the whole torrent. */
export type Cell = {
  from: number;
  to: number;
  here: number;
  downloading: number;
  missing: number;
  skipped: number;
  /** How many connected peers have the rarest missing piece; null when none is missing. */
  rarest: number | null;
};

export function cellOf(map: PieceMap, from: number, to: number): Cell {
  const counts = [0, 0, 0, 0];
  let rarest = Infinity;
  for (let i = from; i < to; i++) {
    const byte = map.pieces[i]!;
    const state = byte >> 6;
    counts[state]!++;
    if (state === MISSING && (byte & 63) < rarest) rarest = byte & 63;
  }
  return {
    from,
    to,
    missing: counts[MISSING]!,
    downloading: counts[DOWNLOADING]!,
    here: counts[HERE]!,
    skipped: counts[SKIPPED]!,
    rarest: rarest === Infinity ? null : rarest + map.seeds,
  };
}

/** How many pieces each square stands for, so that at most `most` squares are drawn. */
export function piecesPerCell(count: number, most: number): number {
  return Math.max(1, Math.ceil(count / Math.max(1, most)));
}

export function cells(map: PieceMap, perCell: number): Cell[] {
  const out: Cell[] = [];
  for (let from = 0; from < map.pieces.length; from += perCell) {
    out.push(cellOf(map, from, Math.min(from + perCell, map.pieces.length)));
  }
  return out;
}

/** How easy missing pieces are to get: nobody connected has them, one peer does, a few, many. */
export type Reach = "none" | "one" | "few" | "many";

export const REACHES: readonly Reach[] = ["none", "one", "few", "many"];

export function reachOf(peers: number): Reach {
  return peers === 0 ? "none" : peers === 1 ? "one" : peers < 5 ? "few" : "many";
}

/** Missing pieces by how many connected peers have them. */
export function missingByReach(map: PieceMap): Record<Reach, number> {
  const out: Record<Reach, number> = { none: 0, one: 0, few: 0, many: 0 };
  for (const byte of map.pieces) {
    if (byte >> 6 === MISSING) out[reachOf((byte & 63) + map.seeds)]++;
  }
  return out;
}
