/**
 * Lightweight inline SVG sparklines for live bandwidth and connection trends.
 * Zero external charting libraries; uses CSS theme tokens (`--accent`, `--ok`).
 */

/* oxlint-disable lingui/no-unlocalized-strings -- SVG paths */

import type { ChartScale } from "../state/chartOptions";
import { seriesPeak } from "../state/history";

export interface SparkPoint {
  x: number;
  y: number;
}

/** Normalize a non-negative value into [0, 1] under linear or logarithmic scaling. */
export function normalizeValue(value: number, max: number, scale: ChartScale, logFloor: number): number {
  if (max <= 0 || value <= 0) return 0;
  const clamped = Math.min(max, value);
  if (scale === "log") {
    const base = Math.min(logFloor, Math.max(1, max));
    const denom = Math.log1p(max / base);
    if (denom <= 0) return 0;
    return Math.min(1, Math.log1p(clamped / base) / denom);
  }
  return Math.min(1, clamped / max);
}

/** Map a numeric series into SVG coordinates within `[pad, height - pad]`. */
export function buildCoords(
  values: readonly number[],
  width: number,
  height: number,
  max: number,
  pad: number,
  scale: ChartScale = "linear",
  logFloor = 1024,
): SparkPoint[] {
  const n = values.length;
  if (n === 0) return [];
  const usableH = height - pad * 2;
  if (n === 1) {
    const y = pad + usableH * (1 - normalizeValue(values[0]!, max, scale, logFloor));
    return [
      { x: 0, y },
      { x: width, y },
    ];
  }
  const step = width / (n - 1);
  return values.map((v, i) => ({
    x: i * step,
    y: pad + usableH * (1 - normalizeValue(v, max, scale, logFloor)),
  }));
}

/**
 * Build an SVG path string for `pts`.
 * When `smooth` is true, uses Fritsch-Carlson monotone cubic Hermite interpolation so
 * curves remain smooth without ever overshooting below zero or above the peak.
 */
export function buildLinePath(pts: readonly SparkPoint[], smooth = false): string {
  const n = pts.length;
  if (n === 0) return "";
  if (n === 1) return `M ${pts[0]!.x.toFixed(1)},${pts[0]!.y.toFixed(1)}`;
  if (!smooth || n === 2) {
    return pts
      .map((p, i) => `${i === 0 ? "M" : "L"} ${p.x.toFixed(1)},${p.y.toFixed(1)}`)
      .join(" ");
  }

  const dx = new Array<number>(n - 1);
  const d = new Array<number>(n - 1);
  for (let i = 0; i < n - 1; i++) {
    const h = pts[i + 1]!.x - pts[i]!.x;
    dx[i] = h;
    d[i] = h === 0 ? 0 : (pts[i + 1]!.y - pts[i]!.y) / h;
  }

  const m = new Array<number>(n);
  m[0] = d[0]!;
  m[n - 1] = d[n - 2]!;
  for (let i = 1; i < n - 1; i++) {
    const d0 = d[i - 1]!;
    const d1 = d[i]!;
    if (d0 === 0 || d1 === 0 || (d0 > 0) !== (d1 > 0)) {
      m[i] = 0;
    } else {
      m[i] = (d0 + d1) / 2;
    }
  }

  // Fritsch-Carlson monotonicity constraint to prevent overshoot.
  for (let i = 0; i < n - 1; i++) {
    const di = d[i]!;
    if (di === 0) {
      m[i] = 0;
      m[i + 1] = 0;
    } else {
      const a = m[i]! / di;
      const b = m[i + 1]! / di;
      const h = Math.hypot(a, b);
      if (h > 3) {
        const t = 3 / h;
        m[i] = t * a * di;
        m[i + 1] = t * b * di;
      }
    }
  }

  const parts: string[] = [`M ${pts[0]!.x.toFixed(1)},${pts[0]!.y.toFixed(1)}`];
  for (let i = 0; i < n - 1; i++) {
    const p0 = pts[i]!;
    const p1 = pts[i + 1]!;
    const h = dx[i]!;
    const c1x = p0.x + h / 3;
    const c1y = p0.y + (m[i]! * h) / 3;
    const c2x = p1.x - h / 3;
    const c2y = p1.y - (m[i + 1]! * h) / 3;
    parts.push(
      `C ${c1x.toFixed(1)},${c1y.toFixed(1)} ${c2x.toFixed(1)},${c2y.toFixed(1)} ${p1.x.toFixed(1)},${p1.y.toFixed(1)}`,
    );
  }
  return parts.join(" ");
}

