import { describe, expect, test } from "bun:test";

import type { SpaceView } from "../api/generated/SpaceView";
import type { TorrentPreview } from "../api/generated/TorrentPreview";
import {
  addTrackerToMatchRules,
  advancedFrom,
  advancedOptions,
  buildAddOptions,
  buildFolderPresets,
  combineSpaceSuggestions,
  countCustomizedAdvanced,
  DEFAULT_ADVANCED,
  extractLinks,
  fileChoice,
  formatMatchReason,
  isPathWithinRoots,
  isWebUrl,
  normalizeTrackerHost,
  parseMagnetQuick,
  parseRuleList,
  resolveEffectiveSavePath,
  selectedFilesSummary,
  urlName,
} from "./addTorrentModel";

function makeSpace(overrides: Partial<SpaceView> & Pick<SpaceView, "id" | "slug" | "name">): SpaceView {
  return {
    description: "",
    role: "admin",
    stats: { torrents: 0, downloading: 0, seeding: 0, errors: 0, downloadRate: 0, uploadRate: 0 },
    downloadDir: `/srv/torrents/${overrides.slug}`,
    storageRoots: [],
    folderRules: [],
    matchRules: { trackers: [], keywords: [], fileTypes: [], defaultLabel: null },
    icon: null,
    color: null,
    ...overrides,
  };
}

