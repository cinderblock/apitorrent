import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { SearchState } from "../api/generated/SearchState";
import { SearchResults } from "./TorrentSearch";
import { wantedResult } from "./addTorrentModel";

const source = (id: string) => ({ plugin: "torznab", id, name: `Source ${id}` });

const state: SearchState = {
  id: "s1",
  query: "linux",
  version: 3,
  done: false,
  sources: [
    { source: source("a"), status: "done", error: null, found: 2 },
    { source: source("b"), status: "failed", error: "it says the API key is wrong", found: 0 },
    { source: source("c"), status: "searching", error: null, found: 0 },
  ],
  results: [
    {
      id: "1",
      kind: "torrent",
      title: "Linux one",
      size: 1024,
      seeders: 3,
      leechers: 1,
      published: null,
      indexers: ["Source a"],
      details: "https://x.example/1",
      torrent: "abc",
    },
    {
      id: "2",
      kind: "torrent",
      title: "Linux two",
      size: null,
      seeders: 30,
      leechers: null,
      published: 0,
      indexers: ["Other", "Source a"],
      details: null,
      torrent: null,
    },
  ],
};
const render = (found: SearchState, picked: string[] = []) =>
  renderToStaticMarkup(<SearchResults found={found} picked={new Set(picked)} onPick={() => {}} onUnpick={() => {}} />);

test("results show while others are still asked, with what failed", () => {
  const html = render(state, ["s1/2"]);
  expect(html).toContain("2 results");
  expect(html).toContain("waiting for Source c");
  expect(html).toContain("<bdi>Source b</bdi>: it says the API key is wrong");
  expect(html.indexOf("Linux two")).toBeLessThan(html.indexOf("Linux one"));
  expect(html).toContain("Already in this space");
  expect(html).toContain("Other, Source a");
  expect(html).toContain('aria-sort="descending"');
  expect(html.match(/checked=""/g)).toHaveLength(1);
});

test("nothing found is said once everyone answered", () => {
  const done = { ...state, results: [], done: true, sources: [state.sources[0]!] };
  expect(render(done)).toContain("Nothing found for “linux”.");
  expect(render({ ...state, results: [] })).toContain("0 results");
});

test("a Usenet post is marked as one, and is asked for as one", () => {
  const usenet = { ...state.results[1]!, kind: "usenet" as const, seeders: null };
  expect(render(state)).not.toContain("Usenet");
  expect(render({ ...state, results: [usenet] })).toContain(">Usenet<");
  expect(wantedResult("s1", usenet)).toMatchObject({ key: "s1/2", kind: "result", usenet: true });
  expect(wantedResult("s1", state.results[0]!).usenet).toBe(false);
});
