import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { TorrentSettings } from "../api/generated/TorrentSettings";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { FilesTreeTab } from "./FilesTreeTab";
import { MultiGeneralTab, MultiPeersTab, MultiTrackersTab } from "./MultiDetailPane";

const noop = () => {};

function makeSummary(id: string, overrides: Partial<TorrentSummary> = {}): TorrentSummary {
  return {
    id,
    space: 1,
    name: `Torrent ${id}`,
    root: null,
    unfinishedDir: null,
    lowSpaceOn: null,
    reservation: null,
    allSkipped: false, certificateProblem: null, network: "internet",
    infoHashV1: null,
    infoHashV2: null,
    state: "seeding",
    progress: 1,
    size: 1024 * 1024,
    piecesHave: 10,
    piecesTotal: 10,
    downloaded: 1024 * 1024,
    uploaded: 2048 * 1024,
    downloadRate: 0,
    uploadRate: 0,
    peers: 1,
    seeds: 1,
    addedAt: Date.UTC(2026, 0, 10, 12, 0),
    completedAt: null,
    importedAt: null,
    label: "tv",
    tags: ["hd"],
    savePath: "/data/tv",
    private: true,
    error: null,
    queuePosition: 0,
    forced: false,
    group: "media",
    supersededBy: null,
    supersededByUpdate: false,
    waitingIn: null,
    leftoverIn: null,
    trackers: ["alpha.example"],
    trackerSeeds: null,
    trackerLeechers: null,
    downloadLimit: 0,
    uploadLimit: 0,
    seedingSecs: 0,
    libraryBytes: 0,
    ...overrides,
  };
}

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

function makeDetail(summary: TorrentSummary, overrides: Partial<TorrentDetail> = {}): TorrentDetail {
  return {
    summary,
    originalName: null, topFolderClash: null,
    files: [],
    trackers: [],
    webSeeds: [],
    comment: null,
    createdBy: null,
    creationDate: null,
    pieceLength: 16384,
    magnet: `magnet:?xt=urn:btih:${summary.id}`,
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
    ...overrides,
  };
}

function makeSettings(id: string, overrides: Partial<TorrentSettings> = {}): TorrentSettings {
  return {
    id,
    label: "tv",
    tags: ["hd"],
    savePath: "/data/tv",
    limits: { downloadRate: 0, uploadRate: 0, maxConnections: null, uploadSlots: null },
    seedLimits: null,
    trackers: [["https://alpha.example/announce"]],
    unwantedPolicy: "hold",
    effectiveMoveCompleted: { enabled: false, to: "", when: "eachFile", rules: [] },
    ...overrides,
  };
}

