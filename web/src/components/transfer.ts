// Speeds over time, as the chart and its table show them. The server answers with bytes per
// stretch of time; a speed is those bytes over how long the stretch lasted.

import type { HistoryRange } from "../api/generated/HistoryRange";
import type { TransferHistory } from "../api/generated/TransferHistory";
import { formatLocale } from "../i18n/format";

/** A stretch of time and what moved in it. */
export interface Stretch {
  /** Unix ms. The first begins when counting did, and the last ends now. */
  from: number;
  to: number;
  downloaded: number;
  uploaded: number;
  /** Bytes per second. */
  down: number;
  up: number;
}

export function stretches(h: TransferHistory): Stretch[] {
  const out: Stretch[] = [];
  h.starts.forEach((start, i) => {
    const from = Math.max(start, h.totals.since);
    const to = h.starts[i + 1] ?? h.until;
    const downloaded = h.downloaded[i] ?? 0;
    const uploaded = h.uploaded[i] ?? 0;
    // One that only just began says little about speed yet, unless it is all there is.
    if (to - from < (i === 0 ? 1000 : 10_000)) return;
    const seconds = (to - from) / 1000;
    out.push({ from, to, downloaded, uploaded, down: downloaded / seconds, up: uploaded / seconds });
  });
  return out;
}

/** The stretch a moment is in, or the nearest one. */
export function stretchAt(all: readonly Stretch[], ms: number): number | null {
  if (all.length === 0) return null;
  let low = 0;
  let high = all.length - 1;
  while (low < high) {
    const mid = (low + high) >> 1;
    if (all[mid]!.to <= ms) low = mid + 1;
    else high = mid;
  }
  return low;
}

/** The marks of a speed axis from 0 to at least `most`: 1, 2 or 5 of a unit apart, or ten or a hundred times that. */
export function speedMarks(most: number, count = 4): number[] {
  const max = Math.max(1024, most);
  for (let unit = 1024; ; unit *= 1024) {
    for (const n of [1, 2, 5, 10, 20, 50, 100, 200, 500]) {
      const step = n * unit;
      if (step * count < max) continue;
      return Array.from({ length: Math.ceil(max / step) + 1 }, (_, i) => i * step);
    }
  }
}

type Step = { unit: "hour" | "day" | "month"; by: number };
const STEPS: readonly Step[] = [
  { unit: "hour", by: 1 },
  { unit: "hour", by: 3 },
  { unit: "hour", by: 6 },
  { unit: "hour", by: 12 },
  { unit: "day", by: 1 },
  { unit: "day", by: 2 },
  { unit: "day", by: 7 },
  { unit: "day", by: 14 },
  { unit: "month", by: 1 },
  { unit: "month", by: 3 },
  { unit: "month", by: 6 },
  { unit: "month", by: 12 },
];

export interface TimeMarks {
  at: number[];
  unit: Step["unit"];
}

/** At most `count` round moments in the viewer's time zone between two others. */
export function timeMarks(from: number, to: number, count: number): TimeMarks {
  let marks: number[] = [];
  let unit: Step["unit"] = "hour";
  for (const step of STEPS) {
    unit = step.unit;
    marks = marksOf(step, from, to, count);
    if (marks.length <= count) break;
  }
  return { at: marks, unit };
}

function marksOf({ unit, by }: Step, from: number, to: number, count: number): number[] {
  const d = new Date(from);
  if (unit === "hour") d.setHours(Math.floor(d.getHours() / by) * by, 0, 0, 0);
  else if (unit === "day") d.setHours(0, 0, 0, 0);
  else {
    d.setHours(0, 0, 0, 0);
    d.setDate(1);
    d.setMonth(Math.floor(d.getMonth() / by) * by);
  }
  const out: number[] = [];
  // One too many is enough to know that a wider step is needed.
  while (d.getTime() <= to && out.length <= count) {
    if (d.getTime() >= from) out.push(d.getTime());
    if (unit === "hour") d.setHours(d.getHours() + by);
    else if (unit === "day") d.setDate(d.getDate() + by);
    else d.setMonth(d.getMonth() + by);
  }
  return out;
}

/** What a mark on the time axis reads. */
export function markLabel(ms: number, unit: TimeMarks["unit"], range: HistoryRange): string {
  const d = new Date(ms);
  if (unit === "hour") return d.toLocaleTimeString(formatLocale(), { hour: "numeric" });
  if (unit === "month") return d.toLocaleDateString(formatLocale(), { month: "short", year: d.getMonth() === 0 || range === "all" ? "numeric" : undefined });
  if (range === "week") return d.toLocaleDateString(formatLocale(), { weekday: "short", day: "numeric" });
  return d.toLocaleDateString(formatLocale(), { month: "short", day: "numeric" });
}

/** A stretch in words, in the viewer's time zone: a time span within a day, or days. */
export function stretchLabel(s: Pick<Stretch, "from" | "to">, range: HistoryRange): string {
  if (range === "year" || range === "all") {
    const day = new Intl.DateTimeFormat(formatLocale(), { dateStyle: "medium" });
    // It ends as the next day begins.
    return day.formatRange(s.from, Math.max(s.from, s.to - 1));
  }
  return new Intl.DateTimeFormat(formatLocale(), { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }).formatRange(s.from, s.to);
}

/** The outline of one line of the chart: level through each stretch. */
export function stepPath(all: readonly Stretch[], y: (s: Stretch) => number, x: (ms: number) => number): string {
  return all.map((s, i) => `${i === 0 ? "M" : "L"}${x(s.from).toFixed(1)},${y(s).toFixed(1)}H${x(s.to).toFixed(1)}`).join("");
}
