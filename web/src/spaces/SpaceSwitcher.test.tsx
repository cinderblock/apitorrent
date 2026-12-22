import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceStats } from "../api/generated/SpaceStats";
import type { SpaceView } from "../api/generated/SpaceView";
import { buildSpaceMenuEntries, buildSpaceMenuHeader } from "./spaceMenuModel";
import { SpaceQuickEditDialog } from "./SpaceQuickEditDialog";
import { SpaceSwitcherControl } from "./SpaceSwitcher";
import {
  canEditSpace,
  filterSpaces,
  formatTorrentCount,
  SPACE_TONE_COUNT,
  spaceActivity,
  spaceInitials,
  spaceTone,
  summarizeSpaces,
  validateSpaceIcon,
} from "./spaceSwitcherModel";

const ZERO: SpaceStats = {
  torrents: 0,
  downloading: 0,
  seeding: 0,
  errors: 0,
  downloadRate: 0,
  uploadRate: 0,
};

function makeSpace(overrides: Partial<SpaceView> & Pick<SpaceView, "id" | "slug" | "name">): SpaceView {
  return {
    description: "",
    role: "user",
    stats: ZERO,
    downloadDir: `/srv/torrents/${overrides.slug}`,
    storageRoots: [],
    folderRules: [],
    matchRules: { trackers: [], keywords: [], fileTypes: [], defaultLabel: null },
    icon: null,
    color: null,
    ...overrides,
  };
}

describe("spaceSwitcherModel", () => {
  test("computes crisp initials for single-word, acronym, and multi-word names", () => {
    expect(spaceInitials("Default", "default")).toBe("D");
    expect(spaceInitials("TV", "tv")).toBe("TV");
    expect(spaceInitials("4K", "4k")).toBe("4K");
    expect(spaceInitials("Linux ISOs", "linux-isos")).toBe("LI");
    expect(spaceInitials("My Home Movies", "movies")).toBe("MH");
    expect(spaceInitials("   ", "archive")).toBe("A");
    expect(spaceInitials("Movies", "movies", "4K")).toBe("4K");
    expect(spaceInitials("Movies", "movies", "  🎬  ")).toBe("🎬");
    expect(spaceInitials("Movies", "movies", "   ")).toBe("M");
  });

  test("assigns stable tones with default pinned to tone 0 and honors explicit color", () => {
    expect(spaceTone("default")).toBe(0);
    const tvTone = spaceTone("tv");
    expect(tvTone).toBeGreaterThanOrEqual(1);
    expect(tvTone).toBeLessThan(SPACE_TONE_COUNT);
    expect(spaceTone("tv")).toBe(tvTone);
    expect(spaceTone("default", "rose")).toBe(6);
    expect(spaceTone("tv", "blue")).toBe(1);
    expect(spaceTone("tv", "unknown")).toBe(tvTone);
  });

  test("validates custom space icons and edit permissions", () => {
    expect(validateSpaceIcon("")).toBeNull();
    expect(validateSpaceIcon("M")).toBeNull();
    expect(validateSpaceIcon("4K")).toBeNull();
    expect(validateSpaceIcon("🎬")).toBeNull();
    expect(validateSpaceIcon("🎞️")).toBeNull();
    expect(validateSpaceIcon("🏴‍☠️")).toBeNull();
    expect(validateSpaceIcon("Movies")).not.toBeNull();
    expect(validateSpaceIcon("A\nB")).not.toBeNull();

    expect(canEditSpace({ role: "viewer" }, false)).toBe(false);
    expect(canEditSpace({ role: "user" }, false)).toBe(false);
    expect(canEditSpace({ role: "admin" }, false)).toBe(true);
    expect(canEditSpace({ role: "viewer" }, true)).toBe(true);
  });

  test("filters by every query word across name, slug, and description", () => {
    const spaces = [
      makeSpace({ id: 1, slug: "default", name: "Default", description: "General downloads" }),
      makeSpace({ id: 2, slug: "tv", name: "TV Shows", description: "Automated via Sonarr" }),
      makeSpace({ id: 3, slug: "movies", name: "Movies", description: "Radarr 4K library" }),
    ];
    expect(filterSpaces(spaces, "").map((s) => s.slug)).toEqual(["default", "tv", "movies"]);
    expect(filterSpaces(spaces, "sonarr").map((s) => s.slug)).toEqual(["tv"]);
    expect(filterSpaces(spaces, "radarr 4k").map((s) => s.slug)).toEqual(["movies"]);
    expect(filterSpaces(spaces, "tv radarr")).toEqual([]);
  });

  test("aggregates totals and flags errors in other spaces", () => {
    const spaces = [
      makeSpace({
        id: 1,
        slug: "default",
        name: "Default",
        stats: { torrents: 5, downloading: 1, seeding: 3, errors: 0, downloadRate: 1024, uploadRate: 512 },
      }),
      makeSpace({
        id: 2,
        slug: "tv",
        name: "TV",
        stats: { torrents: 12, downloading: 2, seeding: 8, errors: 1, downloadRate: 2048, uploadRate: 0 },
      }),
    ];
    const sum = summarizeSpaces(spaces, "default");
    expect(sum).toEqual({
      hasStats: true,
      torrents: 17,
      downloading: 3,
      seeding: 11,
      errors: 1,
      downloadRate: 3072,
      uploadRate: 512,
      otherErrors: 1,
      otherDownloading: 2,
    });
  });

  test("prioritizes error > downloading > transferring > idle for activity dots", () => {
    expect(spaceActivity(ZERO)).toBe("idle");
    expect(spaceActivity({ ...ZERO, uploadRate: 500 })).toBe("transferring");
    expect(spaceActivity({ ...ZERO, downloading: 1, uploadRate: 500 })).toBe("downloading");
    expect(spaceActivity({ ...ZERO, downloading: 1, errors: 1 })).toBe("error");
    expect(formatTorrentCount(0)).toBe("Empty");
    expect(formatTorrentCount(1)).toBe("1 torrent");
    expect(formatTorrentCount(4)).toBe("4 torrents");
  });
});

