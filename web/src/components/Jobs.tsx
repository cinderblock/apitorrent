// Background jobs on screen: a tray in the corner of every page that keeps each running or
// just-finished job in view (so the work never blocks the UI), and the dialogs that start and
// follow them, which any page can open.

import { t as tr } from "@lingui/core/macro";
import { useEffect } from "react";

import { discoverJobs, dismissJob, running, useJobs, type TrackedJob } from "../jobs";
import { useSpaceContext } from "../spaces/context";
import { CreateTorrent } from "./CreateTorrent";
import { closeCreateTorrent, showCreateTorrent, useCreateTorrentDialog } from "./createTorrentDialog";
import { ImportWizard } from "./ImportWizard";
import { closeImport, showImport, useImportDialog } from "./importDialog";
import { JobProgress, jobSummary, jobTitle } from "./JobProgress";

/** The tray and the dialogs: rendered once, beside whichever page is showing. */
export function BackgroundWork() {
  const dialog = useImportDialog();
  const create = useCreateTorrentDialog();
  return (
    <>
      <JobsTray />
      {dialog && (
        <ImportWizard
          key={dialog.job ? `${dialog.job.slug ?? ""}:${dialog.job.id}` : "new"}
          job={dialog.job}
          newSpace={dialog.newSpace}
          pick={dialog.pick}
          onClose={closeImport}
        />
      )}
      {create && (
        <CreateTorrent
          key={create.job ? `${create.job.slug ?? ""}:${create.job.id}` : "new"}
          job={create.job}
          onClose={closeCreateTorrent}
        />
      )}
    </>
  );
}

/** Every job this tab follows. */
export function JobsTray() {
  const all = useJobs();
  const ctx = useSpaceContext();
  const slug = ctx?.current.slug ?? null;
  const admin = ctx === null || ctx.serverAdmin || ctx.current.role === "admin";
  useEffect(() => {
    if (admin) void discoverJobs(slug);
  }, [admin, slug]);
  if (all.length === 0) return null;
  return (
    <aside className="jobs-tray" aria-label={tr`Background work`}>
      {all.map((t) => (
        <TrayItem key={`${t.slug ?? ""}:${t.job.id}`} tracked={t} />
      ))}
    </aside>
  );
}

function TrayItem({ tracked }: { tracked: TrackedJob }) {
  const { job, slug } = tracked;
  const failed = job.outcome?.kind === "failed";
  const made = job.outcome?.kind === "create";
  const title = jobTitle(job);
  return (
    <div className="jobs-tray-item">
      <div className="jobs-tray-head">
        <strong>{title}</strong>
        {!running(tracked) && (
          <button type="button" className="link" aria-label={tr`Dismiss "${title}"`} onClick={() => dismissJob(slug, job.id)}>
            ✕
          </button>
        )}
      </div>
      {running(tracked) ? <JobProgress job={job} /> : <p className={failed ? "error-text" : "ok-text"}>{jobSummary(job)}</p>}
      <button type="button" className="link" onClick={() => (job.kind === "create" ? showCreateTorrent : showImport)({ slug, id: job.id })}>
        {running(tracked) ? tr`Show details` : job.kind !== "create" ? tr`See what happened` : made ? tr`Get the .torrent or magnet link` : tr`Try again`}
      </button>
    </div>
  );
}
