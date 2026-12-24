import { describe, expect, test } from "bun:test";

import type { TagEdit } from "../api/generated/TagEdit";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { downloadRow } from "../state/downloads";
import { cleanEntries, type ContextMenuSubmenu } from "./contextMenuModel";
import { buildTorrentMenuEntries, buildTorrentMenuHeader, resolveContextSelection, shouldShowQueueActions, type TorrentMenuActions } from "./torrentMenuModel";

function makeTorrent(overrides: Partial<TorrentSummary> & { id: string; name: string }): TorrentSummary {
  return {
    space: 0,
    infoHashV1: "a".repeat(40),
    infoHashV2: null,
    state: "seeding",
    progress: 1,
    size: 1024 * 1024 * 1024,
    piecesHave: 100,
    piecesTotal: 100,
    downloaded: 1024 * 1024 * 1024,
    uploaded: 2 * 1024 * 1024 * 1024,
    downloadRate: 0,
    uploadRate: 0,
    peers: 3,
    seeds: 1,
    addedAt: 1700000000000,
    completedAt: null,
    importedAt: null,
    label: null,
    tags: [],
    savePath: "/downloads",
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
    ...overrides,
  };
}

const noop = () => {};

function makeActions(overrides: Partial<TorrentMenuActions> = {}): TorrentMenuActions {
  return {
    mayWrite: true,
    labels: ["linux", "tv"],
    tags: ["hd", "old"],
    onEditTags: noop,
    onNewTags: noop,
    onMakePack: noop,
    onExport: noop,
    onFilterTag: noop,
    onExcludeTag: noop,
    canOpenLocal: false,
    webBrowseUrl: null,
    sendsFiles: false,
    crossSeeds: true,
    onCrossSeed: noop,
    onSaveFiles: noop,
    onResume: noop,
    onPause: noop,
    onForceStart: noop,
    onRecheck: noop,
    onAnnounce: noop,
    onOpenWindow: noop,
    onInspectTab: noop,
    onOpenLocal: noop,
    onRevealLocal: noop,
    onBrowseWeb: noop,
    onEdit: noop,
    onRename: noop,
    onSetLabel: noop,
    onNewLabel: noop,
    onQueueMove: noop,
    onCopyNames: noop,
    onCopyMagnet: noop,
    onCopyHashes: noop,
    onCopyPaths: noop,
    onCopyTracker: noop,
    onFilterLabel: noop,
    onFilterGroup: noop,
    onFilterTracker: noop,
    onExcludeLabel: noop,
    onExcludeGroup: noop,
    onExcludeTracker: noop,
    onRemove: noop,
    ...overrides,
  };
}

describe("resolveContextSelection", () => {
  test("preserves multi-selection when right-clicking a selected torrent", () => {
    const res = resolveContextSelection(new Set(["a", "b"]), "b");
    expect([...res.ids].sort()).toEqual(["a", "b"]);
    expect(res.focus).toBe("b");
  });

  test("selects only the clicked torrent when it was not selected", () => {
    const res = resolveContextSelection(new Set(["a", "b"]), "c");
    expect([...res.ids]).toEqual(["c"]);
    expect(res.focus).toBe("c");
  });
});

describe("buildTorrentMenuHeader", () => {
  test("summarizes a single downloading torrent with rate and progress", () => {
    const t = makeTorrent({ id: "1", name: "Fedora.iso", state: "downloading", progress: 0.5, downloadRate: 1024 * 1024 });
    const h = buildTorrentMenuHeader([t]);
    expect(h.title).toBe("Fedora.iso");
    expect(h.subtitle).toContain("Downloading");
    expect(h.subtitle).toContain("50.0%");
    expect(h.subtitle).toContain("1.00 GiB");
    expect(h.subtitle).toContain("↓ 1.00 MiB/s");
  });

  test("summarizes multi-selection with total size and active/paused counts", () => {
    const t1 = makeTorrent({ id: "1", name: "A", state: "seeding", size: 1024 * 1024 });
    const t2 = makeTorrent({ id: "2", name: "B", state: "paused", size: 2 * 1024 * 1024 });
    const h = buildTorrentMenuHeader([t1, t2]);
    expect(h.title).toBe("2 torrents selected");
    expect(h.subtitle).toContain("3.00 MiB total");
    expect(h.subtitle).toContain("1 active");
    expect(h.subtitle).toContain("1 paused");
  });
});

