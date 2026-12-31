import { describe, expect, test } from "bun:test";

import type { TorrentSettings } from "../api/generated/TorrentSettings";
import { ApiRequestError } from "../api/client";
import { buildEdit, common, describeReport, eachOf, EMPTY_FORM, parseTrackerLines, trackerCounts } from "./bulkEdit";

function settings(id: string, trackers: string[][], label: string | null = null): TorrentSettings {
  return {
    id,
    label,
    tags: [],
    savePath: "/downloads",
    limits: { downloadRate: 0, uploadRate: 0, maxConnections: null, uploadSlots: null },
    seedLimits: null,
    trackers,
    unwantedPolicy: "hold",
    effectiveMoveCompleted: { enabled: false, to: "", when: "eachFile", rules: [] },
  };
}

describe("bulk edit", () => {
  test("finished files move by the settings, or to a folder, not both", () => {
    expect(buildEdit(["a"], { ...EMPTY_FORM, moveFinished: true })).toEqual({ ids: ["a"], moveFinished: true });
    expect(buildEdit(["a"], { ...EMPTY_FORM, moveFinished: true, location: "/x" })).toEqual({ ids: ["a"], savePath: "/x" });
  });

  test("common values", () => {
    expect(common([])).toEqual({ kind: "none" });
    expect(common(["a", "a"])).toEqual({ kind: "same", value: "a" });
    expect(common(["a", null, "b", "a"])).toEqual({ kind: "mixed", distinct: 3 });
    expect(common([{ r: 1 }, { r: 1 }])).toEqual({ kind: "same", value: { r: 1 } });
  });

  test("tracker counts, most listed first, each torrent counted once", () => {
    const s = [settings("1", [["http://a"], ["http://b", "http://a"]]), settings("2", [["http://b"]]), settings("3", [])];
    expect(trackerCounts(s)).toEqual([
      { url: "http://b", count: 2 },
      { url: "http://a", count: 1 },
    ]);
  });

  test("nothing changed is no edit", () => {
    expect(buildEdit(["1"], EMPTY_FORM)).toBeNull();
    expect(buildEdit(["1"], { ...EMPTY_FORM, add: " \n\n" })).toBeNull();
  });

  test("only changed fields are sent", () => {
    expect(buildEdit(["1", "2"], { ...EMPTY_FORM, up: 512, label: " tv " })).toEqual({
      ids: ["1", "2"],
      label: "tv",
      limits: { uploadRate: 512 * 1024 },
    });
    expect(buildEdit(["1"], { ...EMPTY_FORM, label: "", peers: 0, seed: { kind: "follow" } })).toEqual({
      ids: ["1"],
      label: "",
      limits: { maxConnections: 0 },
      seedLimits: { limits: null },
    });
  });

  test("tags are added and taken off, and the others stay", () => {
    expect(buildEdit(["1"], { ...EMPTY_FORM, addTags: ["hd"], removeTags: new Set(["old"]) })).toEqual({
      ids: ["1"],
      tags: { add: ["hd"], remove: ["old"] },
    });
  });

  test("tracker edits: a removed URL isn't also replaced, blank replacements are dropped", () => {
    const edit = buildEdit(["1"], {
      ...EMPTY_FORM,
      remove: new Set(["http://old"]),
      replace: new Map([
        ["http://old", "http://new"],
        ["http://a", " http://a2 "],
        ["http://b", "  "],
      ]),
      add: "http://c\nhttp://c\n http://d ",
    });
    expect(edit?.trackers).toEqual({
      replace: [{ from: "http://a", to: "http://a2" }],
      remove: ["http://old"],
      add: ["http://c", "http://d"],
    });
  });

  test("a location is sent only when one is typed", () => {
    expect(buildEdit(["1"], { ...EMPTY_FORM, location: "  " })).toBeNull();
    expect(buildEdit(["1"], { ...EMPTY_FORM, location: " /media/tv " })).toEqual({ ids: ["1"], savePath: "/media/tv" });
  });

  test("tracker lines", () => {
    expect(parseTrackerLines("a\r\n\n b \na")).toEqual(["a", "b"]);
  });

  test("reports", () => {
    expect(describeReport({ updated: ["1"], failed: [] })).toBe("Updated 1 torrent.");
    expect(describeReport({ updated: ["1", "2"], failed: [{ id: "3", code: "x", message: "y" }] })).toBe("Updated 2 of 3 torrents; 1 failed.");
    expect(describeReport({ updated: [], failed: [{ id: "3", code: "x", message: "y" }] })).toBe("1 torrent didn't change.");
  });

  test("eachOf runs every id and collects failures", async () => {
    const r = await eachOf(["1", "2", "3"], async (id) => {
      if (id === "2") throw new ApiRequestError(404, "not_found", "no such torrent");
    }, 2);
    expect(r.updated.sort()).toEqual(["1", "3"]);
    expect(r.failed).toEqual([{ id: "2", code: "not_found", message: "no such torrent" }]);
  });
});
