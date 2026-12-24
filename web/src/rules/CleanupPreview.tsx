// What a clean-up rule would do now, and what it did.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useState } from "react";

import type { CleanupAction } from "../api/generated/CleanupAction";
import type { CleanupLogEntry } from "../api/generated/CleanupLogEntry";
import type { DryRun } from "../api/generated/DryRun";
import { formatBytes } from "../format";
import { capitalized, listAnd } from "../i18n/list";
import { describeAction, describeDone, describeHold, describeReason } from "./cleanup";
import { When } from "./When";

/** How many rows show before someone asks for the rest. */
const SHOWN = 20;

/** Every torrent a rule matches, why, and what happens to it. Nothing has been changed. */
export function CleanupPreview({ dry, action }: { dry: DryRun; action: CleanupAction }) {
  const [all, setAll] = useState(false);
  const entries = dry.cleanup;
  const acts = entries.filter((e) => e.hold === null);
  const bytes = formatBytes(acts.reduce((sum, e) => sum + e.size, 0));
  const shown = all ? entries : entries.slice(0, SHOWN);
  return (
    <div className="dry-run" aria-live="polite">
      <p>
        {acts.length === 0
          ? t`It would do nothing now, out of ${plural({ count: dry.considered }, { one: "# torrent", other: "# torrents" })}.`
          : plural(
              { count: acts.length },
              {
                one: `It would act on # torrent now (${bytes}): ${{ action: describeAction(action) }}.`,
                other: `It would act on # torrents now (${bytes}): ${{ action: describeAction(action) }}.`,
              },
            )}{" "}
        <span className="muted"><Trans>Nothing has been changed.</Trans></span>
      </p>
      {entries.length > 0 && (
        <table className="list">
          <thead>
            <tr>
              <th><Trans>Torrent</Trans></th>
              <th><Trans>Why</Trans></th>
              <th><Trans>What happens</Trans></th>
            </tr>
          </thead>
          <tbody>
            {shown.map((e) => (
              <tr key={e.torrentId} className={e.hold ? "cleanup-held" : "cleanup-acts"}>
                <td>
                  {e.name}
                  <div className="muted rule-source">{formatBytes(e.size)}</div>
                </td>
                <td>{capitalized(listAnd(e.reasons.map(describeReason)))}</td>
                <td>{e.hold ? describeHold(e.hold) : capitalized(describeAction(action))}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {entries.length > shown.length && (
        <button type="button" className="link" onClick={() => setAll(true)}>
          <Trans>Show all {ph({ count: entries.length })}</Trans>
        </button>
      )}
    </div>
  );
}

/** What a rule did, newest first. */
export function CleanupLog({ log }: { log: CleanupLogEntry[] }) {
  const [all, setAll] = useState(false);
  if (log.length === 0) return null;
  const shown = all ? log : log.slice(0, 5);
  return (
    <>
      <table className="list">
        <thead>
          <tr>
            <th><Trans>Torrent</Trans></th>
            <th><Trans>Why</Trans></th>
            <th><Trans>What it did</Trans></th>
            <th><Trans>When</Trans></th>
          </tr>
        </thead>
        <tbody>
          {shown.map((e) => (
            <tr key={`${e.at}\n${e.torrentId}`}>
              <td dir="auto">{e.name}</td>
              <td>{capitalized(listAnd(e.reasons.map(describeReason)))}</td>
              <td>
                {e.error === null ? (
                  describeDone(e.action)
                ) : (
                  <span className="error-text">{t`Couldn't ${{ action: describeAction(e.action) }}: ${{ error: e.error }}`}</span>
                )}
              </td>
              <td>
                <When ms={e.at} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {log.length > shown.length && (
        <button type="button" className="link" onClick={() => setAll(true)}>
          <Trans>Show all {ph({ count: log.length })}</Trans>
        </button>
      )}
    </>
  );
}
