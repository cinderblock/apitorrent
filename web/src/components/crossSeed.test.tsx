import { i18n } from "@lingui/core";
import { I18nProvider } from "@lingui/react";
import { describe, expect, test } from "bun:test";
import type { ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";

import type { CrossSeedMatch } from "../api/generated/CrossSeedMatch";
import type { CrossSeedState } from "../api/generated/CrossSeedState";
import { CrossSeedProgress } from "../settings/CrossSeedCard";
import { CrossSeedMatches } from "./CrossSeedMatches";
import { addLabel, canCrossSeed, crossSeedProblem, describeMatch, describeSearch, missingFiles } from "./crossSeedModel";

const MATCH: CrossSeedMatch = {
  id: "abc",
  name: "Show Name S01E05",
  indexer: "Two",
  details: "https://two.example/1",
  private: true,
  size: 2048,
  here: 1024,
  missing: ["a.nfo", "b.srt"],
  missingCount: 2,
  foundAt: 1_700_000_000_000,
  obstacle: "incomplete",
  added: false,
};
const STATE: CrossSeedState = { phase: "idle", startsAt: null, searchedAt: null, againAt: null, problems: [], matches: [] };
const SETTINGS = { automatic: false, incomplete: "offer" as const, pauseSecs: 60, perDay: 100, repeatDays: 30, folder: "" };
const noop = () => {};
const render = (what: ReactNode) => renderToStaticMarkup(<I18nProvider i18n={i18n}>{what}</I18nProvider>);

describe("cross-seeding", () => {
  test("is for torrents that are here whole", () => {
    expect(canCrossSeed({ size: 5, progress: 1, network: "internet" })).toBe(true);
    expect(canCrossSeed({ size: 5, progress: 1, network: "both" })).toBe(true);
    expect(canCrossSeed({ size: 5, progress: 1, network: "i2p" })).toBe(false);
    expect(canCrossSeed({ size: 5, progress: 0.99, network: "internet" })).toBe(false);
    // A magnet link whose metadata isn't here yet.
    expect(canCrossSeed({ size: 0, progress: 1, network: "internet" })).toBe(false);
  });

  test("says where the search is", () => {
    expect(describeSearch(STATE)).toBe("Not searched for yet.");
    expect(describeSearch({ ...STATE, phase: "searching" })).toBe("Searching your indexers…");
    expect(describeSearch({ ...STATE, phase: "waiting", startsAt: 1_700_000_000_000 })).toContain("no earlier than");
    expect(describeSearch({ ...STATE, searchedAt: 1_700_000_000_000 })).toContain("No matches found.");
    expect(describeSearch({ ...STATE, searchedAt: 1_700_000_000_000, matches: [MATCH] })).not.toContain("No matches");
  });

  test("says what is known about a match, and what adding it does", () => {
    expect(describeMatch(MATCH).text).toBe("You have 1.00 KiB of 2.00 KiB. 2 files are missing or different.");
    expect(addLabel(MATCH)).toBe("Add and download the rest");
    expect(describeMatch({ ...MATCH, obstacle: "otherDrive" }).text).toContain("makes a copy of up to 2.00 KiB");
    // Some of its files can be missing whatever kept it from being added.
    expect(describeMatch({ ...MATCH, obstacle: "failed" }).text).toContain("2 files are missing");
    expect(describeMatch({ ...MATCH, obstacle: "failed", missing: [], missingCount: 0 }).text).toBe("It couldn't be added. The server's log says why.");
    expect(describeMatch({ ...MATCH, obstacle: "failed" }).tone).toBe("warn");
    expect(describeMatch({ ...MATCH, added: true }).tone).toBe("ok");
    expect(missingFiles(MATCH)).toEqual(["a.nfo", "b.srt"]);
    expect(missingFiles({ ...MATCH, missingCount: 7 })).toEqual(["a.nfo", "b.srt", "and 5 more"]);
  });

  test("a match that was added can't be added again", () => {
    const html = (found: CrossSeedMatch) =>
      render(<CrossSeedMatches matches={[{ torrent: "t", torrentName: "Original", found }]} busy={false} onAdd={noop} onDismiss={noop} />);
    expect(html(MATCH)).toContain("Add and download the rest");
    expect(html(MATCH)).toContain("Shares files with Original");
    expect(html(MATCH)).toContain('href="https://two.example/1"');
    const added = html({ ...MATCH, added: true });
    expect(added).not.toContain("Add and download");
    expect(added).not.toContain("a.nfo");
    expect(added).toContain("Dismiss");
  });

  test("the settings say how the search goes", () => {
    const now = { indexers: 2, left: 0, current: null, offers: [] };
    const html = (more: Partial<typeof now>, automatic = true) => render(<CrossSeedProgress now={{ ...now, ...more }} automatic={automatic} />);
    expect(html({ indexers: 0 })).toContain("no indexers");
    expect(html({})).toContain("Every finished torrent");
    expect(html({ left: 12 })).toContain("12 finished torrents");
    // With nothing to say, it takes no room.
    expect(html({}, false)).toBe("");
  });

  test("settings are checked as the server does", () => {
    expect(crossSeedProblem(SETTINGS)).toBeNull();
    expect(crossSeedProblem({ ...SETTINGS, pauseSecs: 5 })).toContain("30");
    expect(crossSeedProblem({ ...SETTINGS, perDay: 0 })).toContain("at least one");
    expect(crossSeedProblem({ ...SETTINGS, folder: "seeds" })).toContain("full path");
    expect(crossSeedProblem({ ...SETTINGS, folder: "/srv/seeds" })).toBeNull();
  });
});
