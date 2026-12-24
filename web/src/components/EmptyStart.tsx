import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import { navigate } from "../router";
import { CLIENTS, clientNames } from "./clients";
import { FoundClients } from "./FoundClients";
import { formatNumber, formatPercentage } from "../i18n/format";

/** The torrent list of a space with no torrents yet: the ways to add some. */
export function EmptyStart({ mayWrite, mayImport, narrow, onAdd, onImport }: { mayWrite: boolean; mayImport: boolean; narrow: boolean; onAdd: () => void; onImport: () => void }) {
  if (!mayWrite) return <><Trans>No downloads in this space yet.</Trans></>;
  return (
    <div className="empty-start">
      <p><Trans>No downloads here yet.</Trans></p>
      <p>
        {narrow ? t`Use Add for a .torrent file, a magnet link, or a link to any file.` : t`Drop a .torrent file anywhere, use Add for a magnet link or a link to any file, or open a magnet link from your browser.`}
      </p>
      <div className="actions">
        <button type="button" className="primary" onClick={onAdd}>
          <Trans>Add download…</Trans>
        </button>
        {mayImport && (
          <button type="button" onClick={onImport}>
            <Trans>Import from another client…</Trans>
          </button>
        )}
      </div>
      {mayImport && (
        <FoundClients>
          <p className="muted"><Trans>The import finds {ph({ clients: clientNames(CLIENTS.map((c) => c.kind)) })} on this server, and keeps each torrent&apos;s files, progress, and labels.</Trans></p>
        </FoundClients>
      )}
      {mayImport && (
        <p className="muted">
          <Trans>Is your client on another machine?</Trans>{" "}
          <button type="button" className="link" onClick={() => navigate("/settings/import")}><Trans>Move its torrents here</Trans></button>
        </p>
      )}
    </div>
  );
}

/** "Loading 1,200 of 9,800 torrents…", while a snapshot arrives in parts. */
export function loadingText({ received, total }: { received: number; total: number }): string {
  return t`Loading ${{ received: formatNumber(received) }} of ${{ total: formatNumber(total) }} torrents…`;
}

/** The status chip's short form: "Loading 12%". */
export function loadingCount({ received, total }: { received: number; total: number }): string {
  return t`Loading ${{ percent: formatPercentage(Math.floor((100 * received) / Math.max(total, 1))) }}`;
}
