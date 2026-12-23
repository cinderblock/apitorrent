import { describe, expect, test } from "bun:test";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import {
  applySync,
  clearAllViewFilters,
  countByFilter,
  groups,
  initialSyncState,
  parseSearchQuery,
  setCategoryFilter,
  setStatusFilter,
  tags,
  toggleTagFilter,
  toggleExcludeCategory,
  toggleExcludeStatus,
  trackers,
  visibleTorrents,
  type View,
} from "./torrents";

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
    completedAt: null,
    importedAt: null,
    label: null,
    tags: [],
    savePath: "/d",
    private: false,
    error: null,
    queuePosition: 0,
    forced: false,
    group: null,
    supersededBy: null,
    supersededByUpdate: false,
    waitingIn: null,
    leftoverIn: null, root: null, unfinishedDir: null, lowSpaceOn: null, reservation: null, allSkipped: false, certificateProblem: null, network: "internet",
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

test("the status sort orders each status by progress, and speed adds both directions", () => {
  const map = new Map(
    [
      t("seed", { state: "seeding", progress: 1, uploadRate: 50 }),
      t("most", { progress: 0.9, downloadRate: 30, uploadRate: 30 }),
      t("least", { progress: 0.1, downloadRate: 40 }),
    ].map((x) => [x.id, x]),
  );
  const ids = (key: View["sort"]["key"], descending: boolean) =>
    visibleTorrents(map, { filter: "all", label: null, search: "", sort: { key, descending } }).map((r) => r.id);
  expect(ids("state", false)).toEqual(["least", "most", "seed"]);
  expect(ids("speed", true)).toEqual(["most", "seed", "least"]);
});

test("the import date sorts apart from the added date, torrents added here as the oldest", () => {
  const map = new Map(
    [
      t("here", { addedAt: 30 }),
      t("first", { addedAt: 20, importedAt: 40 }),
      t("second", { addedAt: 10, importedAt: 50 }),
    ].map((x) => [x.id, x]),
  );
  const newest = (key: View["sort"]["key"]) =>
    visibleTorrents(map, { filter: "all", label: null, search: "", sort: { key, descending: true } }).map((r) => r.id);
  expect(newest("addedAt")).toEqual(["here", "first", "second"]);
  expect(newest("importedAt")).toEqual(["second", "first", "here"]);
});

test("the completed date sorts torrents without one as the oldest", () => {
  const map = new Map([t("none"), t("late", { completedAt: 20 }), t("early", { completedAt: 10 })].map((x) => [x.id, x]));
  const view: View = { filter: "all", label: null, search: "", sort: { key: "completedAt", descending: true } };
  expect(visibleTorrents(map, view).map((r) => r.id)).toEqual(["late", "early", "none"]);
});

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
    expect(r.state.complete).toBe(false);
    r = applySync(r.state, { type: "snapshotPart", torrents: [t("b"), t("c")] });
    if (!r.ok) throw new Error(r.reason);
    expect([...r.state.torrents.keys()]).toEqual(["a", "b", "c"]);
    expect(r.state.loading).toBeNull();
    expect(r.state.complete).toBe(true);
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
    expect(r.state.complete).toBe(true);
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

