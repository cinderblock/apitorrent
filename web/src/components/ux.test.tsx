import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import type { View } from "../state/torrents";
import { ActiveFiltersBar, hasActiveFilters } from "./ActiveFiltersBar";
import { ConfirmRemove } from "./ConfirmRemove";
import { ShortcutsDialog } from "./ShortcutsDialog";
import { clearToasts, dismissToast, showToast, ToastHost } from "./Toast";

const noop = () => {};

const DEFAULT_VIEW: View = {
  filter: "all",
  label: null,
  group: null,
  tracker: null,
  search: "",
  sort: { key: "addedAt", descending: true },
};

describe("ActiveFiltersBar", () => {
  test("renders nothing when no filters are active", () => {
    expect(hasActiveFilters(DEFAULT_VIEW)).toBe(false);
    const html = renderToStaticMarkup(
      <ActiveFiltersBar
        view={DEFAULT_VIEW}
        shown={10}
        total={10}
        onClearFilter={noop}
        onClearLabel={noop}
        onClearGroup={noop}
        onClearTracker={noop}
        onClearSearch={noop}
        onClearAll={noop}
      />,
    );
    expect(html).toBe("");
  });

  test("renders chips, visible/total count, and Clear all when multiple filters are active", () => {
    const view: View = { ...DEFAULT_VIEW, filter: "downloading", label: "linux", tracker: "tracker.example", search: "iso" };
    expect(hasActiveFilters(view)).toBe(true);
    const html = renderToStaticMarkup(
      <ActiveFiltersBar
        view={view}
        shown={2}
        total={40}
        onClearFilter={noop}
        onClearLabel={noop}
        onClearGroup={noop}
        onClearTracker={noop}
        onClearSearch={noop}
        onClearAll={noop}
      />,
    );
    expect(html).toContain("Showing 2 of 40");
    expect(html).toContain("Downloading");
    expect(html).toContain("linux");
    expect(html).toContain("tracker.example");
    expect(html).toContain("iso");
    expect(html).toContain("Clear all");
  });

  test("renders exclusion chips and treats exclusion-only views as active", () => {
    const view: View = {
      ...DEFAULT_VIEW,
      excludeFilters: ["paused"],
      excludeTrackers: ["alpha.org", "beta.org"],
    };
    expect(hasActiveFilters(view)).toBe(true);
    const html = renderToStaticMarkup(
      <ActiveFiltersBar
        view={view}
        shown={8}
        total={12}
        onClearFilter={noop}
        onClearLabel={noop}
        onClearGroup={noop}
        onClearTracker={noop}
        onClearSearch={noop}
        onInvertFilter={noop}
        onInvertTracker={noop}
        onClearAll={noop}
      />,
    );
    expect(html).toContain("Showing 8 of 12");
    expect(html).toContain("filter-chip-excluded");
    expect(html).toContain("Not status:");
    expect(html).toContain("Paused");
    expect(html).toContain("Not tracker:");
    expect(html).toContain("alpha.org");
    expect(html).toContain("beta.org");
    expect(html).toContain("Clear all");
  });
});

describe("ConfirmRemove", () => {
  test("shows torrent names, overflow count, and total size", () => {
    const html = renderToStaticMarkup(
      <ConfirmRemove
        count={6}
        names={["A.iso", "B.iso", "C.iso", "D.iso", "E.iso", "F.iso"]}
        totalSize={5 * 1024 * 1024 * 1024}
        onConfirm={noop}
        onClose={noop}
      />,
    );
    expect(html).toContain("Remove these 6 torrents?");
    expect(html).toContain("A.iso");
    expect(html).toContain("D.iso");
    expect(html).not.toContain("E.iso");
    expect(html).toContain("…and 2 more");
    expect(html).toContain("5.00 GiB");
  });
});

describe("ShortcutsDialog", () => {
  test("hides write-only shortcuts for read-only users", () => {
    const rw = renderToStaticMarkup(<ShortcutsDialog mayWrite={true} onClose={noop} />);
    expect(rw).toContain("Pause or resume");
    expect(rw).toContain("Remove selected");

    const ro = renderToStaticMarkup(<ShortcutsDialog mayWrite={false} onClose={noop} />);
    expect(ro).not.toContain("Pause or resume");
    expect(ro).toContain("Focus torrent search");
    expect(ro).toContain("Alt+Click");
  });
});

describe("ToastHost", () => {
  test("displays and dismisses toasts", () => {
    clearToasts();
    expect(renderToStaticMarkup(<ToastHost />)).toBe("");
    const id = showToast("Copied magnet link", "ok", 0);
    const html = renderToStaticMarkup(<ToastHost />);
    expect(html).toContain("Copied magnet link");
    expect(html).toContain("toast-ok");
    dismissToast(id);
    expect(renderToStaticMarkup(<ToastHost />)).toBe("");
  });
});
