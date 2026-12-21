import { describe, expect, test } from "bun:test";

import type { PieceMapUpdate } from "../api/generated/PieceMapUpdate";
import { applyUpdate, cellOf, cells, missingByReach, piecesPerCell, type PieceMap } from "./pieceMap";

const HERE = 0x80;
const COMING = 0x40;
const SKIPPED = 0xc0;

/** Runs as the server writes them: a length in LEB128, then the byte. */
function update(runs: [number, number][], over: Partial<PieceMapUpdate> = {}): PieceMapUpdate {
  let bytes = "";
  for (const [length, value] of runs) {
    let left = length;
    while (left >= 0x80) {
      bytes += String.fromCharCode((left & 0x7f) | 0x80);
      left >>= 7;
    }
    bytes += String.fromCharCode(left, value);
  }
  return { revision: 1, whole: true, count: runs.reduce((n, r) => n + r[0], 0), seeds: 0, runs: btoa(bytes), ...over };
}

const map = (pieces: number[], seeds = 0): PieceMap => ({ revision: 1, seeds, pieces: Uint8Array.from(pieces) });

describe("piece map", () => {
  test("a whole map, then what changed in it", () => {
    const first = applyUpdate(null, update([[300, HERE], [1, 5], [2, COMING]]))!;
    expect(first.pieces).toHaveLength(303);
    expect([...first.pieces.slice(298)]).toEqual([HERE, HERE, 5, COMING, COMING]);

    const next = applyUpdate(first, update([[300, 0xff], [1, HERE], [2, 0xff]], { whole: false, revision: 2, seeds: 3 }))!;
    expect([...next.pieces.slice(298)]).toEqual([HERE, HERE, HERE, COMING, COMING]);
    expect([next.revision, next.seeds]).toEqual([2, 3]);
    // The one before is as it was: something may still be drawing it.
    expect(first.pieces[300]).toBe(5);
  });

  test("nothing new keeps the same map, and an unknown one asks again", () => {
    const first = applyUpdate(null, update([[4, 0]]))!;
    expect(applyUpdate(first, update([[4, 0xff]], { whole: false }))).toBe(first);
    expect(applyUpdate(null, update([[4, 0xff]], { whole: false }))).toBeNull();
    expect(applyUpdate(first, update([[5, 0xff]], { whole: false }))).toBeNull();
  });

  test("groups pieces into squares", () => {
    expect(piecesPerCell(100, 1000)).toBe(1);
    expect(piecesPerCell(1001, 1000)).toBe(2);
    expect(piecesPerCell(100_000, 1400)).toBe(72);
    const m = map([HERE, HERE, COMING | 1, 4, 2, SKIPPED, SKIPPED], 1);
    const [a, b, c, d] = cells(m, 2) as [ReturnType<typeof cellOf>, ReturnType<typeof cellOf>, ReturnType<typeof cellOf>, ReturnType<typeof cellOf>];
    expect(a).toEqual({ from: 0, to: 2, here: 2, downloading: 0, missing: 0, skipped: 0, rarest: null });
    // Seeds have every piece, so they count on top.
    expect(b).toEqual({ from: 2, to: 4, here: 0, downloading: 1, missing: 1, skipped: 0, rarest: 5 });
    expect(c.rarest).toBe(3);
    expect([d.from, d.to, d.skipped]).toEqual([6, 7, 1]);
  });

  test("missing pieces by how many peers have them", () => {
    const pieces = [HERE, SKIPPED, COMING, 0, 1, 2, 4, 5, 63];
    expect(missingByReach(map(pieces))).toEqual({ none: 1, one: 1, few: 2, many: 2 });
    expect(missingByReach(map(pieces, 1))).toEqual({ none: 0, one: 1, few: 2, many: 3 });
  });

  test("a hundred thousand pieces take a moment, not a frame's worth of seconds", () => {
    const big = map(Array.from({ length: 100_000 }, (_, i) => i % 60));
    const start = performance.now();
    cells(big, 72);
    missingByReach(big);
    expect(performance.now() - start).toBeLessThan(200);
  });
});
