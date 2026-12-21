import { describe, expect, test } from "bun:test";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { createHistory, recordConnections, recordRates } from "./history";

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
    leftoverIn: null, root: null, unfinishedDir: null, lowSpaceOn: null, allSkipped: false,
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

  test("caps session connection history at 60 samples", () => {
    const h = createHistory();
    for (let i = 1; i <= 70; i++) recordConnections(h, i);
    expect(h.connections.length).toBe(60);
    expect(h.connections[0]).toBe(11);
    expect(h.connections[59]).toBe(70);
  });
});
