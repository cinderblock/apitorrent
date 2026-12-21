import { afterEach, beforeEach, expect, test } from "bun:test";

import type { Job } from "./api/generated/Job";
import { setTransport } from "./api/transport";
import { currentJobs as read, discoverJobs, dismissJob, resetJobs, running, trackJob } from "./jobs";

function job(id: number, done: number, outcome: Job["outcome"] = null): Job {
  return {
    id,
    kind: "import",
    client: "deluge",
    space: 1,
    startedAt: 0,
    finishedAt: outcome ? 1 : null,
    progress: { phase: "Adding torrents", done, total: 10, current: null },
    outcome,
  };
}

/** Answers for GET /…/jobs/{id}, by id; a missing id answers 404. */
let server: Map<number, Job>;
let listed: Job[];
const requested: string[] = [];

beforeEach(() => {
  server = new Map();
  listed = [];
  requested.length = 0;
  setTransport({
    fetch: (url, init) => {
      requested.push(init?.method === "DELETE" ? `DELETE ${url}` : url);
      if (url.endsWith("/jobs")) return Promise.resolve(Response.json(listed));
      const id = Number(url.split("/").pop());
      const j = server.get(id);
      return Promise.resolve(j ? Response.json(j) : Response.json({ code: "not_found", message: "no such job" }, { status: 404 }));
    },
    openSocket: () => {
      throw new Error("no sockets here");
    },
  });
});

afterEach(() => resetJobs());

const tick = () => new Promise((r) => setTimeout(r, 650));

test("a tracked job is polled in its own space until it ends", async () => {
  server.set(7, job(7, 4));
  trackJob("tv", job(7, 0));
  expect(read()[0]!.job.progress.done).toBe(0);
  await tick();
  expect(read()[0]!.job.progress.done).toBe(4);
  expect(requested.at(-1)).toBe("/s/tv/api/v1/jobs/7");
  server.set(7, job(7, 10, { kind: "failed", message: "boom" }));
  await tick();
  expect(running(read()[0]!)).toBe(false);
  // Ended: no more polling.
  const before = requested.length;
  await tick();
  expect(requested.length).toBe(before);
  dismissJob("tv", 7);
  expect(read()).toEqual([]);
});

test("a job the server forgot (it restarted) ends as failed", async () => {
  trackJob(null, job(3, 2));
  await tick();
  const outcome = read()[0]!.job.outcome;
  expect(outcome?.kind).toBe("failed");
});

test("running jobs found in the space are followed; finished ones aren't", async () => {
  listed = [job(1, 1), job(2, 10, { kind: "failed", message: "x" })];
  await discoverJobs("tv");
  expect(read().map((t) => [t.slug, t.job.id])).toEqual([["tv", 1]]);
  // Found again: not followed twice.
  await discoverJobs("tv");
  expect(read().length).toBe(1);
});

test("a job found before the page knew its space is followed once, in that space", async () => {
  listed = [job(1, 1)];
  await Promise.all([discoverJobs(null), discoverJobs("tv")]);
  expect(read().map((t) => [t.slug, t.job.id])).toEqual([["tv", 1]]);
  // The other way around.
  await discoverJobs(null);
  expect(read().map((t) => [t.slug, t.job.id])).toEqual([["tv", 1]]);
});

test("a torrent that was made stays until it is dismissed, and then the server forgets it", async () => {
  const torrent = { id: "ab", name: "Pack", savePath: "/srv", magnet: "magnet:", size: 1, files: 1, pieceLength: 16384, pieces: 1, leftOut: 0, leftOutPaths: [], seeding: false, seedProblem: null };
  listed = [{ ...job(4, 10, { kind: "create", torrent }), kind: "create", client: null }];
  await discoverJobs("tv");
  expect(read().length).toBe(1);
  dismissJob("tv", 4);
  expect(read()).toEqual([]);
  expect(requested.at(-1)).toBe("DELETE /s/tv/api/v1/jobs/4");
});

test("archives that were unpacked leave by themselves, and problems stay until dismissed", async () => {
  const report = { torrent: "a", name: "Show", unpacked: 1, files: 2, bytes: 3, problems: [] };
  const unpack = (id: number, outcome: Job["outcome"]): Job => ({ ...job(id, 1, outcome), kind: "unpack", client: null });
  const failed = { ...report, problems: [{ archive: "a.rar", why: "it needs a password" }] };
  listed = [unpack(1, null), unpack(2, { kind: "unpack", report }), unpack(3, { kind: "unpack", report: failed })];
  server.set(1, unpack(1, { kind: "unpack", report }));
  await discoverJobs("tv");
  expect(read().map((t) => t.job.id)).toEqual([1, 3]);
  await tick();
  expect(read().map((t) => t.job.id)).toEqual([3]);
  dismissJob("tv", 3);
  expect(requested.at(-1)).toBe("DELETE /s/tv/api/v1/jobs/3");
});
