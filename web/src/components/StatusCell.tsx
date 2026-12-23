import { t as tr } from "@lingui/core/macro";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatPercent, stateLabel } from "../format";
import { downloadOf } from "../state/downloads";
import { whyStopped } from "./certificateModel";
import { IconForceStart } from "./Icons";
import { Tip } from "./Tip";

/** Whether the percentage says more than the status does. */
function showsPercent(t: Pick<TorrentSummary, "state" | "progress" | "allSkipped">): boolean {
  if (t.allSkipped) return false; // nothing to count
  if (t.state === "metadata") return false; // no pieces to count yet
  const download = downloadOf(t);
  if (download) return download.state !== "complete" && download.size !== null;
  return t.state !== "seeding" || t.progress < 1;
}

/**
 * A torrent's status and progress in one bar: the status on the left, how far along on
 * the right, and the fill behind both. An error's message opens on its label, or follows
 * it with `inline`, for a wide bar or one inside a button. So does what a download waiting
 * for free space waits for, and why a torrent downloads nothing. Likewise a forced start: an icon in the list's narrow column,
 * and words inline.
 */
export function StatusCell({ torrent: t, inline = false }: { torrent: TorrentSummary; inline?: boolean }) {
  const full = stateLabel(t);
  const plain = stateLabel({ ...t, forced: false });
  const forced = !inline && full !== plain;
  const label = forced ? plain : full;
  const folder = t.lowSpaceOn ?? "";
  const skipped = t.allSkipped ? tr`every file matched a pattern` : null;
  const error = whyStopped(t);
  // Why a download waits, or began again.
  const download = downloadOf(t);
  const note = download && download.state !== "error" ? download.message : null;
  const why = error ?? skipped ?? note ?? (folder || null);
  return (
    <span className={`progress progress-${t.waitingIn || t.lowSpaceOn || t.allSkipped ? "elsewhere" : download?.state === "complete" ? "seeding" : t.state} status-cell`}>
      <span className="progress-fill" style={{ width: `${t.allSkipped ? 0 : t.progress * 100}%` }} />
      <span className="status-cell-text">
        {forced && (
          <Tip label={full} trigger={<IconForceStart size={11} />} buttonClassName="status-cell-forced">
            {tr`Force started: it ignores the queue's limits.`}
          </Tip>
        )}
        {why && !inline ? (
          <Tip label={`${label}: ${why}`} trigger={label} buttonClassName="status-cell-label">
            {error ?? (skipped && tr`Every file matched a pattern to skip in Settings → Files. To download some of them, tick them under Files, then start the torrent.`) ?? note ?? tr`The disk holding ${folder} has less free space than the limit in Settings → Files. The download resumes when there is room.`}
          </Tip>
        ) : (
          <span className="status-cell-label">
            {label}
            {why && <span className="status-cell-why">{`: ${why}`}</span>}
          </span>
        )}
        {showsPercent(t) && <span>{formatPercent(t.progress)}</span>}
      </span>
    </span>
  );
}