describe("buildTorrentMenuEntries", () => {
  test("force start is ticked when every torrent is forced, and turns on for the rest otherwise", () => {
    const calls: [string[], boolean][] = [];
    const actions = makeActions({ onForceStart: (ids, on) => calls.push([ids, on]) });
    const one = makeTorrent({ id: "1", name: "A", forced: true });
    const two = makeTorrent({ id: "2", name: "B" });
    for (const [torrents, checked, hint] of [
      [[one], true, undefined],
      [[one, two], false, "1 of 2"],
      [[two], false, undefined],
    ] as const) {
      const entry = buildTorrentMenuEntries([...torrents], actions).find((e) => e.id === "force-start");
      if (entry?.kind !== "action") throw new Error("no force start");
      expect(entry.checked).toBe(checked);
      expect(entry.hint).toBe(hint);
      entry.onSelect();
    }
    expect(calls).toEqual([
      [["1"], false],
      [["1", "2"], true],
      [["2"], true],
    ]);
    expect(buildTorrentMenuEntries([one], makeActions({ mayWrite: false })).some((e) => e.id === "force-start")).toBe(false);
  });

  test("builds full single-torrent menu with desktop/web actions, label checks, filter, and remove", () => {
    const t = makeTorrent({
      id: "1",
      name: "Debian.iso",
      state: "paused",
      waitingIn: { client: "deluge", configDir: "/srv/deluge" },
      label: "linux",
      group: "isos",
      trackers: ["tracker.debian.org"],
    });
    const entries = cleanEntries(
      buildTorrentMenuEntries(
        [t],
        makeActions({
          canOpenLocal: true,
          webBrowseUrl: "https://files.example/downloads/",
        }),
      ),
    );
    const ids = entries.map((e) => (e.kind === "separator" ? "---" : e.kind === "label" ? e.text : e.id));
    expect(ids).toContain("resume");
    expect(ids).not.toContain("pause");
    expect(ids).toContain("recheck");
    expect(ids).toContain("open-window");
    expect(ids).toContain("inspect");
    expect(ids).toContain("local-open");
    expect(ids).toContain("local-reveal");
    expect(ids).toContain("web-browse");
    expect(ids).toContain("edit");
    expect(ids).toContain("label");
    expect(ids).toContain("queue");
    expect(ids).toContain("copy");
    expect(ids).toContain("filter");
    expect(ids).toContain("remove");

    const resume = entries.find((e) => e.kind === "action" && e.id === "resume");
    expect(resume?.kind === "action" && resume.hint).toBe("Deluge first");
    expect(ids).not.toContain("announce");

    const labelSub = entries.find((e) => e.kind === "submenu" && e.id === "label");
    expect(labelSub?.kind).toBe("submenu");
    if (labelSub?.kind === "submenu") {
      const linux = labelSub.items.find((i) => i.kind === "action" && i.id === "label-linux");
      expect(linux?.kind === "action" && linux.checked).toBe(true);
      expect(labelSub.items.some((i) => i.kind === "action" && i.id === "label-clear")).toBe(true);
    }

    const filterSub = entries.find((e) => e.kind === "submenu" && e.id === "filter");
    expect(filterSub?.kind).toBe("submenu");
    if (filterSub?.kind === "submenu") {
      const subIds = filterSub.items.map((i) => (i.kind === "action" ? i.id : i.kind));
      expect(subIds).toContain("filter-label");
      expect(subIds).toContain("filter-group");
      expect(subIds).toContain("filter-tracker");
      expect(subIds).toContain("exclude-label");
      expect(subIds).toContain("exclude-group");
      expect(subIds).toContain("exclude-tracker");
    }
  });

  test("a tag goes on, or off where every torrent has it", () => {
    const edits: TagEdit[] = [];
    const actions = makeActions({ onEditTags: (_, edit) => edits.push(edit) });
    const items = (torrents: TorrentSummary[]) => {
      const tags = buildTorrentMenuEntries(torrents, actions).find((e) => e.kind === "submenu" && e.id === "tags");
      return (tags as ContextMenuSubmenu).items.filter((i) => i.kind === "action");
    };
    const some = items([makeTorrent({ id: "a", name: "A", tags: ["hd", "old"] }), makeTorrent({ id: "b", name: "B", tags: ["old"] })]);
    expect(some.map((i) => [i.id, i.checked, i.hint])).toEqual([
      ["tag-hd", false, "1 of 2"],
      ["tag-old", true, undefined],
      ["tag-new", undefined, undefined],
      ["tag-clear", undefined, undefined],
    ]);
    for (const i of some) i.onSelect();
    expect(edits).toEqual([{ add: ["hd"] }, { remove: ["old"] }, { set: [] }]);
    expect(items([makeTorrent({ id: "a", name: "A", tags: [] })]).map((i) => i.id)).not.toContain("tag-clear");
  });

  test("restricts menu for read-only viewers while keeping Inspect, Copy, and Filter", () => {
    const t = makeTorrent({ id: "1", name: "Debian.iso", label: "linux" });
    const entries = cleanEntries(buildTorrentMenuEntries([t], makeActions({ mayWrite: false })));
    const ids = entries.map((e) => (e.kind === "separator" ? "---" : e.kind === "label" ? e.text : e.id));
    expect(ids).not.toContain("resume");
    expect(ids).not.toContain("pause");
    expect(ids).not.toContain("recheck");
    expect(ids).not.toContain("announce");
    expect(ids).not.toContain("edit");
    expect(ids).not.toContain("label");
    expect(ids).not.toContain("queue");
    expect(ids).not.toContain("remove");
    expect(ids).toContain("open-window");
    expect(ids).toContain("inspect");
    expect(ids).toContain("copy");
    expect(ids).toContain("filter");
  });

  test("shows both Resume and Pause for mixed multi-selection and omits single-only items", () => {
    const t1 = makeTorrent({ id: "1", name: "A", state: "seeding" });
    const t2 = makeTorrent({ id: "2", name: "B", state: "paused" });
    let announced: string[] = [];
    const entries = cleanEntries(buildTorrentMenuEntries([t1, t2], makeActions({ onAnnounce: (ids) => (announced = ids) })));
    const announce = entries.find((e) => e.kind === "action" && e.id === "announce");
    if (announce?.kind === "action") announce.onSelect();
    expect(announced).toEqual(["1"]);
    const ids = entries.map((e) => (e.kind === "separator" ? "---" : e.kind === "label" ? e.text : e.id));
    expect(ids).toContain("resume");
    expect(ids).toContain("pause");
    expect(ids).toContain("recheck");
    expect(ids).toContain("edit");
    expect(ids).toContain("label");
    expect(ids).toContain("queue");
    expect(ids).toContain("copy");
    expect(ids).toContain("remove");
    expect(ids).not.toContain("open-window");
    expect(ids).not.toContain("inspect");
    expect(ids).not.toContain("filter");
  });

  test("hides Queue submenu for seeding-only selections unless seeding queue limits are active, while keeping Force start", () => {
    const seedA = makeTorrent({ id: "1", name: "Seed A", state: "seeding" });
    const seedB = makeTorrent({ id: "2", name: "Seed B", state: "seeding" });
    const dl = makeTorrent({ id: "3", name: "DL", state: "downloading", progress: 0.4 });

    expect(shouldShowQueueActions([seedA], false)).toBe(false);
    expect(shouldShowQueueActions([seedA, seedB], false)).toBe(false);
    expect(shouldShowQueueActions([seedA], true)).toBe(true);
    expect(shouldShowQueueActions([seedA, dl], false)).toBe(true);
    expect(shouldShowQueueActions([], true)).toBe(false);

    const seedingUnlimited = buildTorrentMenuEntries([seedA, seedB], makeActions({ seedQueueLimited: false })).map((e) =>
      e.kind === "separator" ? "---" : e.kind === "label" ? e.text : e.id,
    );
    expect(seedingUnlimited).not.toContain("queue");
    expect(seedingUnlimited).toContain("force-start");

    const seedingLimited = buildTorrentMenuEntries([seedA], makeActions({ seedQueueLimited: true })).map((e) =>
      e.kind === "separator" ? "---" : e.kind === "label" ? e.text : e.id,
    );
    expect(seedingLimited).toContain("queue");
    expect(seedingLimited).toContain("force-start");

    const mixed = buildTorrentMenuEntries([seedA, dl], makeActions({ seedQueueLimited: false })).map((e) =>
      e.kind === "separator" ? "---" : e.kind === "label" ? e.text : e.id,
    );
    expect(mixed).toContain("queue");
    expect(mixed).toContain("force-start");
  });
});