describe("FilesTreeTab", () => {
  test("renders folder rows with rename button, rollups, originalPath, and unfinished chip", () => {
    const s = makeSummary("t1", { name: "Show" });
    const d = makeDetail(s, {
      files: [
        makeFile({
          index: 0,
          path: "Show/Season 1/ep1.mkv",
          originalPath: "Show/S01/ep1.mkv",
          unfinishedPath: "/tmp/incomplete/ep1.mkv.!ut",
          length: 2048,
          progress: 0.5,
        }),
        makeFile({ index: 1, path: "Show/Season 1/ep2.mkv", length: 1024, progress: 1 }),
      ],
    });

    const treeHtml = renderToStaticMarkup(<FilesTreeTab sources={[{ summary: s, detail: d }]} refetch={noop} readOnly={false} initialViewMode="tree" />);
    expect(treeHtml).toContain("tree-folder-row");
    expect(treeHtml).toContain("Season 1");
    expect(treeHtml).toContain("2 files");
    expect(treeHtml).toContain("Rename folder Show/Season 1");
    expect(treeHtml).toContain("Originally Show/S01/ep1.mkv");
    expect(treeHtml).toContain("Unfinished");
    expect(treeHtml).toContain("Tree");
    expect(treeHtml).toContain("Flat");

    const flatHtml = renderToStaticMarkup(<FilesTreeTab sources={[{ summary: s, detail: d }]} refetch={noop} readOnly={false} initialViewMode="flat" />);
    expect(flatHtml).not.toContain("tree-folder-row");
    expect(flatHtml).toContain("Show/Season 1/ep1.mkv");
  });

  test("renders combined multi-torrent folder tree and marks shared files", () => {
    const s1 = makeSummary("t1", { name: "Pack A", savePath: "/data/tv" });
    const s2 = makeSummary("t2", { name: "Pack B", savePath: "/data/tv" });
    const d1 = makeDetail(s1, {
      files: [
        makeFile({ index: 0, path: "Show/ep1.mkv", length: 1000 }),
        makeFile({ index: 1, path: "Show/ep2.mkv", length: 1000 }),
      ],
    });
    const d2 = makeDetail(s2, {
      files: [
        makeFile({ index: 0, path: "Show/ep1.mkv", length: 1000 }),
        makeFile({ index: 1, path: "Show/ep3.mkv", length: 1000 }),
      ],
    });

    const html = renderToStaticMarkup(
      <FilesTreeTab
        sources={[
          { summary: s1, detail: d1 },
          { summary: s2, detail: d2 },
        ]}
        refetch={noop}
        readOnly={false}
        initialViewMode="tree"
      />,
    );
    expect(html).toContain("Root:");
    expect(html).toContain("/data/tv");
    expect(html).toContain("1 file shared across selected torrents");
    expect(html).toContain("2 torrents");
    expect(html).toContain("Pack A");
    expect(html).toContain("Pack B");
  });

  test("uses Keep/Skip instead of Low/Normal/High for completed files and folders, while keeping priorities for incomplete files", () => {
    const seeding = makeSummary("t1", { name: "Done", state: "seeding", progress: 1 });
    const doneDetail = makeDetail(seeding, {
      files: [
        makeFile({ index: 0, path: "Album/track1.flac", length: 1000, progress: 1, priority: 4 }),
        makeFile({ index: 1, path: "Album/track2.flac", length: 1000, progress: 1, priority: 0 }),
      ],
    });
    const doneHtml = renderToStaticMarkup(
      <FilesTreeTab sources={[{ summary: seeding, detail: doneDetail }]} refetch={noop} readOnly={false} initialViewMode="tree" />,
    );
    expect(doneHtml).toContain("Keep all");
    expect(doneHtml).toContain("Skip all");
    expect(doneHtml).not.toContain("All high");
    expect(doneHtml).toContain('aria-label="Keep or skip track1.flac"');
    expect(doneHtml).not.toContain(">High</option>");
    expect(doneHtml).not.toContain(">Low</option>");

    const downloading = makeSummary("t2", { name: "Partial", state: "downloading", progress: 0.5 });
    const partialDetail = makeDetail(downloading, {
      files: [
        makeFile({ index: 0, path: "Pack/part1.bin", length: 1000, progress: 0.3, priority: 4 }),
        makeFile({ index: 1, path: "Pack/part2.bin", length: 1000, progress: 1, priority: 4 }),
      ],
    });
    const partialHtml = renderToStaticMarkup(
      <FilesTreeTab sources={[{ summary: downloading, detail: partialDetail }]} refetch={noop} readOnly={false} initialViewMode="tree" />,
    );
    expect(partialHtml).toContain("All high");
    expect(partialHtml).toContain("Priority of part1.bin");
    expect(partialHtml).toContain("Keep or skip part2.bin");
    expect(partialHtml).toContain(">High</option>");
    expect(partialHtml).toContain(">Keep</button>");
  });
});

