// Per-device display preferences for the live activity chart in the sidebar.
// Persisted in localStorage like theme, details mode, and selection style.

import { plural, t } from "@lingui/core/macro";
import { useSyncExternalStore } from "react";

import { formatEta } from "../format";

export type ChartWindow = 60 | 120 | 300 | 900 | 1800;
export type ChartScale = "linear" | "log";
export type ChartHeight = "compact" | "medium" | "tall";
export type RateUnit = "bytes" | "bits";

export interface ChartOptions {
  /** Visible time span in seconds (1m, 2m, 5m, 15m, 30m). */
  windowSecs: ChartWindow;
  /** Y-axis scaling mode. */
  scale: ChartScale;
  /** Scale download and upload against their own peaks instead of sharing one axis. */
  independentScale: boolean;
  /** Show download rate and series. */
  showDownload: boolean;
  /** Show upload rate and series. */
  showUpload: boolean;
  /** Show active peer connections chart. */
  showConnections: boolean;
  /** Fill area beneath lines. */
  filled: boolean;
  /** Render monotone smooth curves instead of straight segments. */
  smooth: boolean;
  /** Show horizontal reference gridlines and peak readout. */
  showGrid: boolean;
  /** Chart vertical size preset. */
  height: ChartHeight;
  /** Display bandwidth rates in bytes/s (MiB/s) or bits/s (Mbps). */
  unit: RateUnit;
}

export const CHART_OPTIONS_KEY = "apitorrent.chartOptions";

export const CHART_WINDOWS: readonly ChartWindow[] = [60, 120, 300, 900, 1800];

/** A time span in full: `5 minutes`. */
export function chartWindowLabel(secs: ChartWindow): string {
  return plural({ minutes: secs / 60 }, { one: "# minute", other: "# minutes" });
}

/** A time span in short: `5m`. */
export function chartWindowShort(secs: ChartWindow): string {
  return formatEta(secs);
}

export const CHART_HEIGHTS: readonly { id: ChartHeight; label: string; bandwidth: number; connections: number }[] = [
  { id: "compact", label: t({ message: "Compact", context: "chart height" }), bandwidth: 28, connections: 18 },
  { id: "medium", label: t({ message: "Medium", context: "chart height" }), bandwidth: 48, connections: 28 },
  { id: "tall", label: t({ message: "Tall", context: "chart height" }), bandwidth: 76, connections: 40 },
];

export const DEFAULT_CHART_OPTIONS: ChartOptions = {
  windowSecs: 120,
  scale: "linear",
  independentScale: false,
  showDownload: true,
  showUpload: true,
  showConnections: true,
  filled: true,
  smooth: false,
  showGrid: false,
  height: "compact",
  unit: "bytes",
};

const VALID_WINDOWS = new Set<number>(CHART_WINDOWS);
const VALID_HEIGHTS = new Set<string>(CHART_HEIGHTS.map((h) => h.id));

/** Ensure at least one chart series stays visible so the widget remains interactive. */
export function normalizeChartOptions(raw: Partial<ChartOptions>): ChartOptions {
  const windowSecs: ChartWindow =
    typeof raw.windowSecs === "number" && VALID_WINDOWS.has(raw.windowSecs)
      ? (raw.windowSecs as ChartWindow)
      : DEFAULT_CHART_OPTIONS.windowSecs;
  const scale: ChartScale = raw.scale === "log" ? "log" : "linear";
  const height: ChartHeight =
    typeof raw.height === "string" && VALID_HEIGHTS.has(raw.height)
      ? (raw.height as ChartHeight)
      : DEFAULT_CHART_OPTIONS.height;
  const unit: RateUnit = raw.unit === "bits" ? "bits" : "bytes";

  let showDownload = typeof raw.showDownload === "boolean" ? raw.showDownload : DEFAULT_CHART_OPTIONS.showDownload;
  const showUpload = typeof raw.showUpload === "boolean" ? raw.showUpload : DEFAULT_CHART_OPTIONS.showUpload;
  const showConnections =
    typeof raw.showConnections === "boolean" ? raw.showConnections : DEFAULT_CHART_OPTIONS.showConnections;

  if (!showDownload && !showUpload && !showConnections) {
    showDownload = true;
  }

  return {
    windowSecs,
    scale,
    independentScale:
      typeof raw.independentScale === "boolean" ? raw.independentScale : DEFAULT_CHART_OPTIONS.independentScale,
    showDownload,
    showUpload,
    showConnections,
    filled: typeof raw.filled === "boolean" ? raw.filled : DEFAULT_CHART_OPTIONS.filled,
    smooth: typeof raw.smooth === "boolean" ? raw.smooth : DEFAULT_CHART_OPTIONS.smooth,
    showGrid: typeof raw.showGrid === "boolean" ? raw.showGrid : DEFAULT_CHART_OPTIONS.showGrid,
    height,
    unit,
  };
}

export function parseChartOptions(raw: string | null | undefined): ChartOptions {
  if (!raw) return DEFAULT_CHART_OPTIONS;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return DEFAULT_CHART_OPTIONS;
    return normalizeChartOptions(parsed as Partial<ChartOptions>);
  } catch {
    return DEFAULT_CHART_OPTIONS;
  }
}

export function isDefaultChartOptions(opts: ChartOptions): boolean {
  return (
    opts.windowSecs === DEFAULT_CHART_OPTIONS.windowSecs &&
    opts.scale === DEFAULT_CHART_OPTIONS.scale &&
    opts.independentScale === DEFAULT_CHART_OPTIONS.independentScale &&
    opts.showDownload === DEFAULT_CHART_OPTIONS.showDownload &&
    opts.showUpload === DEFAULT_CHART_OPTIONS.showUpload &&
    opts.showConnections === DEFAULT_CHART_OPTIONS.showConnections &&
    opts.filled === DEFAULT_CHART_OPTIONS.filled &&
    opts.smooth === DEFAULT_CHART_OPTIONS.smooth &&
    opts.showGrid === DEFAULT_CHART_OPTIONS.showGrid &&
    opts.height === DEFAULT_CHART_OPTIONS.height &&
    opts.unit === DEFAULT_CHART_OPTIONS.unit
  );
}

export function chartHeightPixels(height: ChartHeight): { bandwidth: number; connections: number } {
  const preset = CHART_HEIGHTS.find((h) => h.id === height) ?? CHART_HEIGHTS[0]!;
  return { bandwidth: preset.bandwidth, connections: preset.connections };
}

function load(): ChartOptions {
  try {
    return parseChartOptions(localStorage.getItem(CHART_OPTIONS_KEY));
  } catch {
    return DEFAULT_CHART_OPTIONS;
  }
}

let current: ChartOptions = load();
const listeners = new Set<() => void>();

export function setChartOptions(next: ChartOptions): void {
  current = normalizeChartOptions(next);
  try {
    if (isDefaultChartOptions(current)) localStorage.removeItem(CHART_OPTIONS_KEY);
    else localStorage.setItem(CHART_OPTIONS_KEY, JSON.stringify(current));
  } catch {
    // Storage blocked: keep the choice for this session only.
  }
  for (const l of listeners) l();
}

export function updateChartOptions(patch: Partial<ChartOptions>): void {
  setChartOptions({ ...current, ...patch });
}

export function resetChartOptions(): void {
  setChartOptions(DEFAULT_CHART_OPTIONS);
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

export function useChartOptions(): ChartOptions {
  return useSyncExternalStore(subscribe, () => current);
}
