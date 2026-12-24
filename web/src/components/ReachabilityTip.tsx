import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import type { PortForwardStatus } from "../api/generated/PortForwardStatus";
import type { Reachability } from "../api/generated/Reachability";
import { CopyableValue } from "./CopyableValue";
import { portForwardDetail, reachSections } from "./reachability";

/**
 * Tabular breakdown in the panel of the status bar's peer port, above the buttons that check it.
 */
export function ReachabilityTip({
  reachability,
  portForward,
  now = Date.now(),
  name,
  footnote = true,
}: {
  reachability: Reachability;
  portForward: PortForwardStatus | null;
  now?: number;
  /** The network interface, when there are several. */
  name?: string;
  footnote?: boolean;
}) {
  const sections = reachSections(reachability, now);
  const hasRows = sections.some((s) => s.rows.length > 0);
  const forward = portForward ? portForwardDetail(portForward) : null;

  return (
    <span className="reach-tip-body">
      {name && <strong dir="auto">{name}</strong>}
      {sections.length > 0 && (
        <span className="reach-grid" role={hasRows ? "table" : undefined} aria-label={hasRows ? t`Peer port reachability` : undefined}>
          {hasRows && (
            <span className="reach-head" role="row">
              <span className="reach-th" role="columnheader">
                <Trans>Protocol</Trans>
              </span>
              <span className="reach-th reach-th-num" role="columnheader">
                <Trans>Port</Trans>
              </span>
              <span className="reach-th" role="columnheader">
                <Trans>Status</Trans>
              </span>
              <span className="reach-th" role="columnheader">
                <Trans>Detail</Trans>
              </span>
            </span>
          )}
          {sections.map((section) => (
            <span key={section.label} className="reach-section" role={hasRows ? "rowgroup" : undefined}>
              <span className="reach-family">
                <span className="reach-family-name">{section.label}</span>
                {section.address ? (
                  <CopyableValue value={section.address} what={t`IP address`} className="reach-family-ip" />
                ) : (
                  <span className="muted">{t`public address unknown`}</span>
                )}
              </span>
              {section.doubleNatWarning && <span className="reach-nat-warn">{section.doubleNatWarning}</span>}
              {section.rows.map((row) => (
                <span key={row.protocol} className="reach-row" role="row">
                  <span className="reach-proto" role="cell">
                    {row.protocol}
                  </span>
                  <span className={row.port === null ? "reach-port muted" : "reach-port"} role="cell">
                    {row.port ?? "—"}
                  </span>
                  <span className={`reach-status reach-${row.tone}`} role="cell">
                    {row.status}
                  </span>
                  <span className="reach-detail" role="cell">
                    {row.notes.map((note) => (
                      <span key={note} className="reach-note">
                        {note}
                      </span>
                    ))}
                  </span>
                </span>
              ))}
            </span>
          ))}
        </span>
      )}
      {forward && (
        <span className="reach-forward">
          <span className="reach-forward-label"><Trans>Router forward</Trans></span>
          <span className="reach-forward-value">
            <span className={`reach-${forward.tone}`}>{forward.status}</span>
            {forward.note && <span className="muted"> — {forward.note}</span>}
          </span>
        </span>
      )}
      {footnote && <span className="reach-footnote">
        <Trans>
          An incoming connection proves a port open. Until one comes, apitorrent can&apos;t tell a closed port from a quiet
          swarm. A check asks the service you pick to connect back to this port at the server&apos;s public address.
        </Trans>
      </span>}
    </span>
  );
}