describe("filter exclusions and search negation", () => {
  const baseView: View = {
    filter: "all",
    excludeFilters: [],
    label: null,
    excludeLabels: [],
    tags: [],
    excludeTags: [],
    group: null,
    excludeGroups: [],
    tracker: null,
    excludeTrackers: [],
    search: "",
    sort: { key: "name", descending: false },
  };

  const map = new Map(
    [
      t("a", { name: "Ubuntu-26.04", state: "seeding", uploadRate: 1024, label: "linux", group: "isos", trackers: ["alpha.org", "backup.org"] }),
      t("b", { name: "Ubuntu 24.04", state: "seeding", uploadRate: 0, label: "linux", group: "isos", trackers: ["beta.org"] }),
      t("c", { name: "Raspberry Pi OS", state: "paused", label: "pi", group: "arm", trackers: ["gamma.org"] }),
      t("d", { name: "Debian Netinst", state: "downloading", downloadRate: 2048, label: null, group: null, trackers: [] }),
    ].map((x) => [x.id, x]),
  );

  test("excludes one or more trackers while keeping torrents on other trackers or with none", () => {
    const withoutAlpha = visibleTorrents(map, toggleExcludeCategory(baseView, "tracker", "alpha.org"));
    expect(withoutAlpha.map((r) => r.id)).toEqual(["d", "c", "b"]);

    const withoutAlphaAndBeta = visibleTorrents(
      map,
      toggleExcludeCategory(toggleExcludeCategory(baseView, "tracker", "alpha.org"), "tracker", "beta.org"),
    );
    expect(withoutAlphaAndBeta.map((r) => r.id)).toEqual(["d", "c"]);

    // Including tracker alpha.org while excluding backup.org hides multi-tracker torrent `a`.
    const alphaNotBackup = toggleExcludeCategory(setCategoryFilter(baseView, "tracker", "alpha.org"), "tracker", "backup.org");
    expect(visibleTorrents(map, alphaNotBackup)).toEqual([]);

    // Clicking Any clears both positive and excluded trackers.
    const cleared = setCategoryFilter(withoutAlphaAndBeta.length ? toggleExcludeCategory(baseView, "tracker", "alpha.org") : baseView, "tracker", null);
    expect(cleared.tracker).toBeNull();
    expect(cleared.excludeTrackers).toEqual([]);
  });

  test("excludes labels and groups while keeping unlabeled/ungrouped torrents", () => {
    const notLinux = toggleExcludeCategory(baseView, "label", "linux");
    expect(visibleTorrents(map, notLinux).map((r) => r.id)).toEqual(["d", "c"]);

    const notIsos = toggleExcludeCategory(baseView, "group", "isos");
    expect(visibleTorrents(map, notIsos).map((r) => r.id)).toEqual(["d", "c"]);

    // Excluding a label replaces a positive label filter rather than creating a redundant pair.
    const switched = toggleExcludeCategory(setCategoryFilter(baseView, "label", "pi"), "label", "linux");
    expect(switched.label).toBeNull();
    expect(switched.excludeLabels).toEqual(["linux"]);

    // Toggling the same exclusion again removes it.
    expect(toggleExcludeCategory(switched, "label", "linux").excludeLabels).toEqual([]);
  });

  test("tags combine: a torrent must have all that are asked for, and none left out", () => {
    const tagged = new Map([...map.values()].map((x) => [x.id, { ...x, tags: { a: ["hd", "old"], b: ["hd"], c: ["old"] }[x.id] ?? [] }]));
    const ids = (view: View) => visibleTorrents(tagged, view).map((r) => r.id);
    const hd = setCategoryFilter(baseView, "tag", "hd");
    expect(ids(hd)).toEqual(["b", "a"]);
    const both = toggleTagFilter(hd, "old");
    expect(both.tags).toEqual(["hd", "old"]);
    expect(ids(both)).toEqual(["a"]);
    expect(ids(toggleTagFilter(both, "hd"))).toEqual(["c", "a"]);
    // Clicking one of them shows just that one.
    expect(setCategoryFilter(both, "tag", "old").tags).toEqual(["old"]);

    // Left out, a tag is no longer asked for, and the other way around.
    const hdNotOld = toggleExcludeCategory(both, "tag", "old");
    expect([hdNotOld.tags, hdNotOld.excludeTags]).toEqual([["hd"], ["old"]]);
    expect(ids(hdNotOld)).toEqual(["b"]);
    expect(toggleTagFilter(hdNotOld, "old")).toEqual({ ...both, excludeTags: [] });
    expect(ids(toggleExcludeCategory(baseView, "tag", "old"))).toEqual(["d", "b"]);

    expect(clearAllViewFilters(hdNotOld)).toEqual(baseView);
    expect(ids({ ...baseView, search: "old -hd" })).toEqual(["c"]);
    expect(tags(tagged)).toEqual([["hd", 2], ["old", 2]]);
    const byTag = (descending: boolean) => ids({ ...baseView, sort: { key: "tags", descending } });
    expect(byTag(false)).toEqual(["b", "a", "c", "d"]);
  });

  test("excludes statuses and supports combining active with concrete states", () => {
    const notPaused = toggleExcludeStatus(baseView, "paused");
    expect(visibleTorrents(map, notPaused).map((r) => r.id)).toEqual(["d", "b", "a"]);

    // Idle seeding torrents: Seeding AND NOT Active.
    const idleSeeds = toggleExcludeStatus(setStatusFilter(baseView, "seeding"), "active");
    expect(idleSeeds.filter).toBe("seeding");
    expect(idleSeeds.excludeFilters).toEqual(["active"]);
    expect(visibleTorrents(map, idleSeeds).map((r) => r.id)).toEqual(["b"]);

    // Active torrents that aren't seeding: Active AND NOT Seeding.
    const activeNonSeeds = setStatusFilter(toggleExcludeStatus(baseView, "seeding"), "active");
    expect(activeNonSeeds.filter).toBe("active");
    expect(activeNonSeeds.excludeFilters).toEqual(["seeding"]);
    expect(visibleTorrents(map, activeNonSeeds).map((r) => r.id)).toEqual(["d"]);

    // Excluding a disjoint concrete status clears the previous concrete status filter.
    const switched = toggleExcludeStatus(setStatusFilter(baseView, "seeding"), "paused");
    expect(switched.filter).toBe("all");
    expect(switched.excludeFilters).toEqual(["paused"]);

    // Clear all resets every exclusion and search.
    const allCleared = clearAllViewFilters({
      ...idleSeeds,
      excludeLabels: ["pi"],
      excludeGroups: ["arm"],
      excludeTrackers: ["beta.org"],
      search: "-foo",
    });
    expect(allCleared).toEqual(baseView);
  });

  test("search query parses negated terms, phrases, and preserves inner hyphens", () => {
    expect(parseSearchQuery("ubuntu-26.04 -beta.org")).toEqual({
      include: ["ubuntu-26.04"],
      exclude: ["beta.org"],
    });
    expect(parseSearchQuery('-"raspberry pi" linux -')).toEqual({
      include: ["linux"],
      exclude: ["raspberry pi"],
    });
    expect(parseSearchQuery('"-literal"')).toEqual({
      include: ["-literal"],
      exclude: [],
    });

    // Exclude a tracker via search box.
    expect(visibleTorrents(map, { ...baseView, search: "-alpha.org" }).map((r) => r.id)).toEqual(["d", "c", "b"]);
    // Combine positive and negative search terms.
    expect(visibleTorrents(map, { ...baseView, search: "ubuntu -24.04" }).map((r) => r.id)).toEqual(["a"]);
    // Exclude a group via search box.
    expect(visibleTorrents(map, { ...baseView, search: "-isos" }).map((r) => r.id)).toEqual(["d", "c"]);
    // Lone `-` while typing does not hide everything.
    expect(visibleTorrents(map, { ...baseView, search: "-" }).map((r) => r.id)).toEqual(["d", "c", "b", "a"]);
  });
});
