// The torrents on other indexers that have files which are here: each with what is known about
// it, and buttons to add it or take it off the list. In the dialog of one torrent, and in the
// settings for all.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import { said } from "../i18n/said";
import type { CrossSeedMatch } from "../api/generated/CrossSeedMatch";
import { isDesktop } from "../desktop/bridge";
import { formatBytes } from "../format";
import { addLabel, describeMatch, missingFiles } from "./crossSeedModel";
import "./crossSeed.css";

export interface ShownMatch {
  /** The torrent whose files it has. */
  torrent: string;
  /** Its name, where the list is about more than one. */
  torrentName?: string;
  found: CrossSeedMatch;
}

export function CrossSeedMatches({
  matches,
  busy,
  onAdd,
  onDismiss,
}: {
  matches: readonly ShownMatch[];
  busy: boolean;
  onAdd: (torrent: string, match: string) => void;
  onDismiss: (torrent: string, match: string) => void;
}) {
  return (
    <ul className="cross-seed-list">
      {matches.map(({ torrent, torrentName, found: m }) => {
        const { text, tone } = describeMatch(m);
        return (
          <li key={`${torrent}/${m.id}`}>
            <div className="cross-seed-main">
              <span className="cross-seed-name" dir="auto">{m.name}</span>
              <span className="muted">
                {m.indexer} · {formatBytes(m.size)}
                {m.private && (
                  <>
                    {" · "}
                    <Trans>private</Trans>
                  </>
                )}
                {m.details && (
                  <>
                    {" · "}
                    {/* The desktop app opens it in the browser when its window would navigate away. */}
                    <a href={m.details} rel="noreferrer noopener" {...(isDesktop() ? {} : { target: "_blank" })}>
                      <Trans>Details</Trans>
                    </a>
                  </>
                )}
              </span>
              {torrentName !== undefined && (
                <span className="muted">
                  <Trans>Shares files with {ph({ name: torrentName })}</Trans>
                </span>
              )}
              <span className={tone === "ok" ? "ok-text" : tone === "warn" ? "error-text" : undefined}>{said(text)}</span>
              {!m.added && m.missing.length > 0 && (
                <ul className="muted cross-seed-missing">
                  {missingFiles(m).map((name, i) => (
                    <li key={i} dir="auto">{name}</li>
                  ))}
                </ul>
              )}
            </div>
            <div className="cross-seed-actions">
              {!m.added && (
                <button type="button" disabled={busy} onClick={() => onAdd(torrent, m.id)}>
                  {addLabel(m)}
                </button>
              )}
              <button type="button" disabled={busy} aria-label={t`Take ${{ name: m.name }} off the list`} onClick={() => onDismiss(torrent, m.id)}>
                <Trans>Dismiss</Trans>
              </button>
            </div>
          </li>
        );
      })}
    </ul>
  );
}
