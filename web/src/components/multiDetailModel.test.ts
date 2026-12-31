import { describe, expect, test } from "bun:test";

import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentSettings } from "../api/generated/TorrentSettings";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import {
  aggregatePeers,
  aggregateTrackers,
  buildSelectionOverview,
  summarizeBuckets,
  summarizeSetMembers,
  torrentStatusInfo,
} from "./multiDetailModel";

function summary(id: string, overrides: Partial<TorrentSummary> = {}): TorrentSummary {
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
    size: 1000,
    piecesHave: 10,
    piecesTotal: 10,
    downloaded: 1000,
    uploaded: 2000,
    downloadRate: 0,
    uploadRate: 0,
    peers: 2,
    seeds: 1,
    addedAt: 1_700_000_000_000,
    completedAt: null,
    importedAt: null,
    label: "linux",
    tags: [],
    savePath: "/data",
    private: false,
    error: null,
    queuePosition: 0,
    forced: false,
    group: null,
    supersededBy: null,
    supersededByUpdate: false,
    waitingIn: null,
    leftoverIn: null,
    trackers: ["tracker.example"],
    trackerSeeds: null,
    trackerLeechers: null,
    downloadLimit: 0,
    uploadLimit: 0,
    seedingSecs: 0,
    libraryBytes: 0,
    ...overrides,
  };
}

