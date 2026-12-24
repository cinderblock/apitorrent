import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { TrashItem } from "../api/generated/TrashItem";
import { ConfirmRemoveView } from "../components/ConfirmRemove";
import { toTrashLabel, trashProblems, trashTotals, type TrashOffer } from "../components/trash";
import { TrashItems } from "./TrashCard";

const noop = () => {};

function item(id: number, patch: Partial<TrashItem> = {}): TrashItem {
  return {
    id,
    name: `Show ${id}`,
    reason: "torrentRemoved",
    space: 1,
    from: "/srv/downloads",
    folders: [],
    files: 2,
    bytes: 1024,
    frees: 1024,
    trashedAt: 0,
    expiresAt: null,
    ...patch,
  };
}

describe("the remove dialog", () => {
  const render = (offer: TrashOffer | undefined, startWithFiles = true) =>
    renderToStaticMarkup(<ConfirmRemoveView count={1} offer={offer} startWithFiles={startWithFiles} onConfirm={noop} onClose={noop} />);
  /** Whether each of the two ways is picked: the trash, and deleting for good. */
  const picked = (html: string) => [...html.matchAll(/aria-checked="(true|false)"/g)].map((m) => m[1] === "true");

  test("keeps the files unless told otherwise", () => {
    const html = render({ byDefault: true, system: false }, false);
    expect(html).not.toContain("radiogroup");
    expect(html).toContain(">Remove<");
  });

  test("offers the trash, and starts from the server's default", () => {
    const trash = render({ byDefault: true, system: false });
    expect(picked(trash)).toEqual([true, false]);
    expect(trash).toContain("Remove and move files to trash");
    expect(trash).not.toContain('class="danger"');
    const forGood = render({ byDefault: false, system: false });
    expect(picked(forGood)).toEqual([false, true]);
    expect(forGood).toContain('class="danger"');
  });

  test("a server without a trash deletes for good, and says so", () => {
    const html = render(null);
    expect(html).not.toContain("radiogroup");
    expect(html).toContain("Remove and delete files");
  });

  test("waits for the server to say which it has", () => {
    expect(render(undefined)).toContain("disabled");
    expect(render(undefined, false)).not.toContain("disabled");
  });
});

describe("the trash", () => {
  test("is named as the system names it", () => {
    expect(toTrashLabel(true, "Mozilla/5.0 (Windows NT 10.0)")).toBe("Move to Recycle Bin");
    expect(toTrashLabel(true, "Mozilla/5.0 (Macintosh)")).toBe("Move to trash");
    expect(toTrashLabel(false, "Mozilla/5.0 (Windows NT 10.0)")).toBe("Move to trash");
  });

  test("sums what is in it", () => {
    expect(trashTotals([item(1), item(2, { files: 1, bytes: 10, frees: 0 })])).toEqual({ files: 3, bytes: 1034, frees: 1024 });
  });

  test("names the first problem and counts the rest", () => {
    const report = (problems: string[]) => ({ files: 0, bytes: 0, problems });
    expect(trashProblems(report([]))).toBeNull();
    expect(trashProblems(report(["a: in use"]))).toBe("a: in use");
    expect(trashProblems(report(["a: in use", "b", "c"]))).toBe("a: in use (and 2 more problems)");
  });

  test("lists items, and what deleting them frees when that is less", () => {
    const render = (items: TrashItem[]) => renderToStaticMarkup(<TrashItems items={items} busy={false} onPutBack={noop} onDelete={noop} />);
    expect(render([])).toContain("The trash is empty.");
    const all = render([item(1), item(2)]);
    expect(all).toContain("4 files in the trash, 2.00 KiB");
    expect(all).not.toContain("Deleting them frees");
    expect(all).toContain("Show 1");
    expect(all).toContain("/srv/downloads");
    expect(all).not.toContain("deleted for good after");
    expect(render([item(1, { frees: 0, expiresAt: 5 })])).toContain("Deleting them frees");
  });
});
