// Background jobs the server runs for this browser tab (an import, hashing a new torrent): the
// tab follows each one it started, or found running, until it ends and is dismissed. Any
// page shows them (see JobsTray), so starting one never ties up the UI.

import { t as tr } from "@lingui/core/macro";
import { useSyncExternalStore } from "react";

import { ApiRequestError, api, requestIn } from "./api/client";
import type { Job } from "./api/generated/Job";

/** A job this tab follows. `slug`: the space it runs in (`null` only where spaces are unknown). */
export interface TrackedJob {
  slug: string | null;
  job: Job;
}

/** How often a running job's progress is read. */
const POLL_MS = 500;

let jobs: TrackedJob[] = [];
const listeners = new Set<() => void>();
let timer: ReturnType<typeof setTimeout> | null = null;

function emit() {
  for (const l of listeners) l();
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}

function set(next: TrackedJob[]) {
  jobs = next;
  emit();
  schedule();
}

function same(a: TrackedJob, slug: string | null, id: number) {
  return a.slug === slug && a.job.id === id;
}

/** Follow `job` (just started, or found running) until it ends. */
export function trackJob(slug: string | null, job: Job): void {
  const others = jobs.filter((t) => !same(t, slug, job.id));
  set([...others, { slug, job }]);
}

/** Show what the server now says about a job this tab follows. */
export function replaceJob(slug: string | null, job: Job): void {
  set(jobs.map((t) => (same(t, slug, job.id) ? { ...t, job } : t)));
}

/**
 * Stop showing a finished job. A torrent that was created stays with its job, and so do
 * archives that couldn't be unpacked, so every tab shows those until they are dismissed: the
 * server forgets them too.
 */
export function dismissJob(slug: string | null, id: number): void {
  const job = jobs.find((t) => same(t, slug, id))?.job;
  set(jobs.filter((t) => !same(t, slug, id)));
  // It may be gone already, with a restart or from another tab.
  if (job?.kind === "create" || job?.kind === "pack" || job?.kind === "unpack") api.forgetJob(slug, id).catch(() => undefined);
}

/** An archive couldn't be unpacked. */
export function hasProblems(job: Job): boolean {
  return job.outcome?.kind === "unpack" && job.outcome.report.problems.length > 0;
}

/** Worth showing again after the page is reloaded: it runs, made a `.torrent` to collect, or
    has problems nobody may have seen. */
function wanted(job: Job): boolean {
  return job.outcome === null || job.outcome.kind === "create" || hasProblems(job);
}

/** Nobody has to know: archives that were unpacked, which the server does by itself. */
function quiet(job: Job): boolean {
  return job.outcome?.kind === "unpack" && !hasProblems(job);
}

/**
 * Follow the running jobs of the space `slug` (`null`: the page's), such as one another tab
 * started: those the server shows this user.
 */
export async function discoverJobs(slug: string | null): Promise<void> {
  let found: Job[];
  try {
    found = await requestIn<Job[]>(slug, "GET", "/jobs");
  } catch {
    return;
  }
  for (const job of found) {
    if (!wanted(job)) continue;
    // A job's id is the only one like it on the server. It may be followed already from
    // before the page knew its space's name: give it the name.
    const known = jobs.find((t) => t.job.id === job.id);
    if (!known) trackJob(slug, job);
    else if (known.slug === null && slug !== null) set(jobs.map((t) => (t === known ? { ...t, slug } : t)));
  }
}

/** The jobs followed now. */
export function currentJobs(): TrackedJob[] {
  return jobs;
}

export function useJobs(): TrackedJob[] {
  return useSyncExternalStore(subscribe, currentJobs, currentJobs);
}

/** One followed job, or `undefined`. */
export function useJob(slug: string | null, id: number | null): TrackedJob | undefined {
  const all = useJobs();
  return id === null ? undefined : all.find((t) => same(t, slug, id));
}

export function running(t: TrackedJob): boolean {
  return t.job.outcome === null;
}

function schedule() {
  if (timer !== null || !jobs.some(running)) return;
  timer = setTimeout(() => {
    timer = null;
    void poll();
  }, POLL_MS);
}

async function poll() {
  const updated = await Promise.all(
    jobs.filter(running).map(async (t): Promise<TrackedJob> => {
      try {
        return { ...t, job: await requestIn<Job>(t.slug, "GET", `/jobs/${t.job.id}`) };
      } catch (e) {
        // Gone: the server restarted (jobs live in its memory) or the space went away.
        if (e instanceof ApiRequestError && e.status === 404) {
          const message = tr`The server restarted, so how this ended is unknown. Whatever it finished is kept.`;
          return { ...t, job: { ...t.job, finishedAt: Date.now(), outcome: { kind: "failed", message } } };
        }
        // Can't reach the server for now: try again next time.
        return t;
      }
    }),
  );
  set(jobs.map((t) => updated.find((u) => same(u, t.slug, t.job.id)) ?? t).filter((t) => !quiet(t.job)));
}

/** For tests: forget every job. */
export function resetJobs(): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  set([]);
}
