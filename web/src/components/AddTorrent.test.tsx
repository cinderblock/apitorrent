import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceView } from "../api/generated/SpaceView";
import { AddTorrent } from "./AddTorrent";

function makeSpace(overrides: Partial<SpaceView> & Pick<SpaceView, "id" | "slug" | "name">): SpaceView {
  return {
    description: "",
    role: "admin",
    stats: { torrents: 0, downloading: 0, seeding: 0, errors: 0, downloadRate: 0, uploadRate: 0 },
    downloadDir: `/srv/torrents/${overrides.slug}`,
    storageRoots: [`/srv/torrents/${overrides.slug}`],
    folderRules: [],
    matchRules: { trackers: [], keywords: [], fileTypes: [], defaultLabel: null },
    icon: null,
    color: null,
    ...overrides,
  };
}

describe("AddTorrent", () => {
  const defaultSpace = makeSpace({ id: 1, slug: "default", name: "Default" });
  const moviesSpace = makeSpace({
    id: 2,
    slug: "movies",
    name: "Movies",
    downloadDir: "/srv/movies",
    storageRoots: ["/srv/movies"],
    folderRules: [{ label: "4k", folder: "uhd" }],
    matchRules: {
      trackers: ["movies.example"],
      keywords: ["1080p"],
      fileTypes: ["mkv"],
      defaultLabel: "film",
    },
  });
  const ctx: SpaceContext = {
    current: defaultSpace,
    spaces: [defaultSpace, moviesSpace],
    serverAdmin: true,
  };

  test("renders space selector, storage presets, magnet quick preview, and collapsed advanced toggle", () => {
    const magnet =
      "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu+26.04&tr=https%3A%2F%2Ftorrent.ubuntu.com%2Fannounce";
    const html = renderToStaticMarkup(
      <AddTorrent
        initialFiles={[]}
        initialMagnet={magnet}
        labels={["linux", "iso"]}
        folders={["/srv/torrents/default/isos"]}
        spaceContext={ctx}
        onClose={() => {}}
      />,
    );
    expect(html).toContain("Add download");
    expect(html).toContain("Ubuntu 26.04");
    expect(html).toContain("torrent.ubuntu.com");
    expect(html).toContain("Movies (movies)");
    expect(html).toContain("Default: /srv/torrents/default");
    expect(html).toContain("default/isos");
    expect(html).toContain("Always default");
    expect(html).toContain("Advanced options");
    expect(html).not.toContain("Sequential download");
  });

  test("lists a .torrent URL by its file name", () => {
    const html = renderToStaticMarkup(
      <AddTorrent initialFiles={[]} initialMagnet="https://releases.example/ubuntu-26.04.torrent" spaceContext={ctx} onClose={() => {}} />,
    );
    expect(html).toContain(">URL<");
    expect(html).toContain("ubuntu-26.04.torrent");
  });

  test("renders all advanced option groups when expanded", () => {
    const html = renderToStaticMarkup(
      <AddTorrent
        initialFiles={[]}
        spaceContext={ctx}
        initialAdvancedOpen
        onClose={() => {}}
      />,
    );
    expect(html).toContain("Download behavior");
    expect(html).toContain("File order");
    expect(html).toContain("Sequential download");
    expect(html).toContain("Prioritize first &amp; last pieces");
    expect(html).toContain("Add to top of queue");
    expect(html).toContain("Super-seeding (BEP 16)");
    expect(html).toContain("Transfer limits");
    expect(html).toContain("Seed limits");
    expect(html).toContain("Move when complete");
  });
});