describe("addTorrentModel", () => {
  test("extracts and quick-parses magnet links", () => {
    const raw = `
      not a link
      magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu+26.04&xl=2048000&tr=https%3A%2F%2Ftorrent.ubuntu.com%3A443%2Fannounce&tr=udp%3A%2F%2Ftracker.example.org%3A6969
      magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu+26.04&xl=2048000&tr=https%3A%2F%2Ftorrent.ubuntu.com%3A443%2Fannounce&tr=udp%3A%2F%2Ftracker.example.org%3A6969
    `;
    const links = extractLinks(raw);
    expect(links).toHaveLength(1);
    const parsed = parseMagnetQuick(links[0]!);
    expect(parsed.name).toBe("Ubuntu 26.04");
    expect(parsed.totalSize).toBe(2048000);
    expect(parsed.trackers).toEqual(["torrent.ubuntu.com", "tracker.example.org"]);
  });

  test("finds URLs among the links, in order and once each", () => {
    const magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";
    const links = extractLinks(
      `https://a.example/x.torrent\n${magnet} HTTP://b.example/?id=1\nhttps://a.example/x.torrent ftp://c.example/y https:// http https://[bad`,
    );
    expect(links).toEqual(["https://a.example/x.torrent", magnet, "HTTP://b.example/?id=1"]);
    expect(links.map(isWebUrl)).toEqual([true, false, true]);
  });

  test("names a URL by its file, or its host", () => {
    expect(urlName("https://a.example/get/Ubuntu%2026.04.torrent?passkey=x")).toBe("Ubuntu 26.04.torrent");
    expect(urlName("https://a.example/?id=1")).toBe("a.example");
    expect(urlName("https://a.example/100%.torrent")).toBe("100%.torrent");
  });

  test("normalizes tracker hosts and rule lists", () => {
    expect(normalizeTrackerHost("https://Tracker.Example.ORG:443/announce?passkey=xyz")).toBe("tracker.example.org");
    expect(normalizeTrackerHost("*.movies.test:8080/ann")).toBe("movies.test");
    expect(normalizeTrackerHost("   ")).toBeNull();
    expect(parseRuleList("mkv, mp4\nflac,  iso")).toEqual(["mkv", "mp4", "flac", "iso"]);
  });

  test("combines space suggestions across multiple previews and filters to writable spaces", () => {
    const base: Omit<TorrentPreview, "suggestedSpace"> = {
      id: "abc",
      name: "Movie",
      totalSize: 100,
      fileCount: 1,
      files: [{ index: 0, path: "a.mkv", length: 100, skippedBy: null }],
      trackers: ["movies.example"],
      private: false,
    ssl: false,
      comment: null,
      hasMetadata: true,
      alreadyInSpaces: [], network: "internet",
      source: null,
    };
    const previews: TorrentPreview[] = [
      {
        ...base,
        suggestedSpace: {
          spaceId: 2,
          slug: "movies",
          name: "Movies",
          score: 100,
          reasons: [{ kind: "tracker", rule: "movies.example" }],
          defaultLabel: "film",
        },
      },
      {
        ...base,
        id: "def",
        suggestedSpace: {
          spaceId: 2,
          slug: "movies",
          name: "Movies",
          score: 40,
          reasons: [
            { kind: "tracker", rule: "movies.example" },
            { kind: "fileType", rule: "mkv" },
          ],
          defaultLabel: "film",
        },
      },
      {
        ...base,
        id: "ghi",
        suggestedSpace: {
          spaceId: 3,
          slug: "readonly",
          name: "Read Only",
          score: 500,
          reasons: [{ kind: "tracker", rule: "ro.example" }],
          defaultLabel: null,
        },
      },
    ];
    const combined = combineSpaceSuggestions(previews, new Set([1, 2]));
    expect(combined?.slug).toBe("movies");
    expect(combined?.score).toBe(140);
    expect(combined?.reasons).toEqual([
      { kind: "tracker", rule: "movies.example" },
      { kind: "fileType", rule: "mkv" },
    ]);
    expect(combined?.reasons.map(formatMatchReason)).toEqual(["tracker movies.example", ".mkv"]);
  });

  test("resolves effective save path from custom path, label folder rule, or space default", () => {
    const space = makeSpace({
      id: 2,
      slug: "movies",
      name: "Movies",
      downloadDir: "/srv/movies",
      folderRules: [
        { label: "4k", folder: "uhd" },
        { label: "remux", folder: "/mnt/big/remux" },
      ],
    });
    expect(resolveEffectiveSavePath(space, "", "")).toEqual({
      path: "/srv/movies",
      source: "spaceDefault",
    });
    expect(resolveEffectiveSavePath(space, "", "4k")).toEqual({
      path: "/srv/movies/uhd",
      source: "labelRule",
      ruleLabel: "4k",
    });
    expect(resolveEffectiveSavePath(space, "", "remux")).toEqual({
      path: "/mnt/big/remux",
      source: "labelRule",
      ruleLabel: "remux",
    });
    expect(resolveEffectiveSavePath(space, "/srv/movies/custom", "4k")).toEqual({
      path: "/srv/movies/custom",
      source: "custom",
    });
  });

  test("checks storage root boundaries safely on POSIX and Windows paths", () => {
    expect(isPathWithinRoots("/srv/tv/season1", ["/srv/tv"])).toBe(true);
    expect(isPathWithinRoots("/srv/tv", ["/srv/tv"])).toBe(true);
    expect(isPathWithinRoots("/srv/tvx/season1", ["/srv/tv"])).toBe(false);
    expect(isPathWithinRoots("D:\\Media\\Shows", ["d:\\media"])).toBe(true);
    expect(isPathWithinRoots("D:\\Media2\\Shows", ["D:\\Media"])).toBe(false);
    expect(isPathWithinRoots("/anywhere", [])).toBe(true);
  });

  test("builds deduplicated folder presets respecting storage roots", () => {
    const space = makeSpace({
      id: 2,
      slug: "tv",
      name: "TV",
      downloadDir: "/srv/tv",
      storageRoots: ["/srv/tv", "/mnt/tv2"],
      folderRules: [{ label: "anime", folder: "anime" }],
    });
    const presets = buildFolderPresets(space, [
      "/srv/tv",
      "/srv/tv/ongoing",
      "/outside/forbidden",
    ]);
    expect(presets.map((p) => p.path)).toEqual([
      "/srv/tv",
      "/mnt/tv2",
      "/srv/tv/anime",
      "/srv/tv/ongoing",
    ]);
    expect(presets[0]!.kind).toBe("default");
  });

  test("counts customized advanced options and builds AddTorrentRequest options", () => {
    expect(countCustomizedAdvanced(DEFAULT_ADVANCED)).toBe(0);
    expect(buildAddOptions({ savePath: "", paused: false, label: "" }, DEFAULT_ADVANCED, null)).toEqual({
      savePath: null,
      paused: false,
      label: null,
      filePriorities: null,
      unwantedPolicy: "hold",
    });

    const adv = {
      ...DEFAULT_ADVANCED,
      topFolder: "never" as const,
      fileOrder: "name" as const,
      sequential: true,
      firstLast: true,
      queueTop: true,
      downloadKib: "500",
      maxConnections: "50",
      seedMode: "custom" as const,
      seedLimits: { ratio: 2, seedMinutes: 60, idleMinutes: 0, action: "pause" as const },
      moveMode: "custom" as const,
      moveCompleted: { enabled: true, to: "/srv/done", when: "wholeTorrent" as const, rules: [] },
    };
    expect(countCustomizedAdvanced(adv)).toBe(9);
    // Saved and shown again, they are the same: `moveMode: "off"` too.
    for (const a of [DEFAULT_ADVANCED, adv, { ...DEFAULT_ADVANCED, moveMode: "off" as const, unpackMode: "off" as const }, { ...DEFAULT_ADVANCED, unpackMode: "custom" as const, unpack: { enabled: true, to: "/x" } }]) expect(advancedFrom(advancedOptions(a))).toEqual(a);
    const built = buildAddOptions({ savePath: " /srv/dl ", paused: true, label: " tv " }, adv, { filePriorities: [7, 0] });
    expect(built).toEqual({
      savePath: "/srv/dl",
      paused: true,
      label: "tv",
      filePriorities: [7, 0],
      topFolder: "never",
      unwantedPolicy: "hold",
      limits: { downloadRate: 500 * 1024, uploadRate: 0, maxConnections: 50, uploadSlots: null },
      seedLimits: { ratio: 2, seedMinutes: 60, idleMinutes: 0, action: "pause" },
      fileOrder: { by: "name" },
      sequential: true,
      firstLast: true,
      queueTop: true,
      moveCompleted: { enabled: true, to: "/srv/done", when: "wholeTorrent", rules: [] },
    });
  });

  test("builds filePriorities honoring pad-file indices and computes selected summary", () => {
    const preview: TorrentPreview = {
      id: "x",
      name: "Pack",
      totalSize: 300,
      fileCount: 3, // index 1 is a pad file
      files: [
        { index: 0, path: "a.mkv", length: 200, skippedBy: null },
        { index: 2, path: "b.nfo", length: 100, skippedBy: null },
      ],
      trackers: [],
      private: false,
    ssl: false,
      comment: null,
      hasMetadata: true,
      alreadyInSpaces: [], network: "internet",
      source: null,
      suggestedSpace: null,
    };
    expect(fileChoice(preview, new Map(), true)).toBeNull();
    const overrides = new Map<number, number>([
      [0, 7],
      [2, 0],
    ]);
    expect(fileChoice(preview, overrides, true)).toEqual({ filePriorities: [7, 4, 0], skipFiles: false });
    expect(selectedFilesSummary(preview, overrides, true)).toEqual({
      selectedCount: 1,
      totalCount: 2,
      selectedBytes: 200,
      totalBytes: 300,
      skippedByPattern: 0,
    });

    // The server's patterns skip the .nfo: it does that itself, and remembers why.
    const matched = { ...preview, files: preview.files.map((f) => ({ ...f, skippedBy: f.index === 2 ? "*.nfo" : null })) };
    expect(selectedFilesSummary(matched, new Map(), true)).toMatchObject({ selectedCount: 1, skippedByPattern: 1 });
    expect(fileChoice(matched, new Map(), true)).toBeNull();
    expect(fileChoice(matched, new Map([[0, 7]]), true)).toEqual({ filePriorities: [7, 4, 4], skipFiles: true });
    // Ticked again: every file is sent, so the patterns don't apply.
    expect(fileChoice(matched, new Map([[2, 4]]), true)).toEqual({ filePriorities: [4, 4, 4], skipFiles: false });
    // Left out this time.
    expect(selectedFilesSummary(matched, new Map(), false)).toMatchObject({ selectedCount: 2, skippedByPattern: 0 });
    expect(fileChoice(matched, new Map(), false)).toBeNull();
    const off = { ...DEFAULT_ADVANCED, skipFiles: false };
    expect(buildAddOptions({ savePath: "", paused: false, label: "" }, off, null).skipFiles).toBe(false);
  });

  test("appends remembered tracker rules without duplicates", () => {
    const rules = { trackers: ["existing.org"], keywords: [], fileTypes: [], defaultLabel: null };
    expect(addTrackerToMatchRules(rules, "https://existing.org/announce")).toBe(rules);
    expect(addTrackerToMatchRules(rules, "https://new.tracker.org/announce").trackers).toEqual([
      "existing.org",
      "new.tracker.org",
    ]);
  });
});
