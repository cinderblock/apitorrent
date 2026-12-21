import { describe, expect, test } from "bun:test";

import type { SavedFilter } from "../api/generated/SavedFilter";
import { applyFilters, byName, filtersOf, sameFilters, savedFor } from "./savedFilters";
import type { View } from "./torrents";

const VIEW: View = { filter: "all", label: null, search: "", sort: { key: "name", descending: false } };

/** Something of every kind. */
const FULL: View = {
  filter: "seeding",
  excludeFilters: ["active"],
  label: "tv",
  excludeLabels: ["films"],
  tags: ["hd", "old"],
  excludeTags: ["keep"],
  group: "GRP",
  excludeGroups: ["OTHER"],
  tracker: "tracker.example",
  excludeTrackers: ["other.example"],
  search: "linux -beta",
  sort: { key: "size", descending: true },
};

const saved = (id: number, name: string, view: View): SavedFilter => ({ id, name, filters: filtersOf(view) });

describe("saved filters", () => {
  test("everything but the sort order is saved, and comes back", () => {
    const back = applyFilters(VIEW, filtersOf(FULL));
    expect(back).toEqual({ ...FULL, sort: VIEW.sort });
    expect(sameFilters(filtersOf(back), filtersOf(FULL))).toBe(true);
  });

  test("applying one replaces every filter there was", () => {
    const back = applyFilters(FULL, filtersOf({ ...VIEW, label: "music" }));
    expect(filtersOf(back)).toEqual(filtersOf({ ...VIEW, label: "music" }));
    expect(back.sort).toEqual(FULL.sort);
  });

  test("the order things were picked in doesn't matter, and what was picked does", () => {
    const now = filtersOf(FULL);
    expect(sameFilters(now, filtersOf({ ...FULL, tags: ["old", "hd"], search: " linux -beta " }))).toBe(true);
    for (const other of [
      { filter: "paused" },
      { excludeFilters: [] },
      { label: null },
      { excludeLabels: ["films", "music"] },
      { tags: ["hd"] },
      { excludeTags: ["other"] },
      { group: null },
      { excludeGroups: [] },
      { tracker: null },
      { excludeTrackers: [] },
      { search: "" },
    ] satisfies Array<Partial<View>>) {
      expect(sameFilters(now, filtersOf({ ...FULL, ...other }))).toBe(false);
    }
  });

  test("the one shown now is known, and of twins the one picked", () => {
    const list = [saved(1, "A", FULL), saved(2, "B", FULL), saved(3, "C", VIEW)];
    expect(savedFor(FULL, list, null)?.id).toBe(1);
    expect(savedFor(FULL, list, 2)?.id).toBe(2);
    expect(savedFor({ ...FULL, label: "x" }, list, 2)).toBeNull();
  });

  test("they are listed by name, numbers in order", () => {
    const names = [saved(1, "Part 10", VIEW), saved(2, "part 2", VIEW), saved(3, "A", VIEW)].sort(byName).map((s) => s.name);
    expect(names).toEqual(["A", "part 2", "Part 10"]);
  });
});
