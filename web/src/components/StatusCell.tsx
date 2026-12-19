import { t as tr } from "@lingui/core/macro";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatPercent, stateLabel } from "../format";
import { IconForceStart } from "./Icons";
import { Tip } from "./Tip";

/** Whether the percentage says more than the status does. */
function showsPercent(t: Pick<TorrentSummary, "state" | "progress">): boolean {
  if (t.state === "metadata") return false; // no pieces to count yet
  return t.state !== "seeding" || t.progress < 1;
}

/**
 * A torrent's status and progress in one bar: the status on the left, how far along on
 * the right, and the fill behind both. An error's message opens on its label, or follows
 * it with `inline`, for a wide bar or one inside a button. Likewise a forced start: an icon
 * in the list's narrow column, and words inline.
 */
export function StatusCell({ torrent: t, inline = false }: { torrent: TorrentSummary; inline?: boolean }) {
  const full = stateLabel(t);
  const plain = stateLabel({ ...t, forced: false });
  const forced = !inline && full !== plain;
  const label = forced ? plain : full;
  return (
    <span className={`progress progress-${t.waitingIn ? "elsewhere" : t.state} status-cell`}>
      <span className="progress-fill" style={{ width: `${t.progress * 100}%` }} />
      <span className="status-cell-text">
        {forced && (
          <Tip label={full} trigger={<IconForceStart size={11} />} buttonClassName="status-cell-forced">
            {tr`Started by force: it runs whatever the queue says.`}
          </Tip>
        )}
        {t.error && !inline ? (
          <Tip label={`${label}: ${t.error}`} trigger={label} buttonClassName="status-cell-label">
            {t.error}
          </Tip>
        ) : (
          <span className="status-cell-label">{t.error ? `${label}: ${t.error}` : label}</span>
        )}
        {showsPercent(t) && <span>{formatPercent(t.progress)}</span>}
      </span>
    </span>
  );
}