describe("SpaceSwitcherControl", () => {
  const defaultSpace = makeSpace({
    id: 1,
    slug: "default",
    name: "Default",
    description: "Main downloads",
    role: "admin",
    stats: { torrents: 3, downloading: 0, seeding: 3, errors: 0, downloadRate: 0, uploadRate: 2048 },
  });
  const tvSpace = makeSpace({
    id: 2,
    slug: "tv",
    name: "TV Shows",
    description: "Sonarr series",
    role: "viewer",
    stats: { torrents: 12, downloading: 2, seeding: 9, errors: 1, downloadRate: 1048576, uploadRate: 0 },
  });

  const ctx: SpaceContext = {
    current: defaultSpace,
    spaces: [defaultSpace, tvSpace],
    serverAdmin: true,
  };

  test("renders trigger with initials, name, and attention dot for errors in other spaces", () => {
    const html = renderToStaticMarkup(<SpaceSwitcherControl ctx={ctx} />);
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain("Default");
    expect(html).toContain("space-switcher-alert-dot");
    expect(html).not.toContain("space-switcher-menu");
  });

  test("renders rich open popover with descriptions, stats, rates, roles, links, and Manage spaces", () => {
    const html = renderToStaticMarkup(<SpaceSwitcherControl ctx={ctx} initialOpen />);
    expect(html).toContain('aria-expanded="true"');
    expect(html).toContain("space-switcher-menu");
    expect(html).toContain("15 torrents");
    expect(html).toContain('href="/s/default/"');
    expect(html).toContain('href="/s/tv/"');
    expect(html).toContain("Main downloads");
    expect(html).toContain("Sonarr series");
    expect(html).toContain("Read only");
    expect(html).toContain("2 downloading");
    expect(html).toContain("1 error");
    expect(html).toContain("3 seeding");
    expect(html).toContain("1.00 MiB/s");
    expect(html).toContain("Manage spaces");
    // Only 2 spaces: no filter input clutter.
    expect(html).not.toContain('aria-label="Filter spaces"');
  });

  test("shows filter input when 5 or more spaces exist and hides Manage spaces for non-admins", () => {
    const many = [1, 2, 3, 4, 5].map((i) =>
      makeSpace({ id: i, slug: `space-${i}`, name: `Space ${i}`, role: "user" }),
    );
    const nonAdminCtx: SpaceContext = {
      current: many[0]!,
      spaces: many,
      serverAdmin: false,
    };
    const html = renderToStaticMarkup(<SpaceSwitcherControl ctx={nonAdminCtx} initialOpen />);
    expect(html).toContain('aria-label="Filter spaces"');
    expect(html).not.toContain("Manage spaces");
  });

  test("renders custom space icon and color in both trigger and popover options", () => {
    const styledDefault = makeSpace({
      id: 1,
      slug: "default",
      name: "Default",
      icon: "★",
      color: "amber",
      role: "admin",
    });
    const styledTv = makeSpace({
      id: 2,
      slug: "tv",
      name: "TV Shows",
      icon: "4K",
      color: "rose",
      role: "admin",
    });
    const html = renderToStaticMarkup(
      <SpaceSwitcherControl
        ctx={{ current: styledDefault, spaces: [styledDefault, styledTv], serverAdmin: true }}
        initialOpen
      />,
    );
    expect(html).toContain("space-tone-4");
    expect(html).toContain("★");
    expect(html).toContain("space-tone-6");
    expect(html).toContain("4K");
  });
});

