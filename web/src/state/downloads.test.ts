import { describe, expect, test } from "bun:test";

import type { DownloadSummary } from "../api/generated/DownloadSummary";
import { stateLabel } from "../format";
import { downloadOf, downloadRow, isDownloadId, isPaused, isResumable, isRunning, serverId, withDownloads } from "./downloads";

const download = (over: Partial<DownloadSummary> = {}): DownloadSummary => ({
  id: "00ff00ff00ff00ff",
  space: 1,
  kind: "link",
  name: "disc.iso",
  host: "files.example",
  state: "downloading",
  problem: null,
  message: null,
  size: 1000,
  done: 250,
  stepDone: null,
  downloadRate: 10,
  savePath: "/downloads",
  label: null,
  tags: [],
  queuePosition: 2,
  forced: false,
  rateLimit: 0,
  addedAt: 1,
  completedAt: null,
  ...over,
});

describe("downloads as rows", () => {
  test("a row has its own id, and gives the server's back", () => {
    const row = downloadRow(download());
    expect(isDownloadId(row.id)).toBe(true);
    expect(serverId(row.id)).toBe("00ff00ff00ff00ff");
    expect(serverId("a".repeat(40))).toBe("a".repeat(40));
    expect(downloadOf(row)?.host).toBe("files.example");
    expect(row.progress).toBe(0.25);
  });

  test("a size that isn't known gives no progress, until it is complete", () => {
    expect(downloadRow(download({ size: null })).progress).toBe(0);
    expect(downloadRow(download({ size: null, state: "complete" })).progress).toBe(1);
  });

  test("a post that is checked or unpacked shows how far that is", () => {
    const row = downloadRow(download({ kind: "usenet", state: "unpacking", done: 990, stepDone: 0.4 }));
    expect(row.progress).toBe(0.4);
    expect(stateLabel(row)).toBe("Unpacking");
    expect([isPaused(row), isRunning(row), isResumable(row)]).toEqual([false, true, false]);
    expect(stateLabel(downloadRow(download({ kind: "usenet", state: "checking" })))).toBe("Checking");
  });

  test("what can be paused and resumed", () => {
    const can = (state: DownloadSummary["state"]) => {
      const row = downloadRow(download({ state }));
      return [isPaused(row), isRunning(row), isResumable(row)];
    };
    expect(can("downloading")).toEqual([false, true, false]);
    expect(can("retrying")).toEqual([false, true, false]);
    expect(can("queued")).toEqual([false, true, false]);
    expect(can("paused")).toEqual([true, false, true]);
    expect(can("complete")).toEqual([false, false, false]);
    expect(can("error")).toEqual([false, false, true]);
  });

  test("the list is the same one while there are no downloads", () => {
    const torrents = new Map();
    expect(withDownloads(torrents, [])).toBe(torrents);
    expect([...withDownloads(torrents, [download()]).keys()]).toEqual(["download/00ff00ff00ff00ff"]);
  });
});
