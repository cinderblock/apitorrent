import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { LogEntry } from "../api/generated/LogEntry";
import { LogView } from "./LogSection";
import { filterLog, hasDetails, joinLog, logDay, logTime, shortTarget } from "./log";

const line = (seq: number, level: LogEntry["level"], message: string, target = "apitorrent_core"): LogEntry => ({
  seq,
  time: Date.UTC(2026, 11, 21, 20, 54, seq),
  level,
  target,
  message,
});

const LINES = [
  line(1, "info", "torrent added name=\"Ubuntu\""),
  line(2, "warn", "could not connect", "apitorrent_engine::torrent"),
  line(3, "error", "disk full"),
];
const page = (entries: LogEntry[], started = 1, incomplete = false) => ({ started, incomplete, entries });
const seqs = (entries: readonly LogEntry[]) => entries.map((l) => l.seq);

describe("the server's log", () => {
  test("joins what is new, and starts again after a restart", () => {
    const first = joinLog(null, page(LINES.slice(0, 2)));
    expect(joinLog(first, page([]))).toBe(first);
    expect(seqs(joinLog(first, page(LINES.slice(2))).entries)).toEqual([1, 2, 3]);
    expect(seqs(joinLog(first, page([line(1, "info", "started")], 2)).entries)).toEqual([1]);
    expect(joinLog(first, page([], 1, true)).incomplete).toBe(true);
  });

  test("filters by level and by words", () => {
    expect(seqs(filterLog(LINES, "all", ""))).toEqual([1, 2, 3]);
    expect(seqs(filterLog(LINES, "warn", ""))).toEqual([2, 3]);
    expect(seqs(filterLog(LINES, "error", ""))).toEqual([3]);
    expect(seqs(filterLog(LINES, "all", " UBUNTU added "))).toEqual([1]);
    expect(seqs(filterLog(LINES, "all", "engine"))).toEqual([2]);
    expect(filterLog(LINES, "error", "ubuntu")).toEqual([]);
    expect(hasDetails(LINES)).toBe(false);
    expect(hasDetails([line(4, "debug", "a detail")])).toBe(true);
  });

  test("names and times", () => {
    expect(shortTarget("apitorrent_engine::torrent")).toBe("engine::torrent");
    expect(shortTarget("apitorrentd")).toBe("apitorrentd");
    const ms = Date.UTC(2026, 11, 21, 20, 54, 7);
    expect(logTime(ms, "utc")).toBe("20:54:07Z");
    expect(logDay(ms, "utc")).toBe("2026-12-21");
    expect(logDay(new Date(2026, 0, 2, 23, 59).getTime(), "local")).toBe("2026-01-02");
  });

  test("shows each line with its level in words", () => {
    const html = renderToStaticMarkup(<LogView log={page(LINES)} error={null} onSave={() => {}} />);
    for (const said of ["Info", "Warning", "Error", "engine::torrent", "disk full", "Download", "Local time", "UTC"]) {
      expect(html).toContain(said);
    }
    expect(html).not.toContain("Info and above");
    expect(html).toContain("starts empty each time");
    const cut = renderToStaticMarkup(<LogView log={page(LINES, 1, true)} error={null} onSave={() => {}} />);
    expect(cut).toContain("Only the newest lines are kept");
    expect(renderToStaticMarkup(<LogView log={page([])} error="gone" onSave={() => {}} />)).toContain("gone");
  });
});
