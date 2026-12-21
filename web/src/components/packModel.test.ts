import { describe, expect, test } from "bun:test";

import type { PackPreview } from "../api/generated/PackPreview";
import type { PackTorrent } from "../api/generated/PackTorrent";
import {
  chooseOrigin,
  episodeLabel,
  looksLikeEpisode,
  missingEpisodes,
  newPackDraft,
  originLabel,
  packProblem,
  togglePicked,
  toPackRequest,
} from "./packModel";

function episode(e: number | number[], over: Partial<PackTorrent> = {}): PackTorrent {
  const episodes = Array.isArray(e) ? e : [e];
  return { id: `e${episodes[0]}`, name: `Show ${episodes[0]}`, season: 1, episodes, size: 10, extras: 0, complete: true, picked: true, ...over };
}

const here = { trackers: [["https://a.example/announce"]], private: true, source: "A", torrents: 2 };
const there = { trackers: [], private: false, source: null, torrents: 1 };

function preview(over: Partial<PackPreview> = {}): PackPreview {
  return { name: "Show.S01", savePath: "/srv/tv", format: "v1", torrents: [episode(1), episode(2)], origins: [here], ...over };
}

test("names that say they are an episode", () => {
  for (const n of ["Show.S01E05.1080p", "show s1 e5", "Show 1x05", "[Grp] Show - 05 [1080p].mkv", "[Grp] Show - 05v2.mkv"]) {
    expect([n, looksLikeEpisode(n)]).toEqual([n, true]);
  }
  for (const n of ["Show.S01.1080p", "Film 1920x1080", "ubuntu-26.04", "Film - 2", ""]) {
    expect([n, looksLikeEpisode(n)]).toEqual([n, false]);
  }
});

test("episodes are labelled", () => {
  expect(episodeLabel(episode(5))).toBe("S01E05");
  expect(episodeLabel(episode([5, 6]))).toBe("S01E05–E06");
  expect(episodeLabel(episode(5, { season: null }))).toBe("05");
  expect(episodeLabel(episode([], { season: null }))).toBe("");
});

describe("missing episodes", () => {
  test("are those before the last", () => {
    expect(missingEpisodes([episode(1), episode([2, 3]), episode(4)])).toBeNull();
    expect(missingEpisodes([episode(2), episode(4), episode(8)])).toBe("S01: E01, E03, E05–E07");
    expect(missingEpisodes([episode(1), episode(3), episode(2, { season: 2 })])).toBe("S01: E02; S02: E01");
  });
  test("aren't guessed before the first where seasons don't start over", () => {
    expect(missingEpisodes([episode(105, { season: null }), episode(107, { season: null })])).toBe("106");
  });
  test("mean nothing among other torrents", () => {
    expect(missingEpisodes([episode(1), episode([]), episode(3)])).toBeNull();
    expect(missingEpisodes([])).toBeNull();
  });
});

test("the form is filled in where the torrents agree", () => {
  const p = preview({ torrents: [episode(1), episode(2), episode(3, { picked: false, complete: false })] });
  const d = newPackDraft(p);
  expect(packProblem(d, ["/srv"])).toBeNull();
  expect(toPackRequest(p, d, false)).toEqual({
    torrents: ["e1", "e2"],
    name: "Show.S01",
    savePath: "/srv/tv",
    format: "v1",
    pieceLength: null,
    trackers: [["https://a.example/announce"]],
    webSeeds: [],
    private: true,
    source: "A",
    comment: null,
    extras: false,
    copy: false,
    seed: true,
  });
});

test("it asks where they don't", () => {
  const p = preview({ origins: [here, there] });
  const d = newPackDraft(p);
  expect(d.options.trackers).toBe("");
  expect(packProblem(d, [])).toContain("Choose");
  const chosen = chooseOrigin(d, p, 0);
  expect(packProblem(chosen, [])).toBeNull();
  expect(chosen.options).toMatchObject({ private: true, source: "A", trackers: "https://a.example/announce" });
  // Nothing of the first is left.
  expect(chooseOrigin(chosen, p, 1).options).toMatchObject({ private: false, source: "", trackers: "" });
  expect(originLabel(here)).toBe("a.example · private · source A");
  expect(originLabel(there)).toBe("No tracker");
});

test("says what's wrong", () => {
  const d = newPackDraft(preview());
  expect(packProblem(togglePicked(d, "e1"), [])).toContain("at least two");
  expect(packProblem(togglePicked(togglePicked(d, "e1"), "e1"), [])).toBeNull();
  expect(packProblem({ ...d, name: " " }, [])).toContain("name");
  expect(packProblem({ ...d, savePath: "" }, [])).toContain("folder");
  expect(packProblem(d, ["/srv/films"])).toContain("/srv/films");
});