describe("space context menu and quick edit", () => {
  const space = makeSpace({
    id: 2,
    slug: "movies",
    name: "Movies",
    description: "Radarr 4K",
    icon: "4K",
    color: "rose",
    role: "admin",
  });

  test("builds edit actions for admins and read-only navigation actions for non-admins", () => {
    const edited: Array<{ slug: string; focus: string }> = [];
    const colors: Array<{ slug: string; color: string }> = [];
    const noop = () => {};

    expect(buildSpaceMenuHeader(space)).toEqual({ title: "Movies", subtitle: "/s/movies/" });

    const adminEntries = buildSpaceMenuEntries(space, {
      isCurrent: false,
      hasBadges: true,
      serverAdmin: false,
      onEdit: (s, focus) => edited.push({ slug: s.slug, focus }),
      onSetColor: (s, color) => colors.push({ slug: s.slug, color }),
      onSwitch: noop,
      onOpenNewTab: noop,
      onCopyLink: noop,
      onManage: noop,
    });
    const ids = adminEntries.filter((e) => e.kind === "action" || e.kind === "submenu").map((e) => e.id);
    expect(ids).toEqual([
      "rename",
      "change-icon",
      "badge-color",
      "edit-description",
      "switch",
      "open-tab",
      "copy-link",
      "manage",
    ]);

    const rename = adminEntries.find((e) => e.kind === "action" && e.id === "rename");
    if (rename?.kind === "action") rename.onSelect();
    const changeIcon = adminEntries.find((e) => e.kind === "action" && e.id === "change-icon");
    if (changeIcon?.kind === "action") changeIcon.onSelect();
    expect(edited).toEqual([
      { slug: "movies", focus: "name" },
      { slug: "movies", focus: "icon" },
    ]);

    const colorSub = adminEntries.find((e) => e.kind === "submenu" && e.id === "badge-color");
    expect(colorSub?.kind).toBe("submenu");
    if (colorSub?.kind === "submenu") {
      const rose = colorSub.items.find((i) => i.kind === "action" && i.id === "color-rose");
      expect(rose?.kind === "action" && rose.checked).toBe(true);
      const auto = colorSub.items.find((i) => i.kind === "action" && i.id === "color-auto");
      if (auto?.kind === "action") auto.onSelect();
    }
    expect(colors).toEqual([{ slug: "movies", color: "" }]);

    const viewerEntries = buildSpaceMenuEntries(
      { ...space, role: "viewer" },
      {
        isCurrent: true,
        hasBadges: true,
        serverAdmin: false,
        onEdit: noop,
        onSetColor: noop,
        onSwitch: noop,
        onOpenNewTab: noop,
        onCopyLink: noop,
        onManage: noop,
      },
    );
    const viewerIds = viewerEntries.filter((e) => e.kind === "action" || e.kind === "submenu").map((e) => e.id);
    expect(viewerIds).toEqual(["open-tab", "copy-link"]);

    // An older server can't change it.
    const older = buildSpaceMenuEntries(space, {
      isCurrent: true,
      hasBadges: false,
      serverAdmin: true,
      onEdit: noop,
      onSetColor: noop,
      onSwitch: noop,
      onOpenNewTab: noop,
      onCopyLink: noop,
      onManage: noop,
    });
    expect(older.flatMap((e) => (e.kind === "action" ? [e.id] : []))).toEqual(["open-tab", "copy-link", "manage"]);
  });

  test("renders SpaceQuickEditDialog with live preview, icon, color swatches, and description", () => {
    const html = renderToStaticMarkup(
      <SpaceQuickEditDialog
        space={space}
        initialFocus="icon"
        onSave={async () => {}}
        onClose={() => {}}
      />,
    );
    expect(html).toContain("space-quick-edit-dialog");
    expect(html).toContain("space-tone-6");
    expect(html).toContain("4K");
    expect(html).toContain("Movies");
    expect(html).toContain("Radarr 4K");
    expect(html).toContain('aria-label="Rose"');
    expect(html).toContain('aria-pressed="true"');
  });
});
