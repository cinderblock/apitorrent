import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { ContextMenuPanel } from "./ContextMenu";
import {
  clampMenuPosition,
  cleanEntries,
  firstEnabledIndex,
  lastEnabledIndex,
  nextEnabledIndex,
  shouldAllowNativeContextMenu,
  submenuPosition,
  type ContextMenuEntry,
} from "./contextMenuModel";

const noop = () => {};

describe("contextMenuModel", () => {
  test("cleanEntries removes leading, trailing, duplicate separators and empty submenus", () => {
    const raw: ContextMenuEntry[] = [
      { kind: "separator" },
      { kind: "action", id: "a", label: "First", onSelect: noop },
      { kind: "separator" },
      { kind: "separator" },
      { kind: "submenu", id: "empty", label: "Empty", items: [{ kind: "separator" }] },
      { kind: "separator" },
      { kind: "action", id: "b", label: "Second", onSelect: noop },
      { kind: "separator" },
    ];
    const cleaned = cleanEntries(raw);
    expect(cleaned.map((e) => (e.kind === "separator" ? "---" : e.kind === "label" ? e.text : e.id))).toEqual([
      "a",
      "---",
      "b",
    ]);
  });

  test("keyboard navigation skips separators, labels, and disabled items and wraps", () => {
    const entries: ContextMenuEntry[] = [
      { kind: "label", text: "Group" },
      { kind: "action", id: "a", label: "A", onSelect: noop },
      { kind: "action", id: "b", label: "B", disabled: true, onSelect: noop },
      { kind: "separator" },
      { kind: "submenu", id: "sub", label: "Sub", items: [{ kind: "action", id: "s1", label: "S1", onSelect: noop }] },
    ];
    expect(firstEnabledIndex(entries)).toBe(1);
    expect(lastEnabledIndex(entries)).toBe(4);
    expect(nextEnabledIndex(entries, -1, 1)).toBe(1);
    expect(nextEnabledIndex(entries, 1, 1)).toBe(4);
    expect(nextEnabledIndex(entries, 4, 1)).toBe(1);
    expect(nextEnabledIndex(entries, 1, -1)).toBe(4);
  });

  test("clampMenuPosition flips left and up near viewport edges and respects margin", () => {
    const vp = { width: 1000, height: 700 };
    const size = { width: 220, height: 300 };
    // Comfortable center position stays at cursor.
    expect(clampMenuPosition({ x: 100, y: 100 }, size, vp)).toEqual({ x: 100, y: 100 });
    // Near bottom-right flips to top-left of cursor.
    expect(clampMenuPosition({ x: 900, y: 600 }, size, vp)).toEqual({ x: 680, y: 300 });
    // Tiny viewport clamps to margin.
    expect(clampMenuPosition({ x: 50, y: 50 }, { width: 300, height: 300 }, { width: 250, height: 250 }, 8)).toEqual({
      x: 8,
      y: 8,
    });
  });

  test("submenuPosition opens right when room exists and flips left near right edge", () => {
    const vp = { width: 800, height: 600 };
    const sub = { width: 180, height: 140 };
    expect(submenuPosition({ left: 100, top: 80, right: 300, bottom: 108 }, sub, vp)).toEqual({ x: 298, y: 75 });
    expect(submenuPosition({ left: 560, top: 80, right: 760, bottom: 108 }, sub, vp)).toEqual({ x: 382, y: 75 });
  });

  test("shouldAllowNativeContextMenu keeps native menus for shift-click, selected text, and inputs", () => {
    expect(shouldAllowNativeContextMenu(null, true, "")).toBe(true);
    expect(shouldAllowNativeContextMenu(null, false, "some hash")).toBe(true);
    expect(shouldAllowNativeContextMenu(null, false, "   ")).toBe(false);
    const inputLike = { closest: (sel: string) => (sel.includes("input") ? ({} as Element) : null) } as unknown as Element;
    const divLike = { closest: () => null } as unknown as Element;
    expect(shouldAllowNativeContextMenu(inputLike, false, "")).toBe(true);
    expect(shouldAllowNativeContextMenu(divLike, false, "")).toBe(false);
  });
});

describe("ContextMenuPanel", () => {
  test("renders header, actions, shortcut badges, submenus, and danger styling", () => {
    const html = renderToStaticMarkup(
      <ContextMenuPanel
        anchor={{ x: 40, y: 60 }}
        ariaLabel="Torrent actions"
        header={{ title: "Ubuntu 24.04.iso", subtitle: "Seeding · 5.7 GiB" }}
        entries={[
          { kind: "action", id: "pause", label: "Pause", shortcut: "Space", onSelect: noop },
          {
            kind: "submenu",
            id: "copy",
            label: "Copy",
            items: [{ kind: "action", id: "copy-name", label: "Name", onSelect: noop }],
          },
          { kind: "separator" },
          { kind: "action", id: "remove", label: "Remove…", shortcut: "Del", danger: true, onSelect: noop },
        ]}
        onClose={noop}
      />,
    );
    expect(html).toContain('role="menu"');
    expect(html).toContain("Ubuntu 24.04.iso");
    expect(html).toContain("Seeding · 5.7 GiB");
    expect(html).toContain("Pause");
    expect(html).toContain("Space");
    expect(html).toContain("Copy");
    expect(html).toContain("ctx-item-danger");
    expect(html).toContain("Remove…");
  });
});
