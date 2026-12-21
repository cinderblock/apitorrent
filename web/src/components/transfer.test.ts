import { describe, expect, test } from "bun:test";

import type { TransferHistory } from "../api/generated/TransferHistory";
import { speedMarks, stepPath, stretchAt, stretches, stretchLabel, timeMarks } from "./transfer";

const T = Date.UTC(2026, 11, 20, 12);
const HOUR = 3_600_000;

function history(part: Partial<TransferHistory> = {}): TransferHistory {
  return {
    totals: { downloaded: 0, uploaded: 0, since: T - 30 * 24 * HOUR, startedWithDownloaded: 0, startedWithUploaded: 0 },
    from: T,
    until: T + 2.5 * HOUR,
    starts: [T, T + HOUR, T + 2 * HOUR],
    downloaded: [3600, 7200, 1800],
    uploaded: [0, 3600, 0],
    ...part,
  };
}

describe("stretches", () => {
  test("bytes over how long it lasted, also for the one under way", () => {
    expect(stretches(history()).map((s) => [s.down, s.up])).toEqual([
      [1, 0],
      [2, 1],
      [1, 0],
    ]);
  });

  test("the first begins when counting did", () => {
    const totals = { ...history().totals, since: T + HOUR / 2 };
    const [first] = stretches(history({ totals }));
    expect(first!.from).toBe(T + HOUR / 2);
    expect(first!.down).toBe(2);
  });

  test("one that only just began is left out", () => {
    expect(stretches(history({ until: T + 2 * HOUR + 500 }))).toHaveLength(2);
  });

  test("the one a moment is in, or the nearest", () => {
    const all = stretches(history());
    expect(stretchAt(all, T - 5)).toBe(0);
    expect(stretchAt(all, T + HOUR)).toBe(1);
    expect(stretchAt(all, T + 9 * HOUR)).toBe(2);
    expect(stretchAt([], T)).toBeNull();
  });
});

test("speed marks are round, start at 0, and reach the top", () => {
  const KIB = 1024;
  expect(speedMarks(0)).toEqual([0, KIB]);
  expect(speedMarks(3.5 * KIB)).toEqual([0, KIB, 2 * KIB, 3 * KIB, 4 * KIB]);
  expect(speedMarks(900 * KIB)).toEqual([0, 500 * KIB, 1000 * KIB]);
  expect(speedMarks(2100 * KIB).at(-1)).toBe(3 * KIB * KIB);
});

describe("time marks", () => {
  test("round, in order, and no more than asked for", () => {
    for (const days of [0.1, 1, 7, 30, 365, 2000]) {
      const { at, unit } = timeMarks(T - days * 24 * HOUR, T, 7);
      expect(at.length).toBeLessThanOrEqual(7);
      expect(at.length).toBeGreaterThan(days < 1 ? 1 : 2);
      expect([...at].sort((a, b) => a - b)).toEqual(at);
      for (const ms of at) {
        const d = new Date(ms);
        expect(d.getMinutes()).toBe(0);
        if (unit !== "hour") expect(d.getHours()).toBe(0);
        if (unit === "month") expect(d.getDate()).toBe(1);
      }
    }
  });
});

test("a day reads as one day, not two", () => {
  const from = new Date(2026, 11, 20).getTime();
  const to = new Date(2026, 11, 21).getTime();
  expect(stretchLabel({ from, to }, "year")).toBe(new Date(from).toLocaleDateString(undefined, { dateStyle: "medium" }));
});

test("the outline is level through each stretch", () => {
  const all = stretches(history());
  expect(stepPath(all, (s) => 10 - s.down, (ms) => (ms - T) / HOUR)).toBe("M0.0,9.0H1.0L1.0,8.0H2.0L2.0,9.0H2.5");
});
