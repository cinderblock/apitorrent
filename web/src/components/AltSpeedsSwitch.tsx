import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { api } from "../api/client";
import type { AltSpeedsStatus } from "../api/generated/AltSpeedsStatus";
import { formatDateTime, formatRate, formatUtc } from "../format";
import { altSpeedsText, soon } from "../settings/altSpeeds";
import { AltSpeedsPanel } from "./AltSpeedsPanel";
import { HoverPanel } from "./HoverPanel";
import { Tip } from "./Tip";
import "./altSpeeds.css";

function limit(rate: number): string {
  return rate > 0 ? formatRate(rate) : t`no limit`;
}

/**
 * The alternative speed limits in the status bar: whether they're on and until when. For those
 * who may change them it's the switch itself, with their quick settings in a panel on hover or
 * a right-click. Hidden while they're off and the same as the usual limits, when there's
 * nothing to switch.
 */
export function AltSpeedsSwitch({
  status,
  busy,
  onChange,
  onSaved,
}: {
  status: AltSpeedsStatus;
  busy: boolean;
  /** Turn them on or off; absent for those who may not. */
  onChange?: (on: boolean) => Promise<void>;
  /** The limits or the schedule were saved: read the status again. */
  onSaved: () => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [plan, setPlan] = useState<{ has: boolean; error: string | null }>({ has: false, error: null });
  const mayChange = onChange !== undefined;
  // The status says whether a schedule is followed, not whether there is one. Known before the
  // panel opens, so nothing in it moves, and read again when it does.
  useEffect(() => {
    if (!mayChange) return;
    let alive = true;
    api.settings().then(
      (s) => alive && setPlan({ has: s.altSpeeds.schedule.periods.length > 0, error: null }),
      (e: unknown) => alive && setPlan((p) => ({ ...p, error: e instanceof Error ? e.message : String(e) })),
    );
    return () => {
      alive = false;
    };
  }, [mayChange, open]);
  const text = altSpeedsText(status, (ms) => soon(ms, Date.now()));
  if (!onChange) return status.on ? <AltSpeedsNote status={status} text={text} /> : null;
  // Saving limits that match the usual ones doesn't pull the panel away.
  if (!status.on && !status.differs && !open) return null;
  return (
    <div className="statusbar-alt">
      <HoverPanel
        name={t`Quick settings for the alternative speed limits`}
        open={open}
        onOpenChange={setOpen}
        hold={dirty}
        onPress={() => !busy && void onChange(!status.on)}
        trigger={
          <>
            <Trans>Alternative speeds:</Trans> <span className={status.on ? "statusbar-alt-state statusbar-alt-on" : "statusbar-alt-state"}>{text}</span>
          </>
        }
        buttonProps={{
          role: "switch",
          "aria-checked": status.on,
          // The switch says on or off itself.
          "aria-label": status.nextChangeAt === null ? t`Alternative speeds` : t`Alternative speeds, until ${{ time: soon(status.nextChangeAt, Date.now()) }}`,
          "aria-disabled": busy || undefined,
        }}
      >
        <AltSpeedsPanel
          status={status}
          busy={busy}
          hasSchedule={plan.has}
          loadError={plan.error}
          onSwitch={onChange}
          onChanged={onSaved}
          onDirty={setDirty}
          onClose={() => setOpen(false)}
        />
      </HoverPanel>
    </div>
  );
}

/** For those who can't change them: that they're on, and what that means. */
function AltSpeedsNote({ status, text }: { status: AltSpeedsStatus; text: string }) {
  return (
    <span className="statusbar-alt">
      <Trans>Alternative speeds:</Trans> <span className="statusbar-alt-on">{text}</span>{" "}
      <Tip label={t`About the alternative speed limits`}>
        <Trans>When on: download {ph({ downloadRate: limit(status.downloadRate) })}, upload {ph({ uploadRate: limit(status.uploadRate) })}, for the whole server.</Trans>
        {status.nextChangeAt !== null && (
          <>
            {" "}
            {status.held && <Trans>Switched by hand.</Trans>}{" "}
            <Trans>
              Scheduled to turn off: {ph({ at: formatDateTime(status.nextChangeAt) })} <small>({ph({ utc: formatUtc(status.nextChangeAt) })})</small>.
            </Trans>
          </>
        )}
      </Tip>
    </span>
  );
}
