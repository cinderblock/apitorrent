import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { Leftovers } from "../api/generated/Leftovers";
import { groupLeftovers, insideGroup, pick, sizeOf } from "./leftovers";
import { LeftoversView } from "./LeftoversCard";

const file = (path: string, bytes = 10) => ({ path, bytes, modifiedAt: 0 });
const noop = () => {};

describe("grouping", () => {
  test("by what is directly in a storage folder, the biggest first", () => {
    const files = [file("/srv/dl/Show/a", 5), file("/srv/dl/Show/x/b", 6), file("/srv/dl/single", 3), file("/mnt/two/Film/a", 50)];
    const groups = groupLeftovers(files, ["/srv/dl", "/mnt/two/"]);
    expect(groups.map((g) => [g.path, g.name, g.folder, g.bytes, g.files.length])).toEqual([
      ["/mnt/two/Film", "Film", "/mnt/two/", 50, 1],
      ["/srv/dl/Show", "Show", "/srv/dl", 11, 2],
      ["/srv/dl/single", "single", "/srv/dl", 3, 1],
    ]);
    expect(insideGroup(files[1]!, groups[1]!)).toBe("x/b");
    expect(insideGroup(files[2]!, groups[2]!)).toBeNull();
  });

  test("Windows paths, and a folder whose name starts like another", () => {
    const groups = groupLeftovers([file("D:\\dl\\Show\\a"), file("D:\\dl2\\b")], ["D:\\dl", "D:\\dl2"]);
    expect(groups.map((g) => g.path)).toEqual(["D:\\dl\\Show", "D:\\dl2\\b"]);
  });

  test("picking adds and removes files", () => {
    const files = [file("/a/1", 1), file("/a/2", 2), file("/a/3", 4)];
    const two = pick(new Set(), files.slice(0, 2), true);
    expect(sizeOf(two, files)).toBe(3);
    expect([...pick(two, [files[0]!], false)]).toEqual(["/a/2"]);
  });
});

describe("the card", () => {
  const done: Leftovers = {
    state: "done",
    finishedAt: 0,
    error: null,
    folders: ["/srv/dl"],
    seen: 9,
    files: [file("/srv/dl/Show/a", 1024)],
    found: 1,
    foundBytes: 1024,
    notes: ["1 file that changed in the last hour is left out."],
  };
  const render = (last: Leftovers | null) =>
    renderToStaticMarkup(<LeftoversView last={last} error={null} busy={false} system={false} onLook={noop} onTrash={noop} />);

  test("nothing is picked at first, so nothing can go yet", () => {
    const html = render(done);
    expect(html).toContain("1 file, 1.00 KiB");
    expect(html).toContain("Show");
    expect(html).toContain("is left out.");
    expect(html).not.toContain("checked=");
    expect(html).toMatch(/<button[^>]*disabled=""[^>]*>Move to trash/);
    expect(html).toContain("Nothing selected");
  });

  test("says when more were found than are listed, and when there are none", () => {
    expect(render(done)).not.toContain("Only the biggest");
    expect(render({ ...done, found: 5 })).toContain("Only the biggest 1 are listed.");
    expect(render({ ...done, files: [], found: 0, foundBytes: 0 })).toContain("No files without a torrent were found.");
  });

  test("shows how far it is, and why it failed", () => {
    const html = render({ ...done, state: "looking", files: [], found: 0, seen: 1200 });
    expect(html).toContain("1,200 files so far");
    expect(render({ ...done, state: "failed", error: "it broke", files: [], found: 0 })).toContain("it broke");
    expect(render(null)).toContain("Look for files");
  });
});