describe("MultiGeneralTab", () => {
  test("renders shared values, mixed frequency chips, lowSpaceOn status, and inline edit controls", () => {
    const t1 = makeSummary("1", { label: "tv", savePath: "/data/tv", state: "seeding" });
    const t2 = makeSummary("2", { label: "movies", savePath: "/data/movies", lowSpaceOn: "/data/movies" });
    const settings = [
      makeSettings("1", { label: "tv", savePath: "/data/tv", unwantedPolicy: "hold" }),
      makeSettings("2", { label: "movies", savePath: "/data/movies", unwantedPolicy: "delete" }),
    ];

    const html = renderToStaticMarkup(
      <MultiGeneralTab
        torrents={[t1, t2]}
        settings={settings}
        labels={["tv", "movies"]}
        readOnly={false}
        onSelectSubset={noop}
        onEditAll={noop}
      />,
    );
    expect(html).toContain("2 torrents");
    expect(html).toContain("1 low space");
    expect(html).toContain("Mixed (2)");
    expect(html).toContain("/data/tv");
    expect(html).toContain("/data/movies");
    expect(html).toContain("Keep as is (Mixed)");
    expect(html).toContain("Edit all…");
    expect(html).toContain("Compare");
  });

  test("renders side-by-side Compare table and filters to Differences only", () => {
    const t1 = makeSummary("1", { name: "Alpha.mkv", label: "tv", savePath: "/data" });
    const t2 = makeSummary("2", { name: "Beta.mkv", label: "movies", savePath: "/data" });

    const compareHtml = renderToStaticMarkup(
      <MultiGeneralTab
        torrents={[t1, t2]}
        settings={[makeSettings("1", { label: "tv", savePath: "/data" }), makeSettings("2", { label: "movies", savePath: "/data" })]}
        labels={[]}
        readOnly={true}
        initialMode="compare"
        initialDiffOnly={true}
      />,
    );
    expect(compareHtml).toContain("compare-table");
    expect(compareHtml).toContain("Alpha.mkv");
    expect(compareHtml).toContain("Beta.mkv");
    // Label differs -> shown; Save path matches -> hidden under Differences only.
    expect(compareHtml).toContain("Label");
    expect(compareHtml).not.toContain("Save path");
  });

  test("disables Compare mode when more than 8 torrents are selected", () => {
    const many = Array.from({ length: 10 }, (_, i) => makeSummary(`t${i}`));
    const html = renderToStaticMarkup(
      <MultiGeneralTab torrents={many} settings={null} labels={[]} readOnly={true} initialMode="compare" />,
    );
    expect(html).toContain("multi-table");
    expect(html).not.toContain("compare-table");
    expect(html).toContain("10 torrents selected");
  });
});

describe("MultiTrackersTab & MultiPeersTab", () => {
  test("renders aggregated trackers with torrent counts and status cap buttons", () => {
    const t1 = makeSummary("1");
    const t2 = makeSummary("2");
    const settingsById = new Map<string, TorrentSettings>([
      ["1", makeSettings("1", { trackers: [["https://alpha.example/ann"], ["udp://beta.example:6969"]] })],
      ["2", makeSettings("2", { trackers: [["https://alpha.example/ann"]] })],
    ]);

    const html = renderToStaticMarkup(
      <MultiTrackersTab
        torrents={[t1, t2]}
        settingsById={settingsById}
        detailsById={new Map()}
        readOnly={false}
        statusCapNeeded={true}
        loadingDetails={false}
        loadedDetailsCount={0}
        targetDetailsTotal={0}
        onLoadCap={noop}
        onLoadAll={noop}
        onEditAll={noop}
      />,
    );
    expect(html).toContain("alpha.example");
    expect(html).toContain("beta.example");
    expect(html).toContain("all 2");
    expect(html).toContain("1 of 2");
    expect(html).toContain("Load status (first 25)");
    expect(html).toContain("Load all 2");
  });

  test("renders deduplicated peers across selected torrents", () => {
    const d1 = makeDetail(makeSummary("1", { name: "Alpha" }), {
      peers: [{ address: "10.0.0.1:51413", client: "Transmission", progress: 1, downloadRate: 1024, uploadRate: 0, downloaded: 0, uploaded: 0, flags: "O", country: null }],
    });
    const d2 = makeDetail(makeSummary("2", { name: "Beta" }), {
      peers: [{ address: "10.0.0.1:51413", client: "Transmission", progress: 1, downloadRate: 1024, uploadRate: 0, downloaded: 0, uploaded: 0, flags: "O", country: null }],
    });

    const html = renderToStaticMarkup(<MultiPeersTab details={[d1, d2]} readOnly={false} refetch={noop} />);
    expect(html).toContain("1 unique peer");
    expect(html).toContain("10.0.0.1:51413");
    expect(html).toContain("2 torrents");
    expect(html).toContain("2.00 KiB/s");
  });
});
