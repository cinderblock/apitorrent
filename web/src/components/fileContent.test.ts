import { afterEach, describe, expect, test } from "bun:test";

import { ApiRequestError, archivePath, checkContent, fileContentPath } from "../api/client";
import { setTransport } from "../api/transport";
import { fileRanges, isFinished, mediaKind, playlist, probePlaces } from "./fileContent";
import { waitingFor } from "./PlayerDialog";

describe("what a file is", () => {
  test("media by its last extension, whatever the case", () => {
    expect(mediaKind("Show/ep1.MKV")).toBe("video");
    expect(mediaKind("a.html.mp4")).toBe("video");
    expect(mediaKind("Album/01.flac")).toBe("audio");
    for (const other of ["a.mp4.html", "folder.mp4/readme", "mp4", "a.svg", "a."]) expect(mediaKind(other)).toBeNull();
  });

  test("a skipped file isn't there to save, even with all of it kept", () => {
    expect(isFinished({ priority: 4, progress: 1 })).toBe(true);
    expect(isFinished({ priority: 4, progress: 0.99 })).toBe(false);
    expect(isFinished({ priority: 0, progress: 1 })).toBe(false);
  });
});

test("file numbers as ranges", () => {
  expect(fileRanges([])).toBe("");
  expect(fileRanges([3])).toBe("3");
  expect(fileRanges([12, 0, 2, 1, 2])).toBe("0-2,12");
  expect(fileRanges([1, 3, 4, 6])).toBe("1,3-4,6");
});

test("where to ask why playing stopped", () => {
  const MiB = 2 ** 20;
  expect(probePlaces(100 * MiB, 0)).toEqual([0, 100 * MiB - 1]);
  expect(probePlaces(100 * MiB, 0.5).slice(0, 3)).toEqual([50 * MiB, 51 * MiB, 52 * MiB]);
  expect(probePlaces(100 * MiB, 0.995)).toHaveLength(1);
  expect(probePlaces(10, 2)).toEqual([9]);
  expect(probePlaces(0, 0)).toEqual([0]);
});

test("a playlist has one entry, whatever the name", () => {
  const text = playlist("a\r\nhttp://evil.example/\n.mkv", "https://host/api/v1/links/x/a.mkv");
  expect(text.trimEnd().split("\n")).toEqual(["#EXTM3U", "#EXTINF:-1,a http://evil.example/ .mkv", "https://host/api/v1/links/x/a.mkv"]);
});

test("what a player waits for", () => {
  const t = { state: "downloading", downloadRate: 0, peers: 0 } as const;
  expect(waitingFor(t, false)).toContain("peer");
  expect(waitingFor({ ...t, peers: 1 }, false)).toContain("1 peer");
  expect(waitingFor({ ...t, state: "paused" }, false)).toContain("paused");
  expect(waitingFor({ ...t, state: "paused" }, true)).toBe("Loading…");
});

describe("asking first", () => {
  afterEach(() => setTransport({ fetch: (url, init) => fetch(url, init), openSocket: (url) => new WebSocket(url) }));

  test("asks for one byte, and tells why it can't be had", async () => {
    const asked: Array<[string, unknown]> = [];
    let answer = new Response("x", { status: 206 });
    setTransport({
      fetch: async (url, init) => {
        asked.push([url, (init.headers as Record<string, string>).range]);
        return answer;
      },
      openSocket: () => {
        throw new Error("no socket");
      },
    });
    await checkContent(fileContentPath("a/b", 3), 7);
    expect(asked).toEqual([["/api/v1/torrents/a%2Fb/files/3/content", "bytes=7-7"]]);

    answer = Response.json({ code: "file_no_peers", message: "no" }, { status: 503 });
    const refused = await checkContent(archivePath("t", "0-9,12")).catch((e: unknown) => e);
    expect(refused).toBeInstanceOf(ApiRequestError);
    expect((refused as ApiRequestError).code).toBe("file_no_peers");
    expect(asked[1]![0]).toBe("/api/v1/torrents/t/archive?files=0-9,12");
    expect(archivePath("t", null)).toBe("/api/v1/torrents/t/archive");
  });
});
