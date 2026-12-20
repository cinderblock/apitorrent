import { describe, expect, test } from "bun:test";

import { canSeedFrom, draftProblem, NEW_TORRENT, parentFolder, PIECE_LENGTHS, toRequest } from "./createTorrentModel";

test("the folder something is in", () => {
  expect(parentFolder("/srv/media/film.mkv")).toBe("/srv/media");
  expect(parentFolder("/srv/media/pack/")).toBe("/srv/media");
  expect(parentFolder("/srv")).toBe("/");
  expect(parentFolder("D:\\media\\pack")).toBe("D:\\media");
  expect(parentFolder("D:\\pack")).toBe("D:\\");
  expect(parentFolder("pack")).toBe("");
  expect(parentFolder("")).toBe("");
});

test("seeding in place is for what is in the space's folders", () => {
  expect(canSeedFrom("/srv/tv/show", ["/srv/tv"])).toBe(true);
  expect(canSeedFrom("/srv/tv", ["/srv/tv"])).toBe(false);
  expect(canSeedFrom("/home/me/show", ["/srv/tv"])).toBe(false);
  // No folders: anywhere will do. Nothing typed yet: nothing to warn about.
  expect(canSeedFrom("/home/me/show", [])).toBe(true);
  expect(canSeedFrom("", ["/srv/tv"])).toBe(true);
});

test("piece sizes are what the server takes", () => {
  expect(PIECE_LENGTHS[0]).toBe(16 * 1024);
  expect(PIECE_LENGTHS.at(-1)).toBe(128 * 1024 * 1024);
});

describe("the form", () => {
  test("becomes a request", () => {
    const d = {
      ...NEW_TORRENT,
      path: " /srv/tv/show ",
      trackers: "udp://a.example:1\nhttps://b.example/announce\n\nudp://c.example:1\n",
      webSeeds: "\nhttps://files.example/\n",
      source: "  ",
      comment: " Hello ",
    };
    expect(draftProblem(d)).toBeNull();
    expect(toRequest(d, ["/srv/tv"])).toEqual({
      path: "/srv/tv/show",
      format: "hybrid",
      pieceLength: null,
      trackers: [["udp://a.example:1", "https://b.example/announce"], ["udp://c.example:1"]],
      webSeeds: ["https://files.example/"],
      private: false,
      source: null,
      comment: "Hello",
      seed: true,
    });
    expect(toRequest(d, ["/srv/films"]).seed).toBe(false);
  });

  test("says what's wrong", () => {
    expect(draftProblem(NEW_TORRENT)).toBeNull();
    expect(draftProblem({ ...NEW_TORRENT, private: true })).toContain("at least one");
    expect(draftProblem({ ...NEW_TORRENT, webSeeds: "ftp://files.example/" })).toContain("ftp://files.example/");
    expect(draftProblem({ ...NEW_TORRENT, trackers: "nonsense" })).toContain("nonsense");
  });
});
