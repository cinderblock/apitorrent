import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { CreatedTorrent } from "../api/generated/CreatedTorrent";
import { CreatedView, CreateForm } from "./CreateTorrent";
import { NEW_TORRENT, type CreateDraft } from "./createTorrentModel";

const nothing = () => undefined;

function form(draft: Partial<CreateDraft>, storageRoots: string[] = [], error: string | null = null): string {
  return renderToStaticMarkup(
    <CreateForm
      draft={{ ...NEW_TORRENT, ...draft }}
      setDraft={nothing}
      storageRoots={storageRoots}
      spaceName={null}
      busy={false}
      error={error}
      onSubmit={nothing}
      onClose={nothing}
    />,
  );
}

const SUBMIT_OFF = /<button type="submit"[^>]* disabled=""/;

test("the form starts on hybrid, automatic pieces, and seeding", () => {
  const html = form({});
  expect(html).toMatch(/aria-checked="true">Hybrid/);
  expect(html).toContain('<option value="" selected="">Automatic</option>');
  expect(html).toMatch(/checked=""\/><span>Start seeding/);
  // Nothing chosen yet.
  expect(html).toMatch(SUBMIT_OFF);
  expect(form({ path: "/srv/tv/show" })).not.toMatch(SUBMIT_OFF);
});

test("files outside the space's folders can be made into a torrent, not seeded", () => {
  const html = form({ path: "/home/me/show" }, ["/srv/tv"]);
  expect(html).toContain("outside the space");
  expect(html).not.toMatch(/checked=""\/><span>Start seeding/);
  expect(html).not.toMatch(SUBMIT_OFF);
});

test("a failed job's reason is shown with the form", () => {
  expect(form({ path: "/srv/tv/show" }, [], "a.bin changed while it was being read")).toContain("a.bin changed");
});

const made: CreatedTorrent = {
  id: "ab",
  name: "Pack",
  savePath: "/srv/tv",
  magnet: "magnet:?xt=urn:btih:ab",
  size: 3 * 1024 * 1024,
  files: 2,
  pieceLength: 16384,
  pieces: 192,
  leftOut: 0,
  leftOutPaths: [],
  seeding: false,
  seedProblem: null,
};

function view(torrent: Partial<CreatedTorrent>): string {
  return renderToStaticMarkup(
    <CreatedView torrent={{ ...made, ...torrent }} job={{ slug: "tv", id: 7 }} onAnother={nothing} onClose={nothing} />,
  );
}

test("what was made can be downloaded, copied, and seeded", () => {
  const html = view({});
  expect(html).toContain('href="/s/tv/api/v1/jobs/7/torrent"');
  expect(html).toContain("2 files");
  expect(html).toContain("192 pieces of");
  expect(html).toContain("magnet:?xt=urn:btih:ab");
  expect(html).toContain("Start seeding");
  expect(html).not.toContain("Skipped");
});

test("once it seeds, it isn't offered again", () => {
  const html = view({ seeding: true });
  expect(html).toContain("seeding from /srv/tv");
  expect(html).not.toContain("Start seeding");
});

test("links that were left out are named", () => {
  const html = view({ leftOut: 3, leftOutPaths: ["a/link", "b"], seedProblem: "already there" });
  expect(html).toContain("Skipped 3 symlinks");
  expect(html).toContain("a/link");
  expect(html).toContain("and 1 more");
  expect(html).toContain("already there");
});
