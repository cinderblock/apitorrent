// A background job's progress and outcome, as text and a bar.

import { plural, t } from "@lingui/core/macro";

import type { Job } from "../api/generated/Job";
import { formatBytes } from "../format";
import { clientName } from "./clients";
import { unpackSummary } from "./unpackModel";

export function jobTitle(job: Job): string {
  if (job.kind === "takeOver") return t`Taking torrents over`;
  if (job.kind === "move") return t`Moving torrents here`;
  if (job.kind === "create") return t`Create a torrent`;
  if (job.kind === "pack") return t`Make a pack`;
  if (job.kind === "unpack") return t`Unpack archives`;
  return job.client ? t`Import from ${{ client: clientName(job.client) }}` : t`Import`;
}

/** One line on how a finished job went. */
export function jobSummary(job: Job): string {
  const o = job.outcome;
  if (o === null) return "";
  switch (o.kind) {
    case "import": {
      const r = o.report;
      const n = r.imported.length;
      const skipped = r.skipped.length;
      if (r.takeOver) {
        const moved = r.takeOver.takenOver + r.takeOver.leftStopped;
        const behind = r.takeOver.skipped.length;
        const brought = plural({ torrents: moved }, { one: "Brought over # torrent.", other: "Brought over # torrents." });
        const left = behind + skipped;
        return left > 0 ? `${brought} ${plural({ left }, { one: "# needs attention.", other: "# need attention." })}` : brought;
      }
      return skipped > 0
        ? plural(n, { one: `Imported # torrent, skipped ${skipped}.`, other: `Imported # torrents, skipped ${skipped}.` })
        : plural(n, { one: "Imported # torrent.", other: "Imported # torrents." });
    }
    case "takeOver": {
      const r = o.report;
      const moved = r.takenOver + r.leftStopped;
      const skipped = r.skipped.length;
      return skipped > 0 ? t`Took over ${moved}; ${skipped} couldn't be taken over.` : t`Took over ${moved}.`;
    }
    case "create":
      return o.torrent.seeding ? t`"${{ name: o.torrent.name }}" is ready, and seeding.` : t`"${{ name: o.torrent.name }}" is ready.`;
    case "move":
      return t`The move is done. See where each torrent is.`;
    case "unpack":
      return unpackSummary(o.report);
    case "cancelled":
      if (job.kind === "move") return t`Stopped. What was copied is kept.`;
      return t`Cancelled.`;
    case "failed":
      return o.message;
  }
}

/** A job's progress: what it does now, a bar, how far along, and the item it's on. */
export function JobProgress({ job }: { job: Job }) {
  const { phase, done, total, bytes, current } = job.progress;
  const known = total > 0;
  const percent = known ? Math.min(100, (done / total) * 100) : 0;
  const label = phase || t`Starting`;
  const shown = (n: number) => (bytes ? formatBytes(n) : String(n));
  const reached = known ? t`${{ done: shown(done) }} of ${{ total: shown(total) }}` : "";
  return (
    <div className="job-progress">
      <div
        className={known ? "progress" : "progress progress-indeterminate"}
        role="progressbar"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={known ? total : undefined}
        aria-valuenow={known ? done : undefined}
        aria-valuetext={known ? reached : label}
      >
        <div className="progress-fill" style={known ? { width: `${percent}%` } : undefined} />
        <span className="progress-text">{reached}</span>
      </div>
      <div className="job-progress-line muted">
        <span>{label}…</span>
        {current && <span className="job-progress-current" dir="auto">{current}</span>}
      </div>
    </div>
  );
}
