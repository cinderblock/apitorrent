import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatPercent, stateLabel } from "../format";
import { Tip } from "./Tip";

/** Whether the percentage says more than the status does. */
function showsPercent(t: Pick<TorrentSummary, "state" | "progress">): boolean {
  if (t.state === "metadata") return false; // no pieces to count yet
  return t.state !== "seeding" || t.progress < 1;
}

/**
 * A torrent's status and progress in one bar: the status on the left, how far along on
 * the right, and the fill behind both. An error's message opens on its label.
 */
export function StatusCell({ torrent: t }: { torrent: TorrentSummary }) {
  const label = stateLabel(t);
  return (
    <div className={`progress progress-${t.waitingIn ? "elsewhere" : t.state} status-cell`}>
      <div className="progress-fill" style={{ width: `${t.progress * 100}%` }} />
      <div className="status-cell-text">
        {t.error ? (
          <Tip label={`${label}: ${t.error}`} trigger={label} buttonClassName="status-cell-label">
            {t.error}
          </Tip>
        ) : (
          <span className="status-cell-label">{label}</span>
        )}
        {showsPercent(t) && <span>{formatPercent(t.progress)}</span>}
      </div>
    </div>
  );
}
