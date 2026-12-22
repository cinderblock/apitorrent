import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import { DEFAULT_CHART_OPTIONS, type ChartOptions } from "../state/chartOptions";
import { buildChartMenuEntries, buildChartMenuHeader, type ChartMenuState } from "./chartMenuModel";
import { ContextMenuPanel } from "./ContextMenu";
import type { ContextMenuAction, ContextMenuSubmenu } from "./contextMenuModel";

const noop = () => {};

function baseState(overrides: Partial<ChartMenuState> = {}): ChartMenuState {
  return {
    options: DEFAULT_CHART_OPTIONS,
    paused: false,
    hasHistory: true,
    peakDown: 10 * 1024 * 1024,
    peakUp: 2 * 1024 * 1024,
    peakConnections: 42,
    connectionsAvailable: true,
    ...overrides,
  };
}

describe("chartMenuModel", () => {
  test("buildChartMenuHeader summarizes window, scale, peak, and paused state", () => {
    expect(buildChartMenuHeader(baseState())).toEqual({
      title: "Activity chart",
      subtitle: "2m · Linear · Peak 10.0 MiB/s",
    });

    const pausedLog = buildChartMenuHeader(
      baseState({
        paused: true,
        options: { ...DEFAULT_CHART_OPTIONS, windowSecs: 900, scale: "log", unit: "bits" },
      }),
    );
    expect(pausedLog.subtitle).toBe("Paused · 15m · Log · Peak 83.9 Mbps");

    const connOnly = buildChartMenuHeader(
      baseState({
        options: { ...DEFAULT_CHART_OPTIONS, showDownload: false, showUpload: false, showConnections: true },
      }),
    );
    expect(connOnly.subtitle).toBe("2m · Linear · Peak 42 connections");
  });

  test("disables hiding the last active series, clear when empty, and reset when default", () => {
    const entries = buildChartMenuEntries(
      baseState({
        hasHistory: false,
        options: { ...DEFAULT_CHART_OPTIONS, showDownload: true, showUpload: false, showConnections: false },
      }),
      { onUpdate: noop, onTogglePause: noop, onClearHistory: noop, onReset: noop },
    );

    const byId = new Map(
      entries
        .filter((e): e is ContextMenuAction | ContextMenuSubmenu => e.kind === "action" || e.kind === "submenu")
        .map((e) => [e.id, e]),
    );

    expect((byId.get("chart-show-download") as ContextMenuAction).disabled).toBe(true);
    expect((byId.get("chart-show-upload") as ContextMenuAction).disabled).toBe(false);
    expect((byId.get("chart-clear") as ContextMenuAction).disabled).toBe(true);
    expect((byId.get("chart-reset") as ContextMenuAction).disabled).toBe(false);

    const scaleSub = byId.get("chart-scale") as ContextMenuSubmenu;
    const indep = scaleSub.items.find((i) => i.kind === "action" && i.id === "chart-scale-independent") as ContextMenuAction;
    expect(indep.disabled).toBe(true);
  });

  test("triggers update, pause, clear, and reset callbacks and renders submenu hints", () => {
    const patches: Array<Partial<ChartOptions>> = [];
    let pausedCount = 0;
    let clearedCount = 0;
    let resetCount = 0;

    const state = baseState({
      options: { ...DEFAULT_CHART_OPTIONS, windowSecs: 300, scale: "log", independentScale: true, height: "tall" },
    });
    const entries = buildChartMenuEntries(state, {
      onUpdate: (patch) => patches.push(patch),
      onTogglePause: () => pausedCount++,
      onClearHistory: () => clearedCount++,
      onReset: () => resetCount++,
    });

    const html = renderToStaticMarkup(
      <ContextMenuPanel
        anchor={{ x: 20, y: 400 }}
        ariaLabel="Activity chart options"
        header={buildChartMenuHeader(state)}
        entries={entries}
        onClose={noop}
      />,
    );
    expect(html).toContain("Activity chart");
    expect(html).toContain("5m");
    expect(html).toContain("Log · Split");
    expect(html).toContain("Tall");
    expect(html).toContain("Pause chart");
    expect(html).toContain("Clear chart history");
    expect(html).toContain("Reset chart options");

    const findAction = (id: string): ContextMenuAction => {
      for (const e of entries) {
        if (e.kind === "action" && e.id === id) return e;
        if (e.kind === "submenu") {
          const hit = e.items.find((i) => i.kind === "action" && i.id === id);
          if (hit && hit.kind === "action") return hit;
        }
      }
      throw new Error(`Missing action ${id}`);
    };

    findAction("chart-window-900").onSelect();
    findAction("chart-style-smooth").onSelect();
    findAction("chart-unit-bits").onSelect();
    findAction("chart-pause").onSelect();
    findAction("chart-clear").onSelect();
    findAction("chart-reset").onSelect();

    expect(patches).toEqual([{ windowSecs: 900 }, { smooth: true }, { unit: "bits" }]);
    expect(pausedCount).toBe(1);
    expect(clearedCount).toBe(1);
    expect(resetCount).toBe(1);
  });
});
