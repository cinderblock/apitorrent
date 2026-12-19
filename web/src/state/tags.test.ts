import { expect, test } from "bun:test";

import { splitTags, tagCounts, withTags } from "./tags";

test("typed tags are split at commas, trimmed, each once", () => {
  expect(splitTags(" hd, old tv ,,hd\nHD ")).toEqual(["hd", "old tv", "HD"]);
  expect(splitTags(" , ")).toEqual([]);
  expect(withTags(["a"], ["b", "a"])).toEqual(["a", "b"]);
});

test("tags in a selection, most used first", () => {
  expect(tagCounts([{ tags: ["b", "a"] }, { tags: ["b"] }, { tags: [] }])).toEqual([
    { tag: "b", count: 2 },
    { tag: "a", count: 1 },
  ]);
});
