import { i18n } from "@lingui/core";
import { I18nProvider } from "@lingui/react";
import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import type { ArchiveContents } from "../api/generated/ArchiveContents";
import type { ArchiveFile } from "../api/generated/ArchiveFile";
import type { TorrentArchive } from "../api/generated/TorrentArchive";
import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { TorrentFile } from "../api/generated/TorrentFile";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { ArchiveNote } from "./ArchiveRows";
import { innerFile } from "./fileContent";
import { buildFileTree, defaultCollapsedFolders, flattenFileTree, type TorrentFilesSource, type TreeFolderNode } from "./fileTree";
import { archiveRows, askAgain, isOpen, wantedFiles, type ArchiveRow, type Read } from "./insideArchive";

const file = (index: number, path: string, progress = 1): TorrentFile =>
  ({ index, path, length: 100, progress, priority: 4, movedTo: null, placement: "save" }) as TorrentFile;

const archive = (path: string, parts: number[], listedAs: string): TorrentArchive => ({
  path,
  parts,
  listedAs,
  canUnpack: true,
  state: "notUnpacked",
  folder: null,
  files: 0,
  bytes: 0,
  problem: null,
  needsPassword: false,
});

const source = (files: TorrentFile[], archives: TorrentArchive[]): TorrentFilesSource => ({
  summary: { id: "t", name: "Show", savePath: "/srv", space: 1 } as TorrentSummary,
  detail: { files, archives } as unknown as TorrentDetail,
});

const inner = (number: number, path: string, over: Partial<ArchiveFile> = {}): ArchiveFile => ({
  number,
  path,
  size: 10,
  modified: null,
  encrypted: false,
  pending: false,
  seekable: true,
  wanted: true,
  progress: 1,
  ...over,
});

const read = (files: ArchiveFile[], over: Partial<ArchiveContents> = {}): Read => ({
  contents: { state: "complete", problem: null, code: null, needsPassword: false, leftOut: 0, total: files.length, files, ...over },
  error: null,
});

const words = (rows: ArchiveRow[]) =>
  rows.map((r) => `${"depth" in r ? r.depth : r.node.depth} ${r.kind} ${r.kind === "inner" || r.kind === "innerFolder" ? r.name : ""}`.trim());

const volumes = source(
  [file(0, "Show/film.r00"), file(1, "Show/film.r01", 0), file(2, "Show/film.rar"), file(3, "Show/subs.zip"), file(4, "Show/a.nfo")],
  [archive("Show/film.rar", [2, 0, 1], "Show/film"), archive("Show/subs.zip", [3], "Show/subs")],
);

describe("archives in the tree", () => {
  test("an archive's parts are one row, and a filter that leaves some out still finds them", () => {
    const show = buildFileTree([volumes]).roots[0] as TreeFolderNode;
    expect(show.children.map((c) => c.name)).toEqual(["a.nfo", "film.rar", "subs.zip"]);
    const film = show.children[1] as TreeFolderNode;
    expect([film.kind, film.id, film.fileCount, film.totalBytes, film.archive?.first]).toEqual(["folder", "archive:t:2", 3, 300, 2]);
    expect(film.progress).toBeCloseTo(2 / 3);
    expect(film.entries).toHaveLength(3);
    expect(film.renameTarget).toBeNull();
    expect(show.children[2]).toMatchObject({ kind: "file", archive: { id: "archive:t:3" } });

    const some = buildFileTree([volumes], "r0").roots[0] as TreeFolderNode;
    expect(some.children.map((c) => [c.kind, c.name])).toEqual([
      ["file", "film.r00"],
      ["file", "film.r01"],
    ]);
  });

  test("many parts don't close the folder they are in", () => {
    const parts = Array.from({ length: 80 }, (_, i) => file(i, `Show/CD1/film.part${i + 1}.rar`));
    const all = parts.map((f) => f.index);
    expect(defaultCollapsedFolders(buildFileTree([source(parts, [archive(parts[0]!.path, all, "Show/CD1/film")])])).size).toBe(0);
    expect(defaultCollapsedFolders(buildFileTree([source(parts, [])])).size).toBe(1);
  });

  test("what is below an archive goes below its row", () => {
    const rows = flattenFileTree(buildFileTree([volumes]).roots, new Set(), false, (_, a) => ({ expanded: a.first === 3, rows: [a.id] }));
    expect(rows.map((r) => (typeof r === "string" ? r : `${r.node.name} ${"expanded" in r ? r.expanded : ""}`.trim()))).toEqual([
      "Show true",
      "a.nfo",
      "film.rar false",
      "archive:t:2",
      "subs.zip true",
      "archive:t:3",
    ]);
  });
});

