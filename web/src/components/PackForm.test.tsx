import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { PackPreview } from "../api/generated/PackPreview";
import type { PackTorrent } from "../api/generated/PackTorrent";
import { PackForm } from "./PackForm";
import { newPackDraft } from "./packModel";

const nothing = () => undefined;

const episode = (e: number, over: Partial<PackTorrent> = {}): PackTorrent => ({
  id: `e${e}`,
  name: `Show.S01E0${e}`,
  season: 1,
  episodes: [e],
  size: 1024 * 1024,
  extras: 0,
  complete: true,
  picked: true,
  ...over,
});

const PREVIEW: PackPreview = {
  name: "Show.S01",
  savePath: "/srv/tv",
  format: "v1",
  torrents: [episode(1), episode(2)],
  origins: [{ trackers: [["https://a.example/announce"]], private: true, source: null, torrents: 2 }],
};

function form(over: Partial<PackPreview> | null, props: { error?: string; needsCopy?: boolean } = {}): string {
  const preview = over && { ...PREVIEW, ...over };
  return renderToStaticMarkup(
    <PackForm
      preview={preview}
      draft={preview && newPackDraft(preview)}
      setDraft={nothing}
      storageRoots={[]}
      mayBrowse={false}
      busy={false}
      error={props.error ?? null}
      needsCopy={props.needsCopy ?? false}
      onSubmit={nothing}
      onClose={nothing}
    />,
  );
}

const SUBMIT_OFF = /<button type="submit"[^>]* disabled=""/;

test("a whole season is one click away", () => {
  const html = form({});
  expect(html).toContain("2 torrents");
  expect(html).toContain('value="Show.S01"');
  expect(html).not.toMatch(SUBMIT_OFF);
  expect(html).not.toContain("Missing");
  expect(html).not.toContain('type="radio" name');
  expect(html).not.toContain("Include");
  expect(html).not.toContain("Copy the files");
});

test("what is missing, unfinished, or there twice is shown", () => {
  const html = form({
    torrents: [
      episode(1),
      episode(1, { id: "again", picked: false }),
      episode(2, { complete: false, picked: false }),
      episode(3, { extras: 2 }),
    ],
  });
  expect(html).toContain("S01: E02");
  expect(html).toMatch(/disabled=""\/><span class="pack-episode">S01E02/);
  expect(html).toContain("not finished");
  expect(html).toContain("another release is picked");
  expect(html).toContain("include 2 extra files");
});

test("different trackers have to be chosen from", () => {
  const html = form({ origins: [...PREVIEW.origins, { trackers: [], private: false, source: null, torrents: 1 }] });
  expect(html).toContain("a.example · private");
  expect(html).toContain("No tracker");
  expect(html).toMatch(SUBMIT_OFF);
});

test("one episode alone says how to go on", () => {
  const html = form({ torrents: [episode(1)] });
  expect(html).toContain("No other episodes");
  expect(html).toMatch(SUBMIT_OFF);
});

test("copying is offered once linking failed", () => {
  const html = form({}, { error: "can't be linked", needsCopy: true });
  expect(html).toContain("can&#x27;t be linked");
  expect(html).toContain("Copy the files instead");
});

test("until the server has looked, there is only a way out", () => {
  expect(form(null)).toContain("Looking at the torrents");
  expect(form(null, { error: "no such torrent" })).toContain("no such torrent");
});
