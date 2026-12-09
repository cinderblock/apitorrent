import { describe, expect, test } from "bun:test";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { applySync, countByFilter, groups, initialSyncState, trackers, visibleTorrents } from "./torrents";

function t(id: string, over: Partial<TorrentSummary> = {}): TorrentSummary {
  return {
    id,
    space: 1,
    name: id,
    infoHashV1: null,
    infoHashV2: null,
    state: "downloading",
    progress: 0,
    size: 100,
    piecesHave: 0,
    piecesTotal: 10,
    downloaded: 0,
    uploaded: 0,
    downloadRate: 0,
    uploadRate: 0,
    peers: 0,
    seeds: 0,
    addedAt: 0,
    label: null,
    savePath: "/d",
    private: false,
    error: null,
    queuePosition: 0,
    group: null,
    supersededBy: null,
    inDeluge: null,
    leftoverFrom: null,
    trackers: [],
    trackerSeeds: null,
    trackerLeechers: null,
    downloadLimit: 0,
    uploadLimit: 0,
    seedingSecs: 0,
    libraryBytes: 0,
    ...over,
  };
}

describe("applySync", () => {
  test("snapshot then consecutive patches", () => {
    let r = applySync(initialSyncState, { type: "snapshot", revision: 5, torrents: [t("a")] });
    if (!r.ok) throw new Error(r.reason);
    r = applySync(r.state, { type: "patch", revision: 6, upserted: [t("b")], removed: ["a"] });
    if (!r.ok) throw new Error(r.reason);
    expect([...r.state.torrents.keys()]).toEqual(["b"]);
    expect(r.state.revision).toBe(6);
  });

  test("a revision gap or an early patch asks for a resync", () => {
    const early = applySync(initialSyncState, {
      type: "patch",
      revision: 1,
      upserted: [],
      removed: [],
    });
    expect(early.ok).toBe(false);
    const r = applySync(initialSyncState, { type: "snapshot", revision: 1, torrents: [] });
    if (!r.ok) throw new Error(r.reason);
    const gap = applySync(r.state, { type: "patch", revision: 3, upserted: [], removed: [] });
    expect(gap.ok).toBe(false);
  });
});

describe("applySync in parts", () => {
  test("parts show as they come; the last one completes the snapshot", () => {
    let r = applySync(initialSyncState, { type: "snapshot", revision: 4, torrents: [t("a")], total: 3 });
    if (!r.ok) throw new Error(r.reason);
    expect([...r.state.torrents.keys()]).toEqual(["a"]);
    expect(r.state.loading).toEqual({ received: 1, total: 3 });
    r = applySync(r.state, { type: "snapshotPart", torrents: [t("b"), t("c")] });
    if (!r.ok) throw new Error(r.reason);
    expect([...r.state.torrents.keys()]).toEqual(["a", "b", "c"]);
    expect(r.state.loading).toBeNull();
    r = applySync(r.state, { type: "patch", revision: 5, upserted: [], removed: ["b"] });
    if (!r.ok) throw new Error(r.reason);
    expect([...r.state.torrents.keys()]).toEqual(["a", "c"]);
  });

  test("a resync keeps the old list up until the new snapshot is complete", () => {
    let r = applySync(initialSyncState, { type: "snapshot", revision: 1, torrents: [t("old"), t("a")] });
    if (!r.ok) throw new Error(r.reason);
    r = applySync(r.state, { type: "snapshot", revision: 9, torrents: [t("a", { progress: 1 })], total: 2 });
    if (!r.ok) throw new Error(r.reason);
    expect([...r.state.torrents.keys()].sort()).toEqual(["a", "old"]);
    expect(r.state.torrents.get("a")?.progress).toBe(1);
    r = applySync(r.state, { type: "snapshotPart", torrents: [t("new")] });
    if (!r.ok) throw new Error(r.reason);
    expect([...r.state.torrents.keys()].sort()).toEqual(["a", "new"]);
  });

  test("a patch or a part out of order asks for a resync", () => {
    const stray = applySync(initialSyncState, { type: "snapshotPart", torrents: [t("a")] });
    expect(stray.ok).toBe(false);
    const r = applySync(initialSyncState, { type: "snapshot", revision: 1, torrents: [t("a")], total: 2 });
    if (!r.ok) throw new Error(r.reason);
    expect(applySync(r.state, { type: "patch", revision: 2, upserted: [], removed: [] }).ok).toBe(false);
  });
});

