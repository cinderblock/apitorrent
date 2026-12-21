import { ph } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import { AppUpdateNotice } from "./AppUpdateNotice";
import { formatBytes, formatPercent } from "../format";
import { desktop } from "./bridge";
import { dismissNotice, useNotices } from "./notices";
import { useSaves } from "./saves";

/** Messages from the desktop app, in the corner until dismissed. */
export function DesktopNotices() {
  const notices = useNotices();
  const saves = useSaves();
  return (
    <div className="desktop-notices" role="status">
      <AppUpdateNotice />
      {saves.map((s) => (
        <div key={s.id} className="desktop-notice">
          <span>
            <Trans>Saving {ph({ name: s.name })}</Trans>
            <span className="muted" aria-hidden="true"> {s.total ? formatPercent(s.done / s.total) : formatBytes(s.done)}</span>
          </span>
          <button type="button" className="link" onClick={() => void desktop.stopSaving(s.id)}>
            <Trans>Stop</Trans>
          </button>
        </div>
      ))}
      {notices.map((n) => (
        <div key={n.id} className="desktop-notice">
          <span>{n.text}</span>
          <button type="button" className="link" onClick={() => dismissNotice(n.id)}>
            <Trans>Dismiss</Trans>
          </button>
        </div>
      ))}
    </div>
  );
}
