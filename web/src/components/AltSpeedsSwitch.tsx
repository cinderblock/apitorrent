import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import { formatDateTime, formatRate, formatUtc } from "../format";
import { altSpeedsText, soon } from "../settings/altSpeeds";
import { Tip } from "./Tip";

function limit(rate: number): string {
  return rate > 0 ? formatRate(rate) : t`no limit`;
}

/**
 * The alternative speed limits in the status bar: whether they're on and until when, as the
 * switch itself for those who may change them. Hidden while they're off and the same as the
 * usual limits, when there's nothing to switch.
 */
export function AltSpeedsSwitch({ status, busy, onChange }: { status: AltSpeedsStatus; busy: boolean; onChange?: (on: boolean) => void }) {
  if (!status.on && !(status.differs && onChange)) return null;
  const text = altSpeedsText(status, (ms) => soon(ms, Date.now()));
  return (
    <span className="statusbar-alt">
      <Trans>Alternative speeds:</Trans>{" "}
      {onChange ? (
        <button
          type="button"
          role="switch"
          aria-checked={status.on}
          aria-label={t`Alternative speed limits: ${{ state: text }}`}
          className={status.on ? "statusbar-alt-on" : undefined}
          disabled={busy}
          onClick={() => onChange(!status.on)}
        >
          {text}
        </button>
      ) : (
        <span className="statusbar-alt-on">{text}</span>
      )}{" "}
      <Tip label={t`About the alternative speed limits`}>
        <Trans>When on: download {ph({ downloadRate: limit(status.downloadRate) })}, upload {ph({ uploadRate: limit(status.uploadRate) })}, for the whole server.</Trans>
        {status.nextChangeAt !== null && (
          <>
            {" "}
            {status.held && <Trans>Switched by hand.</Trans>}{" "}
            {status.on ? (
              <Trans>
                Scheduled to turn off: {ph({ at: formatDateTime(status.nextChangeAt) })} <small>({ph({ utc: formatUtc(status.nextChangeAt) })})</small>.
              </Trans>
            ) : (
              <Trans>
                Scheduled to turn on: {ph({ at: formatDateTime(status.nextChangeAt) })} <small>({ph({ utc: formatUtc(status.nextChangeAt) })})</small>.
              </Trans>
            )}
            {onChange && !status.held && (
              <>
                {" "}
                <Trans>Switching by hand lasts until then.</Trans>
              </>
            )}
          </>
        )}
      </Tip>
    </span>
  );
}
