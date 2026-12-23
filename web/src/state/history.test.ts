import { describe, expect, test } from "bun:test";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import {
  clearSessionHistory,
  createHistory,
  recordConnections,
  recordRates,
  SESSION_CONN_CAP,
  sliceHistoryWindow,
} from "./history";

function torrent(id: string, downloadRate: number, uploadRate: number): TorrentSummary {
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
    downloadRate,
    uploadRate,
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
  };
}

describe("activity history", () => {
  test("tracks session totals and per-torrent series, pruning idle and removed entries", () => {
    const h = createHistory();
    const m = new Map([
      ["a", torrent("a", 1000, 200)],
      ["b", torrent("b", 0, 0)],
    ]);
    recordRates(h, m);
    expect(h.sessionDown).toEqual([1000]);
    expect(h.sessionUp).toEqual([200]);
    expect(h.perTorrent.get("a")).toEqual({ down: [0, 1000], up: [0, 200] });
    expect(h.perTorrent.has("b")).toBe(false);

    // Removing "a" prunes its history on the next tick.
    m.delete("a");
    recordRates(h, m);
    expect(h.perTorrent.has("a")).toBe(false);
    expect(h.sessionDown).toEqual([1000, 0]);
  });

  test("caps session connection history at SESSION_CONN_CAP samples", () => {
    const h = createHistory();
    const total = SESSION_CONN_CAP + 15;
    for (let i = 1; i <= total; i++) recordConnections(h, i);
    expect(h.connections.length).toBe(SESSION_CONN_CAP);
    expect(h.connections[0]).toBe(16);
    expect(h.connections[SESSION_CONN_CAP - 1]).toBe(total);
  });

  test("slices rolling history by time window and clears session series", () => {
    const h = createHistory();
    const m = new Map([["a", torrent("a", 1000, 200)]]);
    for (let i = 0; i < 100; i++) recordRates(h, m);
    for (let i = 0; i < 50; i++) recordConnections(h, i);

    expect(sliceHistoryWindow(h.sessionDown, 60, 2).length).toBe(30);
    expect(sliceHistoryWindow(h.sessionDown, 300, 2).length).toBe(100);
    expect(sliceHistoryWindow(h.connections, 60, 3).length).toBe(20);

    clearSessionHistory(h);
    expect(h.sessionDown).toEqual([]);
    expect(h.sessionUp).toEqual([]);
    expect(h.connections).toEqual([]);
    expect(h.perTorrent.has("a")).toBe(true);
  });
});
