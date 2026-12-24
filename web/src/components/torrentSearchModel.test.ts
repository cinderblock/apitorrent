import { describe, expect, test } from "bun:test";

import type { SearchResult } from "../api/generated/SearchResult";
import { DEFAULT_VIEW, formatAge, indexersOf, shownResults, sortedBy } from "./torrentSearchModel";

const result = (id: string, more: Partial<SearchResult> = {}): SearchResult => ({
  id,
  kind: "torrent",
  title: `Title ${id}`,
  size: null,
  seeders: null,
  leechers: null,
  published: null,
  indexers: ["One"],
  details: null,
  torrent: null,
  ...more,
});

describe("search results", () => {
  const all = [
    result("1", { title: "Some Film 2", seeders: 5, size: 10, indexers: ["One", "Two"] }),
    result("2", { title: "some film 10", seeders: null, size: 30 }),
    result("3", { title: "Another", seeders: 50, size: null, indexers: ["Two"] }),
  ];
  const ids = (view: Partial<typeof DEFAULT_VIEW>) => shownResults(all, { ...DEFAULT_VIEW, ...view }).map((r) => r.id);

  test("the best seeded come first, and what isn't known comes last either way", () => {
    expect(ids({})).toEqual(["3", "1", "2"]);
    expect(ids({ descending: false })).toEqual(["1", "3", "2"]);
    expect(ids({ sort: "size" })).toEqual(["2", "1", "3"]);
    expect(ids({ sort: "title", descending: false })).toEqual(["3", "1", "2"]);
  });

  test("filters go together", () => {
    expect(ids({ text: "FILM some" })).toEqual(["1", "2"]);
    expect(ids({ minSeeders: 1 })).toEqual(["3", "1"]);
    expect(ids({ indexers: ["Two"] })).toEqual(["3", "1"]);
    expect(ids({ indexers: ["Two"], text: "film" })).toEqual(["1"]);
    expect(indexersOf(all)).toEqual([
      { name: "One", count: 2 },
      { name: "Two", count: 2 },
    ]);
  });

  test("a column sorts from its useful end, then the other way", () => {
    const bySize = sortedBy(DEFAULT_VIEW, "size");
    expect([bySize.sort, bySize.descending]).toEqual(["size", true]);
    expect(sortedBy(bySize, "size").descending).toBe(false);
    expect(sortedBy(DEFAULT_VIEW, "title").descending).toBe(false);
  });

  test("ages are short", () => {
    const now = Date.UTC(2026, 11, 21);
    const h = 3_600_000;
    const ages: [number, string][] = [
      [-h, "0 min"],
      [h / 2, "30 min"],
      [5 * h, "5 h"],
      [72 * h, "3 days"],
      [100 * 24 * h, "3 months"],
      [800 * 24 * h, "2 years"],
    ];
    for (const [ago, text] of ages) expect(formatAge(now - ago, now)).toBe(text);
  });
});
