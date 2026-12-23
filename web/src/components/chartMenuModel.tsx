import { plural, t } from "@lingui/core/macro";

import { formatTransferRate } from "../format";
import {
  CHART_HEIGHTS,
  CHART_WINDOWS,
  chartWindowLabel,
  chartWindowShort,
  isDefaultChartOptions,
  type ChartOptions,
} from "../state/chartOptions";
import type { ContextMenuEntry, ContextMenuHeader } from "./contextMenuModel";
import {
  IconActivity,
  IconClock,
  IconHeight,
  IconPause,
  IconPlay,
  IconRefresh,
  IconSliders,
  IconTrash,
} from "./Icons";

export interface ChartMenuState {
  options: ChartOptions;
  paused: boolean;
  hasHistory: boolean;
  peakDown: number;
  peakUp: number;
  peakConnections: number;
  connectionsAvailable: boolean;
}

export interface ChartMenuActions {
  onUpdate: (patch: Partial<ChartOptions>) => void;
  onTogglePause: () => void;
  onClearHistory: () => void;
  onReset: () => void;
}

function scaleName(scale: ChartOptions["scale"]): string {
  return scale === "log" ? t({ message: "Log", context: "logarithmic scale" }) : t({ message: "Linear", context: "chart scale" });
}

export function buildChartMenuHeader(state: ChartMenuState): ContextMenuHeader {
  const { options, paused, peakDown, peakUp, peakConnections, connectionsAvailable } = state;
  const parts: string[] = [];
  if (paused) parts.push(t`Paused`);
  parts.push(chartWindowShort(options.windowSecs));
  parts.push(scaleName(options.scale));

  const shownPeakRate = Math.max(options.showDownload ? peakDown : 0, options.showUpload ? peakUp : 0);
  if (shownPeakRate > 0) {
    parts.push(t`Peak ${{ value: formatTransferRate(shownPeakRate, options.unit) }}`);
  } else if (options.showConnections && connectionsAvailable && peakConnections > 0) {
    parts.push(plural({ count: peakConnections }, { one: "Peak # connection", other: "Peak # connections" }));
  }

  return {
    title: t`Activity chart`,
    subtitle: parts.join(" · "),
  };
}

export function buildChartMenuEntries(state: ChartMenuState, actions: ChartMenuActions): ContextMenuEntry[] {
  const { options, paused, hasHistory, connectionsAvailable } = state;

  // Count how many active series are currently shown so the user can't hide the last one.
  const activeSeriesCount =
    (options.showDownload ? 1 : 0) +
    (options.showUpload ? 1 : 0) +
    (options.showConnections && connectionsAvailable ? 1 : 0);

  const scale = scaleName(options.scale);
  const scaleHint = options.independentScale && options.showDownload && options.showUpload ? t`${scale} · Split` : scale;
  const heightLabel = CHART_HEIGHTS.find((h) => h.id === options.height)?.label;

  return [
    { kind: "label", text: t`Show` },
    {
      kind: "action",
      id: "chart-show-download",
      label: t`Download`,
      checked: options.showDownload,
      disabled: options.showDownload && activeSeriesCount <= 1,
      onSelect: () => actions.onUpdate({ showDownload: !options.showDownload }),
    },
    {
      kind: "action",
      id: "chart-show-upload",
      label: t`Upload`,
      checked: options.showUpload,
      disabled: options.showUpload && activeSeriesCount <= 1,
      onSelect: () => actions.onUpdate({ showUpload: !options.showUpload }),
    },
    {
      kind: "action",
      id: "chart-show-connections",
      label: t`Connections`,
      checked: options.showConnections,
      disabled: options.showConnections && activeSeriesCount <= 1,
      onSelect: () => actions.onUpdate({ showConnections: !options.showConnections }),
    },
    { kind: "separator" },
    {
      kind: "submenu",
      id: "chart-window",
      label: t`Time window`,
      icon: <IconClock size={14} />,
      hint: chartWindowShort(options.windowSecs),
      items: CHART_WINDOWS.map((secs) => ({
        kind: "action",
        id: `chart-window-${secs}`,
        label: chartWindowLabel(secs),
        checked: options.windowSecs === secs,
        onSelect: () => actions.onUpdate({ windowSecs: secs }),
      })),
    },
    {
      kind: "submenu",
      id: "chart-scale",
      label: t`Scale`,
      icon: <IconActivity size={14} />,
      hint: scaleHint,
      items: [
        {
          kind: "action",
          id: "chart-scale-linear",
          label: scaleName("linear"),
          checked: options.scale === "linear",
          onSelect: () => actions.onUpdate({ scale: "linear" }),
        },
        {
          kind: "action",
          id: "chart-scale-log",
          label: t`Logarithmic`,
          checked: options.scale === "log",
          onSelect: () => actions.onUpdate({ scale: "log" }),
        },
        { kind: "separator" },
        {
          kind: "action",
          id: "chart-scale-independent",
          label: t`Separate scales for download and upload`,
          checked: options.independentScale,
          disabled: !(options.showDownload && options.showUpload),
          onSelect: () => actions.onUpdate({ independentScale: !options.independentScale }),
        },
      ],
    },
    {
      kind: "submenu",
      id: "chart-height",
      label: t`Chart height`,
      icon: <IconHeight size={14} />,
      hint: heightLabel,
      items: CHART_HEIGHTS.map((h) => ({
        kind: "action",
        id: `chart-height-${h.id}`,
        label: h.label,
        checked: options.height === h.id,
        onSelect: () => actions.onUpdate({ height: h.id }),
      })),
    },
    {
      kind: "submenu",
      id: "chart-style",
      label: t`Display`,
      icon: <IconSliders size={14} />,
      items: [
        { kind: "label", text: t`Style` },
        {
          kind: "action",
          id: "chart-style-filled",
          label: t`Filled area`,
          checked: options.filled,
          onSelect: () => actions.onUpdate({ filled: !options.filled }),
        },
        {
          kind: "action",
          id: "chart-style-smooth",
          label: t`Smooth curves`,
          checked: options.smooth,
          onSelect: () => actions.onUpdate({ smooth: !options.smooth }),
        },
        {
          kind: "action",
          id: "chart-style-grid",
          label: t`Grid and peak`,
          checked: options.showGrid,
          onSelect: () => actions.onUpdate({ showGrid: !options.showGrid }),
        },
        { kind: "separator" },
        { kind: "label", text: t`Speed units` },
        {
          kind: "action",
          id: "chart-unit-bytes",
          label: t`Bytes/s (MiB/s)`,
          checked: options.unit === "bytes",
          onSelect: () => actions.onUpdate({ unit: "bytes" }),
        },
        {
          kind: "action",
          id: "chart-unit-bits",
          label: t`Bits/s (Mbps)`,
          checked: options.unit === "bits",
          onSelect: () => actions.onUpdate({ unit: "bits" }),
        },
      ],
    },
    { kind: "separator" },
    {
      kind: "action",
      id: "chart-pause",
      label: paused ? t`Resume chart` : t`Pause chart`,
      icon: paused ? <IconPlay size={14} /> : <IconPause size={14} />,
      onSelect: actions.onTogglePause,
    },
    {
      kind: "action",
      id: "chart-clear",
      label: t`Clear chart history`,
      icon: <IconTrash size={14} />,
      disabled: !hasHistory,
      onSelect: actions.onClearHistory,
    },
    {
      kind: "action",
      id: "chart-reset",
      label: t`Reset chart options`,
      icon: <IconRefresh size={14} />,
      disabled: isDefaultChartOptions(options),
      onSelect: actions.onReset,
    },
  ];
}
