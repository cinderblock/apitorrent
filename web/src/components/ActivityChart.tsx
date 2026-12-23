import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import { formatTransferRate } from "../format";
import { formatNumber } from "../i18n/format";
import { chartHeightPixels, chartWindowShort, type ChartOptions } from "../state/chartOptions";
import { seriesPeak } from "../state/history";
import type { Point } from "./contextMenuModel";
import { BandwidthSparkline, SingleSparkline } from "./Sparkline";

/**
 * The session's speeds and connections, in the sidebar's footer. A click on the speeds opens
 * them in full; a right-click opens the chart's options.
 */
export function ActivityChart({
  options,
  paused,
  down,
  up,
  connectionsHistory,
  totalDown,
  totalUp,
  connections,
  onOpenSpeeds,
  onContextMenu,
}: {
  options: ChartOptions;
  /** The chart and its numbers stand still. */
  paused: boolean;
  down: readonly number[];
  up: readonly number[];
  connectionsHistory: readonly number[];
  totalDown: number;
  totalUp: number;
  connections: number | null;
  onOpenSpeeds?: () => void;
  onContextMenu?: (anchor: Point) => void;
}) {
  const heights = chartHeightPixels(options.height);
  const showBandwidth = options.showDownload || options.showUpload;
  const peakDown = options.showDownload ? seriesPeak(down) : 0;
  const peakUp = options.showUpload ? seriesPeak(up) : 0;
  const sharedPeak = Math.max(peakDown, peakUp);
  const peakConnections = seriesPeak(connectionsHistory);
  const span = chartWindowShort(options.windowSecs);
  const windowTag = options.scale === "log" ? tr`${span} · log` : span;
  const pausedBadge = paused && (
    <span className="spark-badge">
      <Trans>Paused</Trans>
    </span>
  );

  let bandwidthPeak = tr`Idle`;
  if (sharedPeak > 0) {
    bandwidthPeak =
      options.independentScale && options.showDownload && options.showUpload
        ? `↓ ${formatTransferRate(peakDown, options.unit)} · ↑ ${formatTransferRate(peakUp, options.unit)}`
        : tr`Peak ${{ value: formatTransferRate(sharedPeak, options.unit) }}`;
  }

  return (
    <div
      className={`sidebar-activity ${paused ? "sidebar-activity-paused" : ""}`}
      aria-label={tr`Transfer and connection activity`}
      onContextMenu={(e) => {
        if (e.shiftKey || !onContextMenu) return;
        e.preventDefault();
        e.stopPropagation();
        onContextMenu({ x: e.clientX, y: e.clientY });
      }}
    >
      {showBandwidth && (
        <button type="button" className="sidebar-activity-open" aria-haspopup="dialog" onClick={onOpenSpeeds}>
          <span className="sidebar-activity-row">
            {options.showDownload && <span className="spark-down-text">↓ {formatTransferRate(totalDown, options.unit)}</span>}
            {pausedBadge}
            {options.showUpload && <span className="spark-up-text">↑ {formatTransferRate(totalUp, options.unit)}</span>}
          </span>
          <BandwidthSparkline
            down={options.showDownload ? down : []}
            up={options.showUpload ? up : []}
            width={160}
            height={heights.bandwidth}
            scale={options.scale}
            independentScale={options.independentScale}
            filled={options.filled}
            smooth={options.smooth}
            showGrid={options.showGrid}
            className="sparkline-wide"
            label={tr`Session bandwidth. Open speeds and totals`}
          />
          {options.showGrid && (
            <span className="sidebar-activity-meta">
              <span>{windowTag}</span>
              <span>{bandwidthPeak}</span>
            </span>
          )}
        </button>
      )}
      {options.showConnections && (connections !== null || !showBandwidth) && (
        <>
          <div className={`sidebar-activity-row ${showBandwidth ? "sidebar-activity-conn" : ""}`}>
            <span className="muted">
              <Trans>Connections</Trans>
            </span>
            {!showBandwidth && pausedBadge}
            <span className="count">{connections ?? "–"}</span>
          </div>
          {connections !== null && (
            <SingleSparkline
              values={connectionsHistory}
              width={160}
              height={heights.connections}
              scale={options.scale}
              filled={options.filled}
              smooth={options.smooth}
              showGrid={options.showGrid}
              className="sparkline-wide"
              label={tr`Active connections`}
            />
          )}
          {connections !== null && options.showGrid && (
            <div className="sidebar-activity-meta">
              <span>{showBandwidth ? "" : windowTag}</span>
              <span>{peakConnections > 0 ? tr`Peak ${{ value: formatNumber(peakConnections) }}` : tr`Idle`}</span>
            </div>
          )}
        </>
      )}
    </div>
  );
}
