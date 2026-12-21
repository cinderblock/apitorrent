import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { ArchiveState } from "../api/generated/ArchiveState";
import type { TorrentArchive } from "../api/generated/TorrentArchive";
import type { TorrentDetail } from "../api/generated/TorrentDetail";
import { TorrentUnpacking } from "./Unpacking";
import { canUnpack, describeUnpack, trimUnpack, unpackBusy, unpackProblem, unpackSummary } from "./unpackModel";

const archive = (state: ArchiveState, over: Partial<TorrentArchive> = {}): TorrentArchive => ({
  path: "Show/film.rar",
  parts: [0, 1, 2],
  canUnpack: true,
  listedAs: "Show/film",
  state,
  folder: null,
  files: 0,
  bytes: 0,
  problem: null,
  needsPassword: false,
  ...over,
});

const shown = (archives: TorrentArchive[], readOnly = false) =>
  renderToStaticMarkup(
    <TorrentUnpacking
      id="a"
      detail={{ unpack: null, effectiveUnpack: { enabled: true, to: "" }, archives } as unknown as TorrentDetail}
      refetch={() => undefined}
      readOnly={readOnly}
      whose={null}
    />,
  );

test("the setting in words, and what the server would refuse", () => {
  expect(describeUnpack({ enabled: false, to: "/x" })).toBe("Off");
  expect(describeUnpack({ enabled: true, to: " " })).toBe("When finished, next to each archive");
  expect(describeUnpack({ enabled: true, to: "/srv/x" })).toBe("When finished, to /srv/x");
  expect(unpackProblem({ enabled: true, to: "" })).toBeNull();
  expect(unpackProblem({ enabled: true, to: "D:\\x" })).toBeNull();
  expect(unpackProblem({ enabled: false, to: "x" })).toContain("full path");
  expect(trimUnpack({ enabled: true, to: " /x " })).toEqual({ enabled: true, to: "/x" });
});

test("which archives can be unpacked, and which are on their way", () => {
  const states: ArchiveState[] = ["notUnpacked", "waiting", "unpacking", "unpacked", "alreadyThere", "failed"];
  expect(states.filter((s) => canUnpack(archive(s)))).toEqual(["notUnpacked", "failed"]);
  expect(states.filter((s) => unpackBusy(archive(s)))).toEqual(["waiting", "unpacking"]);
});

test("a torrent's archives say how they are doing", () => {
  const done = shown([archive("unpacked", { folder: "/srv/Show/film", files: 2, bytes: 2048 })]);
  expect(done).toContain("(3 parts)");
  expect(done).toContain("/srv/Show/film");
  expect(done).toContain("2 files");
  expect(done).not.toContain("Unpack now");

  const fresh = [archive("notUnpacked")];
  expect(shown(fresh)).toContain("Unpack now");
  expect(shown(fresh, true)).not.toContain("<button");
});

test("a password is asked for only when an archive needs one", () => {
  const damaged = shown([archive("failed", { problem: "the archive is damaged: bad header" })]);
  expect(damaged).toContain("the archive is damaged: bad header");
  expect(damaged).not.toContain('type="password"');
  const locked = shown([archive("failed", { problem: "it needs a password", needsPassword: true })]);
  expect(locked).toContain('type="password"');
  expect(locked).toContain("Unpack with this password");
});

test("a finished job names what couldn't be unpacked", () => {
  const report = { torrent: "a", name: "Show", unpacked: 2, files: 4, bytes: 10, problems: [] };
  expect(unpackSummary(report)).toBe('Unpacked 2 archives in "Show": 4 files.');
  const problems = [
    { archive: "a.zip", why: "a.zip is missing" },
    { archive: "b.zip", why: "x" },
  ];
  expect(unpackSummary({ ...report, problems })).toBe('Couldn\'t unpack a.zip in "Show": a.zip is missing. 1 more archive couldn\'t be unpacked.');
});
