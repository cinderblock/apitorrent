import { describe, expect, test } from "bun:test";

import { foldersAbove, renamedTo, rootOf, splitPath, stemLength } from "./renameModel";

describe("renaming a path", () => {
  test("splits off the last part", () => {
    expect(splitPath("Show/extras/c.jpg")).toEqual({ above: "Show/extras/", name: "c.jpg" });
    expect(splitPath("a.iso")).toEqual({ above: "", name: "a.iso" });
  });

  test("finds a torrent's files under the names they have on disk", () => {
    expect(rootOf({ name: "Show", root: null })).toBe("Show");
    expect(rootOf({ name: "My show", root: "Show" })).toBe("Show");
    expect(rootOf({ name: "Show", root: "" })).toBeUndefined();
    expect(rootOf({ name: "Show" })).toBe("Show");
  });

  test("lists the folders above a file", () => {
    expect(foldersAbove("Show/extras/c.jpg")).toEqual(["Show", "Show/extras"]);
    expect(foldersAbove("a.iso")).toEqual([]);
  });

  test("selects the name without its extension", () => {
    expect(stemLength("Episode 1.mkv")).toBe("Episode 1".length);
    expect(stemLength(".hidden")).toBe(".hidden".length);
    expect(stemLength("README")).toBe("README".length);
    expect(stemLength("Dr. Who and the rest")).toBe("Dr. Who and the rest".length);
  });

  test("replaces only the last part", () => {
    expect(renamedTo("Show/a.mkv", " one.mkv ")).toBe("Show/one.mkv");
    expect(renamedTo("Show/a.mkv", "new/a.mkv")).toBe("Show/new/a.mkv");
    expect(renamedTo("Show", "Film")).toBe("Film");
    expect(renamedTo("Show/a.mkv", "a.mkv")).toBeNull();
    expect(renamedTo("Show/a.mkv", "  ")).toBeNull();
  });
});
