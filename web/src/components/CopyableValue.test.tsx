import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import { CopyableValue, isElementFullySelected, selectElementContents } from "./CopyableValue";

describe("CopyableValue", () => {
  test("renders text and an accessible hover copy button", () => {
    const html = renderToStaticMarkup(<CopyableValue value="203.0.113.52" what="IPv4 address" />);
    expect(html).toContain("203.0.113.52");
    expect(html).toContain("copyable-mono");
    expect(html).toContain('aria-label="Copy IPv4 address"');
    expect(html).not.toContain("Open folder");
  });

  test("omits copy button when copyable={false} and respects mono={false}", () => {
    const html = renderToStaticMarkup(
      <CopyableValue value="/mnt/media" what="mount point" mono={false} copyable={false} />,
    );
    expect(html).toContain("/mnt/media");
    expect(html).not.toContain("copyable-mono");
    expect(html).not.toContain("copyable-actions");
  });

  test("does not render open-folder button outside the desktop app", () => {
    const html = renderToStaticMarkup(<CopyableValue value="/srv/torrents" what="folder path" openFolder />);
    expect(html).toContain('aria-label="Copy folder path"');
    expect(html).not.toContain('aria-label="Open folder"');
  });

  test("uses only phrasing elements so it is valid inside inline Tip bubbles", () => {
    const html = renderToStaticMarkup(<CopyableValue value="2001:db8:4b:4806::1" what="IPv6 address" />);
    expect(html).not.toMatch(/<(div|p)[\s>]/);
  });
});

describe("selection helpers", () => {
  test("isElementFullySelected matches only non-collapsed selections covering the whole node", () => {
    const node = { textContent: "203.0.113.7" } as unknown as Node;

    expect(isElementFullySelected(node, null)).toBe(false);
    expect(
      isElementFullySelected(node, {
        rangeCount: 1,
        isCollapsed: true,
        toString: () => "203.0.113.7",
        containsNode: () => true,
      } as unknown as Selection),
    ).toBe(false);
    expect(
      isElementFullySelected(node, {
        rangeCount: 1,
        isCollapsed: false,
        toString: () => "203",
        containsNode: () => true,
      } as unknown as Selection),
    ).toBe(false);
    expect(
      isElementFullySelected(node, {
        rangeCount: 1,
        isCollapsed: false,
        toString: () => "203.0.113.7",
        containsNode: () => true,
      } as unknown as Selection),
    ).toBe(true);
  });

  test("selectElementContents selects the full node contents into the selection", () => {
    const node = { textContent: "abc123" } as unknown as Node;
    const selectedNodes: Node[] = [];
    let removed = false;
    let addedRange: unknown = null;
    const fakeRange = {
      selectNodeContents(n: Node) {
        selectedNodes.push(n);
      },
    };
    const origDoc = globalThis.document;
    (globalThis as unknown as { document: unknown }).document = {
      createRange: () => fakeRange,
    };
    try {
      const sel = {
        removeAllRanges() {
          removed = true;
        },
        addRange(r: unknown) {
          addedRange = r;
        },
      } as unknown as Selection;
      expect(selectElementContents(node, sel)).toBe(true);
      expect(selectedNodes).toEqual([node]);
      expect(removed).toBe(true);
      expect(addedRange).toBe(fakeRange);
    } finally {
      (globalThis as unknown as { document: unknown }).document = origDoc;
    }
  });
});
