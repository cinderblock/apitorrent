import { describe, expect, test } from "bun:test";

import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import {
  buildFileTree,
  commonDirectoryPrefix,
  defaultCollapsedFolders,
  flattenFileTree,
  joinNormalized,
  normalizePath,
  type TorrentFilesSource,
  type TreeFolderNode,
} from "./fileTree";

function makeFile(partial: Partial<TorrentFile> & { index: number; path: string; length: number }): TorrentFile {
  return {
    originalPath: null,
    priority: 4,
    progress: 1,
    placement: "save",
    reused: null,
    sequential: false,
    movedTo: null,
    unfinishedPath: null,
    moveError: null,
    skippedBy: null,
    ...partial,
  };
}

function makeSource(id: string, name: string, savePath: string, files: TorrentFile[]): TorrentFilesSource {
  const size = files.reduce((n, f) => n + f.length, 0);
  const summary: TorrentSummary = {
    id,
    space: 1,
    name,
    root: null,
    unfinishedDir: null,
    lowSpaceOn: null,
    reservation: null,
    allSkipped: false, certificateProblem: null, network: "internet",
    infoHashV1: null,
    infoHashV2: null,
    state: "seeding",
    progress: 1,
    size,
    piecesHave: 10,
    piecesTotal: 10,
    downloaded: size,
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
    savePath,
    private: false,
    error: null,
    queuePosition: 0,
    forced: false,
    group: null,
    supersededBy: null,
    supersededByUpdate: false,
    waitingIn: null,
    leftoverIn: null,
    trackers: [],
    trackerSeeds: null,
    trackerLeechers: null,
    downloadLimit: 0,
    uploadLimit: 0,
    seedingSecs: 0,
    libraryBytes: 0,
  };
  const detail: TorrentDetail = {
    summary,
    originalName: null, topFolderClash: null,
    files,
    trackers: [],
    webSeeds: [],
    comment: null,
    createdBy: null,
    creationDate: null,
    pieceLength: 16384,
    magnet: `magnet:?xt=urn:btih:${id}`,
    unwantedPolicy: "hold",
    limits: { downloadRate: 0, uploadRate: 0, maxConnections: null, uploadSlots: null },
    naming: "portable",
    peers: [],
    countriesFrom: null,
    trackerStatus: [],
    seedLimits: null,
    effectiveSeedLimits: { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" },
    seedingSecs: 0,
    idleSecs: 0,
    seedLimitReached: false,
    libraryBytes: 0,
    fileOrder: null,
    effectiveFileOrder: { by: "off" },
    moveCompleted: null,
    unpack: null,
    effectiveUnpack: { enabled: false, to: "" },
    archives: [],
    effectiveMoveCompleted: { enabled: false, to: "", when: "wholeTorrent", rules: [] },
    firstLast: false,
    superSeed: false, ssl: null,
  };
  return { summary, detail };
}

describe("path normalization helpers", () => {
  test("normalizes Unix, Windows, and UNC paths", () => {
    expect(normalizePath("/srv/media/")).toBe("/srv/media");
    expect(normalizePath("/")).toBe("/");
    expect(normalizePath("D:\\Downloads\\TV\\")).toBe("D:/Downloads/TV");
    expect(normalizePath("C:\\")).toBe("C:/");
    expect(normalizePath("\\\\nas\\share\\media\\")).toBe("//nas/share/media");
    expect(joinNormalized("/srv/media", "Show/ep1.mkv")).toBe("/srv/media/Show/ep1.mkv");
    expect(joinNormalized("C:/", "a.iso")).toBe("C:/a.iso");
  });

  test("computes common directory prefix across save paths", () => {
    expect(commonDirectoryPrefix(["/srv/media/movies", "/srv/media/tv"])).toBe("/srv/media");
    expect(commonDirectoryPrefix(["/srv/media", "/srv/media/movies"])).toBe("/srv/media");
    expect(commonDirectoryPrefix(["/mnt/a", "/srv/b"])).toBeNull();
    expect(commonDirectoryPrefix(["C:\\Downloads\\a", "D:\\Downloads\\a"])).toBeNull();
    expect(commonDirectoryPrefix(["D:\\Media\\TV", "D:\\Media\\Movies"])).toBe("D:/Media");
  });
});

describe("buildFileTree", () => {
  test("builds nested folders with natural sorting, rollups, and single-torrent rename targets", () => {
    const src = makeSource("t1", "Show", "/data/tv", [
      makeFile({ index: 0, path: "Show/Season 1/ep10.mkv", length: 200, progress: 0.5, priority: 4 }),
      makeFile({ index: 1, path: "Show/Season 1/ep2.mkv", length: 100, progress: 1, priority: 4 }),
      makeFile({ index: 2, path: "Show/Extras/readme.txt", length: 50, progress: 0, priority: 0 }),
    ]);

    const tree = buildFileTree([src]);
    expect(tree.sharedRoot).toBe("/data/tv");
    expect(tree.uniqueFileCount).toBe(3);
    expect(tree.sharedFileCount).toBe(0);
    expect(tree.roots).toHaveLength(1);

    const show = tree.roots[0] as TreeFolderNode;
    expect(show.kind).toBe("folder");
    expect(show.name).toBe("Show");
    expect(show.totalBytes).toBe(350);
    expect(show.fileCount).toBe(3);
    expect(show.progress).toBeCloseTo((200 * 0.5 + 100 * 1 + 0) / 350);
    expect(show.priority).toBeNull(); // mixed 4 and 0
    expect(show.renameTarget).toEqual({ torrentId: "t1", path: "Show" });

    // Folders sorted naturally: Extras before Season 1.
    expect(show.children.map((c) => c.name)).toEqual(["Extras", "Season 1"]);
    const s1 = show.children[1] as TreeFolderNode;
    expect(s1.priority).toBe(4);
    expect(s1.renameTarget).toEqual({ torrentId: "t1", path: "Show/Season 1" });
    // Natural sort: ep2.mkv before ep10.mkv.
    expect(s1.children.map((c) => c.name)).toEqual(["ep2.mkv", "ep10.mkv"]);
  });

  test("merges overlapping folders and shared disk files across multiple torrents without double counting bytes", () => {
    const a = makeSource("t1", "Show Pack A", "/data/tv", [
      makeFile({ index: 0, path: "Show/ep1.mkv", length: 1000, progress: 1, priority: 4 }),
      makeFile({ index: 1, path: "Show/ep2.mkv", length: 1000, progress: 0.5, priority: 7 }),
    ]);
    const b = makeSource("t2", "Show Pack B", "/data/tv", [
      makeFile({ index: 0, path: "Show/ep1.mkv", length: 1000, progress: 1, priority: 4 }),
      makeFile({ index: 1, path: "Show/ep3.mkv", length: 500, progress: 1, priority: 4 }),
    ]);

    const tree = buildFileTree([a, b]);
    expect(tree.sharedRoot).toBe("/data/tv");
    expect(tree.uniqueFileCount).toBe(3);
    expect(tree.sharedFileCount).toBe(1);
    expect(tree.entries).toHaveLength(4);

    const show = tree.roots[0] as TreeFolderNode;
    expect(show.fileCount).toBe(3);
    expect(show.totalBytes).toBe(2500); // 1000 + 1000 + 500, not 3500
    expect(show.torrentIds).toEqual(["t1", "t2"]);
    // Shared folder cannot be single-torrent renamed.
    expect(show.renameTarget).toBeNull();

    const ep1 = show.children[0]!;
    expect(ep1.kind).toBe("file");
    if (ep1.kind === "file") {
      expect(ep1.entries).toHaveLength(2);
      expect(ep1.priority).toBe(4);
    }
  });

  test("groups torrents spanning multiple save paths under common root or full save-root nodes", () => {
    const movies = makeSource("m1", "Movie", "/srv/media/movies", [
      makeFile({ index: 0, path: "Film.mkv", length: 500 }),
    ]);
    const tv = makeSource("tv1", "Show", "/srv/media/tv", [
      makeFile({ index: 0, path: "Show/ep1.mkv", length: 300 }),
    ]);

    const sharedPrefixTree = buildFileTree([movies, tv]);
    expect(sharedPrefixTree.sharedRoot).toBe("/srv/media");
    expect(sharedPrefixTree.roots.map((r) => r.name)).toEqual(["movies", "tv"]);
    expect((sharedPrefixTree.roots[0] as TreeFolderNode).isSaveRoot).toBe(true);
    expect((sharedPrefixTree.roots[0] as TreeFolderNode).renameTarget).toBeNull();

    const disjointA = makeSource("a", "A", "C:\\Downloads", [makeFile({ index: 0, path: "a.iso", length: 100 })]);
    const disjointB = makeSource("b", "B", "D:\\Archive", [makeFile({ index: 0, path: "b.iso", length: 200 })]);
    const disjointTree = buildFileTree([disjointA, disjointB]);
    expect(disjointTree.sharedRoot).toBeNull();
    expect(disjointTree.roots.map((r) => r.name)).toEqual(["C:/Downloads", "D:/Archive"]);
  });

  test("filters files with include and exclude terms and supports collapsing/flattening", () => {
    const src = makeSource("t1", "Movie", "/data", [
      makeFile({ index: 0, path: "Movie/film.mkv", length: 900 }),
      makeFile({ index: 1, path: "Movie/Sample/sample.mkv", length: 50 }),
      makeFile({ index: 2, path: "Movie/Subs/en.srt", length: 10 }),
    ]);

    const filtered = buildFileTree([src], "mkv -sample");
    expect(filtered.uniqueFileCount).toBe(1);
    expect(filtered.entries[0]!.file.path).toBe("Movie/film.mkv");

    const full = buildFileTree([src]);
    const collapsed = new Set([full.roots[0]!.id]);
    expect(flattenFileTree(full.roots, collapsed)).toHaveLength(1);
    expect(flattenFileTree(full.roots, collapsed, true).length).toBeGreaterThan(3);

    // Small tree expands everything by default.
    expect(defaultCollapsedFolders(full).size).toBe(0);
  });

  test("collapses deeper folders by default on large trees", () => {
    const files: TorrentFile[] = [];
    for (let i = 0; i < 60; i++) {
      files.push(makeFile({ index: i, path: `Pack/Sub${i % 5}/file${i}.bin`, length: 10 }));
    }
    const tree = buildFileTree([makeSource("big", "BigPack", "/data", files)]);
    const collapsed = defaultCollapsedFolders(tree);
    // Root `Pack` (depth 0) stays open, depth >= 1 subfolders start collapsed.
    expect(collapsed.has("dir:/data/Pack")).toBe(false);
    expect(collapsed.has("dir:/data/Pack/Sub0")).toBe(true);
  });
});