test("the .torrent file can be saved once there is one", () => {
  const entry = (...sizes: number[]) => {
    const torrents = sizes.map((size, i) => makeTorrent({ id: String(i), name: "One", size }));
    const e = buildTorrentMenuEntries(torrents, makeActions()).find((x) => "id" in x && x.id === "export");
    return e?.kind === "action" ? { label: e.label, disabled: e.disabled, hint: e.hint } : null;
  };
  expect(entry(5)).toEqual({ label: "Save .torrent file…", disabled: false, hint: undefined });
  expect(entry(0)).toEqual({ label: "Save .torrent file…", disabled: true, hint: "No metadata yet" });
  expect(entry(5, 0, 7)).toEqual({ label: "Save .torrent files…", disabled: false, hint: "2 of 3 ready" });
});

test("a pack is offered for an episode, and for several torrents", () => {
  const has = (...names: string[]) => {
    const torrents = names.map((name, i) => makeTorrent({ id: String(i), name }));
    return (mayWrite: boolean) => buildTorrentMenuEntries(torrents, makeActions({ mayWrite })).some((e) => "id" in e && e.id === "make-pack");
  };
  expect(has("Show.S01E01.1080p")(true)).toBe(true);
  expect(has("ubuntu-26.04.iso")(true)).toBe(false);
  expect(has("One", "Two")(true)).toBe(true);
  expect(has("One", "Two")(false)).toBe(false);
});

