import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { Job } from "../api/generated/Job";
import { formatBytes } from "../format";
import { JobProgress, jobSummary } from "./JobProgress";

function job(progress: Partial<Job["progress"]>, outcome: Job["outcome"] = null): Job {
  return {
    id: 1,
    kind: "import",
    client: "deluge",
    space: 1,
    startedAt: 0,
    finishedAt: null,
    progress: { phase: "Adding torrents", done: 0, total: 0, current: null, ...progress },
    outcome,
  };
}

describe("a job's progress", () => {
  test("counts steps once the size of the work is known", () => {
    const html = renderToStaticMarkup(<JobProgress job={job({ done: 30, total: 120, current: "ubuntu.iso" })} />);
    expect(html).toContain('role="progressbar"');
    expect(html).toContain('aria-valuenow="30"');
    expect(html).toContain('aria-valuemax="120"');
    expect(html).toContain("width:25%");
    expect(html).toContain("30 of 120");
    expect(html).toContain("Adding torrents…");
    expect(html).toContain("ubuntu.iso");
    expect(html).not.toContain("progress-indeterminate");
  });

  test("sweeps while the size isn't known", () => {
    const html = renderToStaticMarkup(<JobProgress job={job({ phase: "Reading Deluge's state" })} />);
    expect(html).toContain("progress-indeterminate");
    expect(html).not.toContain("aria-valuenow");
    expect(html).toContain("Reading Deluge&#x27;s state…");
  });

  test("hashing counts bytes", () => {
    const html = renderToStaticMarkup(<JobProgress job={job({ phase: "Hashing", done: 1024 ** 3, total: 4 * 1024 ** 3, bytes: true })} />);
    expect(html).toContain(`${formatBytes(1024 ** 3)} of ${formatBytes(4 * 1024 ** 3)}`);
    expect(html).toContain("width:25%");
  });
});

describe("how a job ended", () => {
  test("an import", () => {
    const report = { imported: ["a", "b"], notSelected: 0, skipped: [{ name: "c", reason: "r" }], warnings: [], takeOver: null };
    expect(jobSummary(job({}, { kind: "import", report }))).toBe("Imported 2 torrents, skipped 1.");
  });

  test("an import that moved them over too", () => {
    const report = (skipped: { name: string; reason: string }[]) => ({
      imported: ["a", "b", "c"],
      notSelected: 0,
      skipped: [],
      warnings: [],
      takeOver: { takenOver: 3 - 1 - skipped.length, leftStopped: 1, skipped },
    });
    expect(jobSummary(job({}, { kind: "import", report: report([]) }))).toBe("Brought over 3 torrents.");
    expect(jobSummary(job({}, { kind: "import", report: report([{ name: "c", reason: "r" }]) }))).toBe("Brought over 2 torrents. 1 needs attention.");
  });

  test("a take-over counts those left stopped", () => {
    const report = { takenOver: 3, leftStopped: 2, skipped: [{ name: "c", reason: "r" }] };
    expect(jobSummary(job({}, { kind: "takeOver", report }))).toBe("Took over 5; 1 couldn't be taken over.");
  });

  test("a torrent that was made, and whether it seeds", () => {
    const torrent = { id: "ab", name: "Pack", savePath: "/srv", magnet: "magnet:", size: 1, files: 1, pieceLength: 16384, pieces: 1, leftOut: 0, leftOutPaths: [], seeding: false, seedProblem: null };
    expect(jobSummary(job({}, { kind: "create", torrent }))).toBe('"Pack" is ready.');
    expect(jobSummary(job({}, { kind: "create", torrent: { ...torrent, seeding: true } }))).toBe('"Pack" is ready, and seeding.');
    expect(jobSummary(job({}, { kind: "cancelled" }))).toBe("Cancelled.");
  });

  test("a failure says why", () => {
    expect(jobSummary(job({}, { kind: "failed", message: "no such folder" }))).toBe("no such folder");
  });
});
