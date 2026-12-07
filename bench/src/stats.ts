// Summary statistics and the pre-registered comparison rule. Median, IQR, min-max and
// every point; no confidence intervals (false precision at five to seven rounds).

export interface Summary {
  n: number;
  median: number;
  q1: number;
  q3: number;
  iqr: number;
  min: number;
  max: number;
  /** IQR / median: above 0.10 the cell is investigated and rerun before publishing. */
  spread: number;
  points: number[];
}

/** Quantile by linear interpolation between order statistics (R type 7, numpy's default). */
export function quantile(sorted: number[], q: number): number {
  if (!sorted.length) return NaN;
  const pos = (sorted.length - 1) * q;
  const lo = Math.floor(pos);
  const hi = Math.ceil(pos);
  return sorted[lo]! + (sorted[hi]! - sorted[lo]!) * (pos - lo);
}

export function summarize(points: number[]): Summary {
  const s = points.filter(Number.isFinite).sort((a, b) => a - b);
  const median = quantile(s, 0.5);
  const q1 = quantile(s, 0.25);
  const q3 = quantile(s, 0.75);
  return {
    n: s.length,
    median,
    q1,
    q3,
    iqr: q3 - q1,
    min: s[0] ?? NaN,
    max: s[s.length - 1] ?? NaN,
    spread: median ? (q3 - q1) / Math.abs(median) : NaN,
    points,
  };
}

export const SPREAD_LIMIT = 0.1;

export type Verdict =
  | { tie: true; why: 'link-saturated' | 'within 5%' | 'overlapping IQRs' }
  | { tie: false; better: 'a' | 'b'; ratio: number };

/**
 * The plan's tie rule, for a metric where `higherIsBetter` says which way is good:
 * a tie if both are link-saturated (>= 95% of the iperf3 ceiling, throughput only), or
 * the medians are within 5%, or the IQRs overlap.
 */
export function compare(a: Summary, b: Summary, higherIsBetter: boolean, ceiling?: number): Verdict {
  if (ceiling && a.median >= 0.95 * ceiling && b.median >= 0.95 * ceiling) return { tie: true, why: 'link-saturated' };
  const hi = Math.max(a.median, b.median);
  const lo = Math.min(a.median, b.median);
  if (hi === 0 || (hi - lo) / hi <= 0.05) return { tie: true, why: 'within 5%' };
  if (a.q1 <= b.q3 && b.q1 <= a.q3) return { tie: true, why: 'overlapping IQRs' };
  const aBetter = higherIsBetter ? a.median > b.median : a.median < b.median;
  return { tie: false, better: aBetter ? 'a' : 'b', ratio: hi / lo };
}
