import { describe, expect, test } from "bun:test";
import { join } from "node:path";

import { allClientIcons, CLIENTS, renderKeyIcon } from "./client-icons";
import { DATA_FILE, type FeatureData, headingAnchor, ICONS_DIR, PAGE, renderFeatures } from "./features";

const detailed = (status: "partly" | "plugin") => ({
  status,
  detail: 'Does "some" of it.',
  source: "https://example.com/docs",
  sourceLabel: "Docs",
});

const sample = (features: FeatureData["groups"][number]["features"]): FeatureData => ({
  lastChecked: "2026-12-19",
  groups: [{ title: "Group", features }],
});

describe("feature coverage", () => {
  test("counts coverage and packs aligned client icons", () => {
    const page = renderFeatures(
      sample([
        { name: "A", apitorrent: "yes", clients: { qbt: "yes", qui: detailed("plugin") } },
        { name: "B", apitorrent: "partly", clients: { qbt: "yes", qui: detailed("partly") }, notes: "Half." },
        { name: "C", apitorrent: "no", clients: { qbt: "yes" } },
        { name: "D", apitorrent: "yes", clients: {} },
      ]),
    );

    expect(page).toContain("| **apitorrent** | — | **50%** (2/4) |");
    expect(page).toContain("qBittorrent | 5.3.1 | **33%** (1/3) |");
    expect(page).toContain("qBittorrent + qui | qui 1.39.0 | **100%** (1/1) |");
    expect(page).toContain(
      '| **Group** | **2/4** | <img src="icons/clients/qbt-key.svg" width="22" height="18" alt="" title="qBittorrent">',
    );
    expect(page.match(/^\| ✨ .*$/gm)).toEqual([expect.stringMatching(/^\| ✨ D \| ✅ \|/)]);
    expect(page.match(/^\| Feature \|/gm)).toHaveLength(1);
    expect(page).toContain(
      '<img src="icons/clients/qbt.svg" width="22" height="18" alt="qBittorrent" title="qBittorrent">' +
        '<a href="#a"><img src="icons/clients/qui-plugin.svg" width="22" height="18" alt="qBittorrent + qui (with plugin or app)" title="qBittorrent + qui (with plugin or app): Does &quot;some&quot; of it."></a>' +
        '<img src="icons/clients/blank.svg" width="22" height="18" alt="">',
    );
  });

  test("every partly and plugin icon links to its details", async () => {
    const page = renderFeatures((await Bun.file(DATA_FILE).json()) as FeatureData);
    const anchors = [...page.matchAll(/^#+ (.+)$/gm)].map((m) => headingAnchor(m[1]!));
    expect(new Set(anchors).size).toBe(anchors.length);
    const links = [...page.matchAll(/<a href="#([^"]+)">/g)].map((m) => m[1]!);
    expect(links.length).toBeGreaterThan(0);
    for (const link of links) expect(anchors).toContain(link);
    expect(headingAnchor("Export the `.torrent` or magnet")).toBe("export-the-torrent-or-magnet");
  });

  test("heading icons are grey without a filter", () => {
    for (const { id } of CLIENTS) {
      const colours = renderKeyIcon(id).match(/#[0-9A-F]{6}/g)!;
      expect(colours.length).toBeGreaterThan(0);
      for (const c of colours) expect(c).toMatch(/^#(..)\1\1$/);
    }
  });

  test("refuses entries it can't read", () => {
    expect(() =>
      renderFeatures(sample([{ name: "A", apitorrent: "yep" as never, clients: {} }])),
    ).toThrow("unknown apitorrent status");
    expect(() =>
      renderFeatures(sample([{ name: "A", apitorrent: "yes", clients: { nope: "yes" } as never }])),
    ).toThrow('unknown client "nope"');
    expect(() =>
      renderFeatures(sample([{ name: "A", apitorrent: "yes", clients: { qbt: "maybe" as never } }])),
    ).toThrow('qbt status "maybe" is unknown');
    expect(() =>
      renderFeatures(sample([{ name: "A", apitorrent: "yes", clients: { qbt: "partly" as never } }])),
    ).toThrow("needs a detail and a source");
    expect(() =>
      renderFeatures(
        sample([{ name: "A", apitorrent: "yes", clients: { qbt: { ...detailed("partly"), source: "" } } }]),
      ),
    ).toThrow("no https source");
    expect(() =>
      renderFeatures(
        sample([
          { name: "A", apitorrent: "yes", clients: {} },
          { name: "A", apitorrent: "yes", clients: {} },
        ]),
      ),
    ).toThrow("listed twice");
  });

  test("docs/features.md is up to date (bun run features)", async () => {
    const data = (await Bun.file(DATA_FILE).json()) as FeatureData;
    const page = (await Bun.file(PAGE).text()).replaceAll("\r\n", "\n");
    expect(renderFeatures(data)).toBe(page);
  });

  test("docs/icons/clients/*.svg are up to date (bun run features)", async () => {
    for (const [name, svg] of allClientIcons()) {
      const actual = (await Bun.file(join(ICONS_DIR, name)).text()).replaceAll("\r\n", "\n");
      expect(actual).toBe(svg);
    }
  });
});