/** Close a line path down to the chart baseline to form a filled area. */
export function buildAreaPath(linePath: string, pts: readonly SparkPoint[], height: number): string {
  if (!linePath || pts.length === 0) return "";
  const first = pts[0]!;
  const last = pts[pts.length - 1]!;
  const tail = linePath.replace(/^M\s+/, "L ");
  return `M ${first.x.toFixed(1)},${height} ${tail} L ${last.x.toFixed(1)},${height} Z`;
}

function GridLines({ width, height, pad }: { width: number; height: number; pad: number }) {
  const mid = height / 2;
  return (
    <g className="spark-grid" aria-hidden="true">
      <line x1="0" y1={pad} x2={width} y2={pad} />
      <line x1="0" y1={mid} x2={width} y2={mid} />
      <line x1="0" y1={height - pad} x2={width} y2={height - pad} />
    </g>
  );
}

interface DualSparklineProps {
  /** Download samples (oldest first). */
  down: readonly number[];
  /** Upload samples (oldest first). */
  up: readonly number[];
  width?: number;
  height?: number;
  className?: string;
  label?: string;
  scale?: ChartScale;
  independentScale?: boolean;
  filled?: boolean;
  smooth?: boolean;
  showGrid?: boolean;
}

/** Dual-series bandwidth sparkline (download in `--accent`, upload in `--ok`). */
export function BandwidthSparkline({
  down,
  up,
  width = 72,
  height = 18,
  className = "",
  label,
  scale = "linear",
  independentScale = false,
  filled = true,
  smooth = false,
  showGrid = false,
}: DualSparklineProps) {
  const downMax = seriesPeak(down);
  const upMax = seriesPeak(up);
  const sharedMax = Math.max(downMax, upMax);
  const hasActivity = sharedMax > 0;
  const pad = 1.5;

  const downScaleMax = independentScale ? downMax : sharedMax;
  const upScaleMax = independentScale ? upMax : sharedMax;

  const downCoords = downMax > 0 ? buildCoords(down, width, height, downScaleMax, pad, scale, 1024) : [];
  const upCoords = upMax > 0 ? buildCoords(up, width, height, upScaleMax, pad, scale, 1024) : [];
  const downLine = downCoords.length > 0 ? buildLinePath(downCoords, smooth) : "";
  const upLine = upCoords.length > 0 ? buildLinePath(upCoords, smooth) : "";

  return (
    <svg
      className={`sparkline ${className}`}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      {showGrid && <GridLines width={width} height={height} pad={pad} />}
      {!hasActivity ? (
        <line className="spark-idle" x1="0" y1={height - pad} x2={width} y2={height - pad} />
      ) : (
        <>
          {downLine && (
            <>
              {filled && <path className="spark-area-down" d={buildAreaPath(downLine, downCoords, height)} />}
              <path className="spark-line-down" d={downLine} />
            </>
          )}
          {upLine && (
            <>
              {filled && <path className="spark-area-up" d={buildAreaPath(upLine, upCoords, height)} />}
              <path className="spark-line-up" d={upLine} />
            </>
          )}
        </>
      )}
    </svg>
  );
}

interface SingleSparklineProps {
  values: readonly number[];
  width?: number;
  height?: number;
  className?: string;
  label?: string;
  scale?: ChartScale;
  filled?: boolean;
  smooth?: boolean;
  showGrid?: boolean;
}

/** Single-series sparkline (e.g., active peer connections). */
export function SingleSparkline({
  values,
  width = 160,
  height = 24,
  className = "",
  label,
  scale = "linear",
  filled = true,
  smooth = false,
  showGrid = false,
}: SingleSparklineProps) {
  const max = seriesPeak(values);
  const hasData = max > 0;
  const pad = 1.5;
  const coords = hasData ? buildCoords(values, width, height, max, pad, scale, 1) : [];
  const line = coords.length > 0 ? buildLinePath(coords, smooth) : "";
  return (
    <svg
      className={`sparkline ${className}`}
      height={height}
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      {showGrid && <GridLines width={width} height={height} pad={pad} />}
      {!hasData ? (
        <line className="spark-idle" x1="0" y1={height - pad} x2={width} y2={height - pad} />
      ) : (
        <>
          {filled && <path className="spark-area-conn" d={buildAreaPath(line, coords, height)} />}
          <path className="spark-line-conn" d={line} />
        </>
      )}
    </svg>
  );
}
