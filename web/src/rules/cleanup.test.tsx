import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { DryRun } from "../api/generated/DryRun";
import { cleanupProblems, describeCleanup, formatMinutes, hasCondition, newCleanupRule, NO_CONDITIONS } from "./cleanup";
import { CleanupLog, CleanupPreview } from "./CleanupPreview";

test("a rule in words", () => {
  const { cleanup } = newCleanupRule();
  cleanup.when = {
    ...NO_CONDITIONS,
    labels: ["tv", ""],
    withoutTags: ["keep"],
    ratio: 2,
    idleMinutes: 3 * 24 * 60,
  };
  cleanup.action = { kind: "removeWithFiles" };
  expect(describeCleanup(cleanup)).toBe(
    "Label tv or no label, not tagged keep, ratio of at least 2, and no upload for 3 days: remove and move the files to the trash",
  );
  cleanup.when = { ...NO_CONDITIONS, unregisteredMinutes: 60, unfinished: true };
  cleanup.action = { kind: "tag", tags: ["gone", "check"] };
  expect(describeCleanup(cleanup)).toBe(
    "Not registered with its tracker any more: add the tags gone, check · unfinished torrents too",
  );
});

test("times", () => {
  expect(formatMinutes(45)).toBe("45 min");
  expect(formatMinutes(60)).toBe("1 hour");
  expect(formatMinutes(90)).toBe("1.5 hours");
  expect(formatMinutes(2 * 24 * 60)).toBe("2 days");
});

test("rules the server would refuse", () => {
  const rule = newCleanupRule();
  expect(rule.enabled).toBe(false);
  expect(cleanupProblems(rule)).toHaveLength(2);
  rule.name = "old";
  // These only narrow or widen what the others match.
  rule.cleanup.when = { ...NO_CONDITIONS, withoutTags: ["keep"], unfinished: true };
  expect(hasCondition(rule.cleanup.when)).toBe(false);
  expect(cleanupProblems(rule)).toHaveLength(1);
  rule.cleanup.when = { ...NO_CONDITIONS, unregisteredMinutes: 0 };
  expect(cleanupProblems(rule)).toEqual([]);
  rule.cleanup.when = { ...NO_CONDITIONS, freeBelow: 1 };
  rule.cleanup.action = { kind: "remove" };
  expect(cleanupProblems(rule)).toHaveLength(1);
  rule.cleanup.action = { kind: "removeWithFiles" };
  expect(cleanupProblems(rule)).toEqual([]);
  rule.cleanup.action = { kind: "tag", tags: [] };
  expect(cleanupProblems(rule)).toHaveLength(1);
});

test("the preview says what would happen, and why the rest is left alone", () => {
  const dry: DryRun = {
    entries: [],
    considered: 12,
    cleanup: [
      { torrentId: "a", name: "Ubuntu", size: 1024, reasons: [{ kind: "ratio", ratio: 2.5 }], hold: null },
      {
        torrentId: "b",
        name: "Debian",
        size: 2048,
        reasons: [{ kind: "ratio", ratio: 3 }],
        hold: { kind: "trackerSilent", host: "tracker.example.org" },
      },
    ],
  };
  const html = renderToStaticMarkup(<CleanupPreview dry={dry} action={{ kind: "removeWithFiles" }} />);
  expect(html).toContain("It would act on 1 torrent now (1.00 KiB): remove and move the files to the trash.");
  expect(html).toContain("Ratio 2.50");
  expect(html).toContain("tracker.example.org hasn&#x27;t said anything about it");
  const none = renderToStaticMarkup(<CleanupPreview dry={{ ...dry, cleanup: [] }} action={{ kind: "stop" }} />);
  expect(none).toContain("It would do nothing now, out of 12 torrents.");
});

test("the log says what a rule did, and what it couldn't", () => {
  const entry = { torrentId: "a", name: "Ubuntu", at: 0, reasons: [{ kind: "label" as const, label: "tv" }] };
  const html = renderToStaticMarkup(
    <CleanupLog
      log={[
        { ...entry, action: { kind: "stop" }, error: null },
        { ...entry, torrentId: "b", action: { kind: "removeWithFiles" }, error: "the trash is read-only" },
      ]}
    />,
  );
  expect(html).toContain("Paused");
  expect(html).toContain("the trash is read-only");
});
