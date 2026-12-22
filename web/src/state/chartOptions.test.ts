import { describe, expect, test } from "bun:test";

import {
  chartHeightPixels,
  chartWindowShort,
  DEFAULT_CHART_OPTIONS,
  isDefaultChartOptions,
  normalizeChartOptions,
  parseChartOptions,
} from "./chartOptions";

describe("chartOptions", () => {
  test("parseChartOptions falls back to defaults for empty or malformed values", () => {
    expect(parseChartOptions(null)).toEqual(DEFAULT_CHART_OPTIONS);
    expect(parseChartOptions("")).toEqual(DEFAULT_CHART_OPTIONS);
    expect(parseChartOptions("{bad json")).toEqual(DEFAULT_CHART_OPTIONS);
    expect(parseChartOptions("[]")).toEqual(DEFAULT_CHART_OPTIONS);
    expect(parseChartOptions('{"windowSecs":999,"scale":"exp","height":"huge","unit":"foo"}')).toEqual(
      DEFAULT_CHART_OPTIONS,
    );
  });

  test("parseChartOptions restores valid persisted options", () => {
    const saved = JSON.stringify({
      windowSecs: 900,
      scale: "log",
      independentScale: true,
      showDownload: true,
      showUpload: false,
      showConnections: false,
      filled: false,
      smooth: true,
      showGrid: true,
      height: "tall",
      unit: "bits",
    });
    const parsed = parseChartOptions(saved);
    expect(parsed).toEqual({
      windowSecs: 900,
      scale: "log",
      independentScale: true,
      showDownload: true,
      showUpload: false,
      showConnections: false,
      filled: false,
      smooth: true,
      showGrid: true,
      height: "tall",
      unit: "bits",
    });
    expect(isDefaultChartOptions(parsed)).toBe(false);
  });

  test("normalizeChartOptions keeps download visible if all series are turned off", () => {
    const normalized = normalizeChartOptions({
      showDownload: false,
      showUpload: false,
      showConnections: false,
    });
    expect(normalized.showDownload).toBe(true);
    expect(normalized.showUpload).toBe(false);
    expect(normalized.showConnections).toBe(false);
  });

  test("isDefaultChartOptions, chartWindowShort, and chartHeightPixels", () => {
    expect(isDefaultChartOptions(DEFAULT_CHART_OPTIONS)).toBe(true);
    expect(isDefaultChartOptions({ ...DEFAULT_CHART_OPTIONS, smooth: true })).toBe(false);
    expect(chartWindowShort(60)).toBe("1m");
    expect(chartWindowShort(900)).toBe("15m");
    expect(chartWindowShort(1800)).toBe("30m");
    expect(chartHeightPixels("compact")).toEqual({ bandwidth: 28, connections: 18 });
    expect(chartHeightPixels("medium")).toEqual({ bandwidth: 48, connections: 28 });
    expect(chartHeightPixels("tall")).toEqual({ bandwidth: 76, connections: 40 });
  });
});