describe("the rows below an archive", () => {
  const show = buildFileTree([volumes]).roots[0] as TreeFolderNode;
  const [film, subs] = [show.children[1]!, show.children[2]!];

  test("folders come first, and the parts last", () => {
    const some = read([inner(0, "z10.mkv"), inner(1, "z9.mkv"), inner(2, "Sample/s.mkv", { progress: 0, size: 30 }), inner(3, "Sample/x/y.txt")]);
    const rows = archiveRows(film, film.archive!, some, new Map());
    expect(words(rows)).toEqual(["2 innerFolder Sample", "3 innerFolder x", "4 inner y.txt", "3 inner s.mkv", "2 inner z9.mkv", "2 inner z10.mkv", "2 parts"]);
    expect(rows[0]).toMatchObject({ path: "Show/film/Sample", bytes: 40, progress: 0.25 });

    const closed = archiveRows(film, film.archive!, some, new Map([["archive:t:2/Sample/", false], ["archive:t:2:parts", true]]));
    expect(words(closed)).toEqual(["2 innerFolder Sample", "2 inner z9.mkv", "2 inner z10.mkv", "2 parts", "3 part", "3 part", "3 part"]);

    expect(words(archiveRows(subs, subs.archive!, read([inner(0, "en/a.srt")]), new Map(), true))).toEqual(["2 inner Show/subs/en/a.srt"]);
  });

  test("a note when there is more to say", () => {
    const noted = (r: Read | null) => words(archiveRows(subs, subs.archive!, r, new Map())).includes("2 note");
    expect(noted(null)).toBe(true);
    expect(noted(read([]))).toBe(true);
    expect(noted(read([inner(0, "a")]))).toBe(false);
    expect(noted(read([inner(0, "a")], { state: "reading" }))).toBe(true);
    expect(noted(read([inner(0, "a")], { total: 2 }))).toBe(true);
    expect(noted(read([inner(0, "a")], { needsPassword: true }))).toBe(true);
  });

  test("one opens by itself when little is in it, unless it was closed", () => {
    const few = read([inner(0, "a")]);
    const many = read([], { total: 51 });
    expect(isOpen(undefined, true, few)).toBe(true);
    expect(isOpen(undefined, true, many)).toBe(false);
    expect(isOpen(undefined, false, few)).toBe(false);
    expect(isOpen(false, true, few)).toBe(false);
    expect(isOpen(true, false, many)).toBe(true);
  });

  test("asks again while something can change", () => {
    expect(askAgain(read([inner(0, "a")]))).toBeNull();
    expect(askAgain(read([inner(0, "a", { progress: 0.5 })]))).toBe(5000);
    expect(askAgain(read([inner(0, "a", { progress: 0.5, wanted: false })]))).toBeNull();
    expect(askAgain(read([], { state: "reading" }))).toBe(1500);
    expect(askAgain({ contents: null, error: "no" })).toBe(5000);
  });

  test("choosing some files leaves the others as they are", () => {
    const [a, b, c] = [inner(0, "a"), inner(1, "b", { wanted: false }), inner(2, "c")];
    const { contents } = read([a, b, c]);
    expect(wantedFiles(contents!, [a], false)).toEqual([2]);
    expect(wantedFiles(contents!, [a, c], false)).toEqual([]);
    expect(wantedFiles(contents!, [b], true)).toBeNull();
    expect(wantedFiles({ ...contents!, total: 4 }, [a], false)).toBeUndefined();
    expect(wantedFiles({ ...contents!, state: "reading" }, [a], false)).toBeUndefined();
  });

  test("says what is the matter", () => {
    const note = (r: Read | null, readOnly = false) =>
      renderToStaticMarkup(
        <I18nProvider i18n={i18n}>
          <table>
            <tbody>
              <ArchiveNote row={{ kind: "note", id: "n", archive: subs.archive!, depth: 1, read: r }} readOnly={readOnly} onAll={() => {}} onPassword={() => {}} />
            </tbody>
          </table>
        </I18nProvider>,
      );
    expect(note(null)).toContain("Reading archive contents");
    expect(note(read([], { needsPassword: true }))).toContain('type="password"');
    expect(note(read([], { needsPassword: true }), true)).not.toContain('type="password"');
    // In the page's language where the code says it, else the server's own words.
    expect(note(read([], { state: "failed", problem: "x", code: "file_stopped" }))).toContain("the torrent is paused");
    expect(note(read([], { state: "failed", problem: "bad header", code: "archive_failed" }))).toContain("bad header");
    expect(note(read([inner(0, "a")], { total: 900 }))).toContain("List all");
    expect(note(read([]))).toContain("It is empty.");
  });
});

test("a file in an archive is read by its number there", () => {
  expect(innerFile("t", 2, inner(5, "a/b.mkv", { progress: 0.5, seekable: false }))).toEqual({
    torrentId: "t",
    index: 2,
    number: 5,
    path: "a/b.mkv",
    length: 10,
    progress: 0.5,
    finished: false,
    seekable: false,
  });
});
