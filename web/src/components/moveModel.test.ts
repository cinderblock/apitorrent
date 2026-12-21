import { describe, expect, test } from "bun:test";

import type { Move } from "../api/generated/Move";
import type { MoveTorrent } from "../api/generated/MoveTorrent";
import type { StorageVolume } from "../api/generated/StorageVolume";
import { countLines, hasMore, leftText, machineName, moveCounts, volumeOf, whereIs } from "./moveModel";

const torrent = (state: MoveTorrent["state"], more: Partial<MoveTorrent> = {}): MoveTorrent => ({
  id: "a",
  name: "A",
  size: 10,
  state,
  ran: null,
  stoppedThere: false,
  reason: null,
  ...more,
});

const move = (torrents: MoveTorrent[]): Move => ({
  id: 1,
  space: 1,
  machine: { host: "old-box", port: 22, username: "me" },
  client: "qbittorrent",
  configDir: "/c",
  fingerprint: "SHA256:x",
  destination: "/d",
  startedAt: 0,
  job: null,
  torrents,
});

const some = move([
  torrent("here", { ran: true }),
  torrent("here", { ran: true }),
  torrent("here", { ran: false }),
  torrent("switching"),
  torrent("waiting"),
  torrent("failed", { reason: "damaged" }),
]);

describe("a move from another machine", () => {
  test("counts what runs here apart from what stays stopped", () => {
    expect(moveCounts(some.torrents)).toEqual({ running: 2, stopped: 1, switching: 1, waiting: 1, failed: 1 });
    expect(countLines(some)).toEqual(["2 moved, and run here", "1 moved, stopped as it was there", "1 switching", "1 still on old-box", "1 couldn't be moved"]);
  });

  test("says what stopping it leaves", () => {
    expect(leftText(some)).toBe("3 torrents are here. 3 are still on old-box.");
  });

  test("has more to do only while some wait", () => {
    expect(hasMore(some)).toBe(true);
    expect(hasMore(move([torrent("here"), torrent("failed")]))).toBe(false);
  });

  test("says where each torrent is", () => {
    expect(whereIs(torrent("waiting"), "old-box", false)).toBe("On old-box, as it was");
    expect(whereIs(torrent("failed", { stoppedThere: true }), "old-box", false)).toContain("stopped on old-box");
  });

  test("names the machine as ssh does", () => {
    expect(machineName({ host: "old-box", port: 22, username: "me" })).toBe("me@old-box");
    expect(machineName({ host: "old-box", port: 2222, username: "me" })).toBe("me@old-box:2222");
  });
});

test("a folder is on the deepest disk above it", () => {
  const at = (mountPoint: string, error: string | null = null) => ({ mountPoint, error }) as StorageVolume;
  const disks = [at("/"), at("/mnt/media"), at("/mnt/gone", "offline")];
  expect(volumeOf("/mnt/media/tv", disks)?.mountPoint).toBe("/mnt/media");
  expect(volumeOf("/mnt/media2", disks)?.mountPoint).toBe("/");
  expect(volumeOf("/mnt/gone/x", disks)?.mountPoint).toBe("/");
  expect(volumeOf("D:\\torrents", [at("D:\\")])?.mountPoint).toBe("D:\\");
  expect(volumeOf("E:\\torrents", [at("D:\\")])).toBeNull();
});