describe("a download that isn't a torrent", () => {
  const file = (state: "downloading" | "complete") =>
    downloadRow({
      id: "00ff00ff00ff00ff", space: 1, kind: "link", name: "disc.iso", host: "files.example", state, problem: null, message: null, size: 10, done: 5, stepDone: null,
      downloadRate: 0, savePath: "/downloads", label: null, tags: [], queuePosition: 0, forced: false, rateLimit: 0, addedAt: 1, completedAt: null,
    });
  const ids = (torrents: TorrentSummary[]) =>
    cleanEntries(buildTorrentMenuEntries(torrents, makeActions())).flatMap((e) => ("id" in e ? [e.id] : []));

  test("offers what it can do, and nothing only torrents can", () => {
    const shown = ids([file("downloading")]);
    expect(shown).toContain("pause");
    expect(shown).toContain("remove");
    const torrentOnly = ids([makeTorrent({ id: "t", name: "T" })]).filter((id) => !shown.includes(id));
    expect(torrentOnly).toContain("recheck");
    expect(torrentOnly).toContain("open-window");
    expect(torrentOnly).toContain("edit");
  });

  test("a complete one is neither paused nor resumed", () => {
    const shown = ids([file("complete")]);
    expect(shown).not.toContain("pause");
    expect(shown).not.toContain("resume");
    expect(shown).toContain("remove");
  });

  test("with a torrent beside it, only what both can do is offered", () => {
    const shown = ids([file("downloading"), makeTorrent({ id: "t", name: "T" })]);
    expect(shown).toContain("pause");
    expect(shown).not.toContain("recheck");
  });
});