function detail(s: TorrentSummary, overrides: Partial<TorrentDetail> = {}): TorrentDetail {
  return {
    summary: s,
    originalName: null, topFolderClash: null,
    files: [],
    trackers: [],
    webSeeds: [],
    comment: null,
    createdBy: null,
    creationDate: null,
    pieceLength: 16384,
    magnet: `magnet:?xt=urn:btih:${s.id}`,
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

describe("multiDetailModel", () => {
  test("torrentStatusInfo handles error, waitingIn, lowSpaceOn, and forced states", () => {
    expect(torrentStatusInfo(summary("1", { error: "disk full" })).tone).toBe("err");
    expect(torrentStatusInfo(summary("2", { lowSpaceOn: "/srv/data" })).label).toContain("/srv/data");
    expect(torrentStatusInfo(summary("2", { lowSpaceOn: "/srv/data" })).tone).toBe("warn");
    expect(torrentStatusInfo(summary("2", { reservation: "reserving" })).label).toBe("Reserving disk space");
    expect(
      torrentStatusInfo(summary("3", { waitingIn: { client: "deluge", configDir: "/cfg" } })).tone,
    ).toBe("warn");
    expect(torrentStatusInfo(summary("4", { state: "downloading", forced: true })).label).toContain("forced");
  });

  test("summarizeBuckets distinguishes shared values from frequency-sorted differences", () => {
    const same = summarizeBuckets(
      [summary("a", { label: "tv" }), summary("b", { label: "tv" })],
      (t) => t.id,
      (t) => ({ key: t.label ?? "", label: t.label ?? "None", value: t.label }),
    );
    expect(same.kind).toBe("same");

    const mixed = summarizeBuckets(
      [
        summary("a", { label: "tv" }),
        summary("b", { label: "movies" }),
        summary("c", { label: "movies" }),
      ],
      (t) => t.id,
      (t) => ({ key: t.label ?? "", label: t.label ?? "None", value: t.label }),
    );
    expect(mixed.kind).toBe("mixed");
    if (mixed.kind === "mixed") {
      expect(mixed.buckets[0]).toMatchObject({ label: "movies", count: 2, ids: ["b", "c"] });
      expect(mixed.buckets[1]).toMatchObject({ label: "tv", count: 1, ids: ["a"] });
    }
  });

  test("summarizeSetMembers counts tag membership and marks common members", () => {
    const members = summarizeSetMembers(
      [
        summary("a", { tags: ["hd", "2026"] }),
        summary("b", { tags: ["hd"] }),
      ],
      (t) => t.id,
      (t) => t.tags,
    );
    expect(members).toEqual([
      { key: "hd", label: "hd", ids: ["a", "b"], count: 2, all: true },
      { key: "2026", label: "2026", ids: ["a"], count: 1, all: false },
    ]);
  });

  test("buildSelectionOverview computes weighted progress, totals, and issue counts", () => {
    const overview = buildSelectionOverview([
      summary("a", { size: 1000, progress: 1, downloadRate: 100, uploadRate: 50, error: "bad" }),
      summary("b", { size: 3000, progress: 0.5, downloadRate: 200, uploadRate: 0, lowSpaceOn: "/data" }),
    ]);
    expect(overview.totalSize).toBe(4000);
    expect(overview.weightedProgress).toBeCloseTo((1000 + 1500) / 4000);
    expect(overview.totalDownRate).toBe(300);
    expect(overview.totalUpRate).toBe(50);
    expect(overview.errorCount).toBe(1);
    expect(overview.lowSpaceCount).toBe(1);
  });

  test("aggregateTrackers merges settings and live tracker statuses across torrents", () => {
    const t1 = summary("1");
    const t2 = summary("2");
    const settings = new Map<string, TorrentSettings>([
      [
        "1",
        {
          id: "1",
          label: null,
          tags: [],
          savePath: "/data",
          limits: { downloadRate: 0, uploadRate: 0, maxConnections: null, uploadSlots: null },
          seedLimits: null,
          trackers: [["https://alpha.example/ann"], ["udp://beta.example:6969"]],
          unwantedPolicy: "hold",
          effectiveMoveCompleted: { enabled: false, to: "", when: "eachFile", rules: [] },
        },
      ],
      [
        "2",
        {
          id: "2",
          label: null,
          tags: [],
          savePath: "/data",
          limits: { downloadRate: 0, uploadRate: 0, maxConnections: null, uploadSlots: null },
          seedLimits: null,
          trackers: [["https://alpha.example/ann"]],
          unwantedPolicy: "hold",
          effectiveMoveCompleted: { enabled: false, to: "", when: "eachFile", rules: [] },
        },
      ],
    ]);
    const details = new Map<string, TorrentDetail>([
      [
        "1",
        detail(t1, {
          trackers: [["https://alpha.example/ann"], ["udp://beta.example:6969"]],
          trackerStatus: [
            {
              url: "https://alpha.example/ann",
              tier: 0,
              peers: 5,
              seeders: 10,
              leechers: 2,
              error: null,
              warning: null,
              notes: [],
              nextAnnounceAt: null,
              unused: false,
            },
            {
              url: "udp://beta.example:6969",
              tier: 1,
              peers: null,
              seeders: null,
              leechers: null,
              error: "timeout",
              warning: null,
              notes: [],
              nextAnnounceAt: null,
              unused: false,
            },
          ],
        }),
      ],
    ]);

    const rows = aggregateTrackers([t1, t2], settings, details);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toMatchObject({
      url: "https://alpha.example/ann",
      count: 2,
      workingCount: 1,
      errorCount: 0,
      maxSeeders: 10,
    });
    expect(rows[1]).toMatchObject({
      url: "udp://beta.example:6969",
      count: 1,
      errorCount: 1,
      errors: ["timeout"],
    });
  });

  test("aggregatePeers deduplicates peers across torrents and sums rates", () => {
    const d1 = detail(summary("1", { name: "Alpha" }), {
      peers: [
        { address: "1.2.3.4:51413", client: "Transmission", progress: 1, downloadRate: 100, uploadRate: 200, downloaded: 0, uploaded: 0, flags: "OI", country: null },
      ],
    });
    const d2 = detail(summary("2", { name: "Beta" }), {
      peers: [
        { address: "1.2.3.4:51413", client: "", progress: 0.5, downloadRate: 50, uploadRate: 300, downloaded: 0, uploaded: 0, flags: "UE", country: null },
        { address: "5.6.7.8:6881", client: "qBittorrent", progress: 0.2, downloadRate: 0, uploadRate: 10, downloaded: 0, uploaded: 0, flags: "O", country: null },
      ],
    });

    const peers = aggregatePeers([d1, d2]);
    expect(peers).toHaveLength(2);
    expect(peers[0]).toMatchObject({
      address: "1.2.3.4:51413",
      ip: "1.2.3.4",
      client: "Transmission",
      torrentIds: ["1", "2"],
      torrentNames: ["Alpha", "Beta"],
      downloadRate: 150,
      uploadRate: 500,
    });
    expect(peers[0]!.progress).toBeCloseTo(0.75);
    expect(peers[0]!.flags).toContain("E");
  });
});
