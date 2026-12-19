import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import { formatDateTime, formatRate, formatUtc } from "../format";
import { altSpeedsText, soon } from "../settings/altSpeeds";
import { Tip } from "./Tip";

function limit(rate: number): string {
  return rate > 0 ? formatRate(rate) : "no limit";
}

/**
 * The alternative speed limits in the status bar: whether they're on and until when, as the
 * switch itself for those who may change them. Hidden while they're off and the same as the
 * usual limits, when there's nothing to switch.
 */
export function AltSpeedsSwitch({ status, busy, onChange }: { status: AltSpeedsStatus; busy: boolean; onChange?: (on: boolean) => void }) {
  if (!status.on && !(status.differs && onChange)) return null;
  const words = altSpeedsText(status, (ms) => soon(ms, Date.now()));
  const text = words.charAt(0).toLowerCase() + words.slice(1);
  return (
    <span className="statusbar-alt">
      Alternative speeds{" "}
      {onChange ? (
        <button
          type="button"
          role="switch"
          aria-checked={status.on}
          aria-label="Alternative speed limits"
          className={status.on ? "statusbar-alt-on" : undefined}
          disabled={busy}
          onClick={() => onChange(!status.on)}
        >
          {text}
        </button>
      ) : (
        <span className="statusbar-alt-on">{text}</span>
      )}{" "}
      <Tip label="About the alternative speed limits">
        Download {limit(status.downloadRate)}, upload {limit(status.uploadRate)}, for the whole server.
        {status.nextChangeAt !== null && (
          <>
            {" "}
            {status.held ? "Switched by hand. The schedule turns them" : "The schedule turns them"} {status.on ? "off" : "on"}{" "}
            {formatDateTime(status.nextChangeAt)} <small>({formatUtc(status.nextChangeAt)})</small>.
          </>
        )}
      </Tip>
    </span>
  );
}
