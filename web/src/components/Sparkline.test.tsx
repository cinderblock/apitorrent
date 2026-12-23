import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";

import {
  BandwidthSparkline,
  buildCoords,
  buildLinePath,
  normalizeValue,
  SingleSparkline,
} from "./Sparkline";

describe("Sparkline math and rendering", () => {
  test("normalizeValue handles linear and logarithmic scales cleanly", () => {
    expect(normalizeValue(0, 1000, "linear", 1024)).toBe(0);
    expect(normalizeValue(500, 1000, "linear", 1024)).toBe(0.5);
    expect(normalizeValue(1000, 1000, "linear", 1024)).toBe(1);

    // On log scale, a 100 KiB/s stream alongside a 10 MiB/s peak remains clearly visible.
    const max = 10 * 1024 * 1024;
    const small = 100 * 1024;
    const linSmall = normalizeValue(small, max, "linear", 1024);
    const logSmall = normalizeValue(small, max, "log", 1024);
    expect(linSmall).toBeLessThan(0.02);
    expect(logSmall).toBeGreaterThan(0.4);
    expect(normalizeValue(max, max, "log", 1024)).toBe(1);
    expect(normalizeValue(0, max, "log", 1024)).toBe(0);
  });

  test("buildLinePath generates monotone cubic curves without vertical overshoot", () => {
    const pad = 1.5;
    const height = 40;
    // Sharp spike from 0 -> peak -> 0 -> 0 -> peak
    const pts = buildCoords([0, 100, 0, 0, 100], 160, height, 100, pad);
    const poly = buildLinePath(pts, false);
    const smooth = buildLinePath(pts, true);
    expect(poly).toContain(" L ");
    expect(poly).not.toContain(" C ");
    expect(smooth).toContain(" C ");

    // Every cubic control point Y must stay within [pad, height - pad].
    const ys = [...smooth.matchAll(/[MC]\s+([0-9.-]+),([0-9.-]+)(?:\s+([0-9.-]+),([0-9.-]+)\s+([0-9.-]+),([0-9.-]+))?/g)]
      .flatMap((m) => [m[2], m[4], m[6]])
      .filter((v): v is string => v !== undefined)
      .map(Number);
    for (const y of ys) {
      expect(y).toBeGreaterThanOrEqual(pad - 0.11);
      expect(y).toBeLessThanOrEqual(height - pad + 0.11);
    }
  });

  test("BandwidthSparkline respects filled, showGrid, smooth, height, and independentScale", () => {
    const filledHtml = renderToStaticMarkup(
      <BandwidthSparkline down={[0, 5000, 10000]} up={[0, 100, 200]} width={160} height={48} filled showGrid smooth />,
    );
    expect(filledHtml).toContain('height="48"');
    expect(filledHtml).toContain("spark-grid");
    expect(filledHtml).toContain("spark-area-down");
    expect(filledHtml).toContain("spark-area-up");
    expect(filledHtml).toContain(" C ");

    const lineOnlyHtml = renderToStaticMarkup(
      <BandwidthSparkline down={[0, 5000, 10000]} up={[0, 100, 200]} width={160} height={28} filled={false} />,
    );
    expect(lineOnlyHtml).not.toContain("spark-area-down");
    expect(lineOnlyHtml).not.toContain("spark-area-up");
    expect(lineOnlyHtml).toContain("spark-line-down");
    expect(lineOnlyHtml).toContain("spark-line-up");

    // Independent scale lifts upload's peak to the top (y = pad = 1.5) despite much higher download.
    const splitHtml = renderToStaticMarkup(
      <BandwidthSparkline down={[0, 100000]} up={[0, 50]} width={160} height={28} independentScale />,
    );
    expect(splitHtml).toContain('class="spark-line-up" d="M 0.0,26.5 L 160.0,1.5"');
  });

  test("SingleSparkline respects filled, smooth, and showGrid", () => {
    const html = renderToStaticMarkup(
      <SingleSparkline values={[2, 8, 5, 12]} width={160} height={40} filled={false} smooth showGrid scale="log" />,
    );
    expect(html).toContain('height="40"');
    expect(html).toContain("spark-grid");
    expect(html).toContain("spark-line-conn");
    expect(html).not.toContain("spark-area-conn");
    expect(html).toContain(" C ");
  });
});