describe("visibleTorrents", () => {
  const all = new Map(
    [
      t("x2", { name: "Ubuntu 26.04", size: 5, label: "linux" }),
      t("x10", { name: "ubuntu 24.04", size: 50, state: "seeding" }),
      t("y", { name: "Raspberry Pi OS", size: 20, state: "paused", label: "pi" }),
    ].map((x) => [x.id, x]),
  );

  test("filters, searches and sorts", () => {
    const byName = visibleTorrents(all, {
      filter: "all",
      label: null,
      search: "",
      sort: { key: "name", descending: false },
    });
    expect(byName.map((r) => r.name)).toEqual(["Raspberry Pi OS", "ubuntu 24.04", "Ubuntu 26.04"]);

    const search = visibleTorrents(all, {
      filter: "all",
      label: null,
      search: "UBUNTU",
      sort: { key: "size", descending: true },
    });
    expect(search.map((r) => r.id)).toEqual(["x10", "x2"]);

    const label = visibleTorrents(all, {
      filter: "all",
      label: "pi",
      search: "",
      sort: { key: "name", descending: false },
    });
    expect(label.map((r) => r.id)).toEqual(["y"]);
  });

  test("counts", () => {
    const c = countByFilter(all);
    expect(c.all).toBe(3);
    expect(c.seeding).toBe(1);
    expect(c.paused).toBe(1);
  });
});

test("queued torrents are counted and sort by queue position", () => {
  const map = new Map(
    [t("b", { queuePosition: 1, state: "queued" }), t("a", { queuePosition: 2 }), t("c", { queuePosition: 0 })].map((x) => [x.id, x]),
  );
  expect(countByFilter(map).queued).toBe(1);
  const rows = visibleTorrents(map, { filter: "all", label: null, search: "", sort: { key: "queuePosition", descending: false } });
  expect(rows.map((r) => r.id)).toEqual(["c", "b", "a"]);
});

test("filters by tracker and group, and sorts by tracker and remaining", () => {
  const map = new Map(
    [
      t("a", { trackers: ["alpha.org", "backup.org"], group: "tv", size: 1000, progress: 0.2 }),
      t("b", { trackers: ["beta.org"], group: "movies", size: 1000, progress: 0.9 }),
      t("c", { trackers: [], group: null, size: 1000, progress: 0.5 }),
    ].map((x) => [x.id, x]),
  );
  expect(trackers(map)).toEqual([
    ["alpha.org", 1],
    ["backup.org", 1],
    ["beta.org", 1],
  ]);
  expect(groups(map)).toEqual([
    ["movies", 1],
    ["tv", 1],
  ]);
  expect(
    visibleTorrents(map, { filter: "all", label: null, tracker: "backup.org", search: "", sort: { key: "name", descending: false } }).map((r) => r.id),
  ).toEqual(["a"]);
  expect(
    visibleTorrents(map, { filter: "all", label: null, group: "movies", search: "", sort: { key: "name", descending: false } }).map((r) => r.id),
  ).toEqual(["b"]);
  expect(
    visibleTorrents(map, { filter: "all", label: null, search: "", sort: { key: "tracker", descending: false } }).map((r) => r.id),
  ).toEqual(["a", "b", "c"]);
  expect(
    visibleTorrents(map, { filter: "all", label: null, search: "", sort: { key: "remaining", descending: true } }).map((r) => r.id),
  ).toEqual(["a", "c", "b"]);
});
