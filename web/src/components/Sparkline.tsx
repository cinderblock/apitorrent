/**
 * Lightweight inline SVG sparklines for live bandwidth and connection trends.
 * Zero external charting libraries; uses CSS theme tokens (`--accent`, `--ok`).
 */

interface DualSparklineProps {
  /** Download samples (oldest first). */
  down: readonly number[];
  /** Upload samples (oldest first). */
  up: readonly number[];
  width?: number;
  height?: number;
  className?: string;
  label?: string;
}

function buildPoints(values: readonly number[], width: number, height: number, max: number, pad: number): string {
  const n = values.length;
  if (n === 0) return "";
  const usableH = height - pad * 2;
  if (n === 1) {
    const y = pad + usableH * (1 - values[0]! / max);
    return `0,${y.toFixed(1)} ${width},${y.toFixed(1)}`;
  }
  const step = width / (n - 1);
  return values
    .map((v, i) => {
      const x = i * step;
      const y = pad + usableH * (1 - Math.min(1, v / max));
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
}

function buildArea(points: string, width: number, height: number): string {
  if (!points) return "";
  // oxlint-disable-next-line lingui/no-unlocalized-strings -- an SVG path
  return `M 0,${height} L ${points.replace(/ /g, " L ")} L ${width},${height} Z`;
}

/** Dual-series bandwidth sparkline (download in `--accent`, upload in `--ok`). */
export function BandwidthSparkline({ down, up, width = 72, height = 18, className = "", label }: DualSparklineProps) {
  let max = 0;
  for (const v of down) if (v > max) max = v;
  for (const v of up) if (v > max) max = v;
  const hasActivity = max > 0;
  const scale = max > 0 ? max : 1;
  const pad = 1.5;
  const downPts = hasActivity ? buildPoints(down, width, height, scale, pad) : "";
  const upPts = hasActivity ? buildPoints(up, width, height, scale, pad) : "";

  return (
    <svg
      className={`sparkline ${className}`}
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      {!hasActivity ? (
        <line className="spark-idle" x1="0" y1={height - pad} x2={width} y2={height - pad} />
      ) : (
        <>
          {down.some((v) => v > 0) && (
            <>
              <path className="spark-area-down" d={buildArea(downPts, width, height)} />
              <polyline className="spark-line-down" points={downPts} />
            </>
          )}
          {up.some((v) => v > 0) && (
            <>
              <path className="spark-area-up" d={buildArea(upPts, width, height)} />
              <polyline className="spark-line-up" points={upPts} />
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
}

/** Single-series sparkline (e.g., active peer connections). */
export function SingleSparkline({ values, width = 160, height = 24, className = "", label }: SingleSparklineProps) {
  let max = 0;
  for (const v of values) if (v > max) max = v;
  const hasData = max > 0;
  const pad = 1.5;
  const pts = hasData ? buildPoints(values, width, height, max, pad) : "";
  return (
    <svg
      className={`sparkline ${className}`}
      viewBox={`0 0 ${width} ${height}`}
      preserveAspectRatio="none"
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    >
      {!hasData ? (
        <line className="spark-idle" x1="0" y1={height - pad} x2={width} y2={height - pad} />
      ) : (
        <>
          <path className="spark-area-conn" d={buildArea(pts, width, height)} />
          <polyline className="spark-line-conn" points={pts} />
        </>
      )}
    </svg>
  );
}
