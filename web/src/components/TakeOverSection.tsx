// Settings → Import → Still in another client: imported torrents that the client they came from may
// still be running. Taking them over pauses them there (through the client's own remote
// control) and then runs them here. Resuming one torrent does the same for it.

import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState, type ReactNode } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, api } from "../api/client";
import type { ImportSource } from "../api/generated/ImportSource";
import { trackJob, useJob } from "../jobs";
import { Empty, SettingCard } from "../settings/controls";
import { useSpaceContext } from "../spaces/context";
import { CopyableValue } from "./CopyableValue";
import { ClientLoginFields, NO_LOGIN, loginOf, type LoginDraft } from "./ClientLoginFields";
import { clientName, leftStopped } from "./clients";
import type { JobRef } from "./importDialog";
import { JobProgress } from "./JobProgress";
import { SkippedList } from "./SkippedList";

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

const keyOf = (w: ImportSource) => `${w.client}:${w.configDir}`;

/** This space's admins. */
export function TakeOverSection() {
  const slug = useSpaceContext()?.current.slug ?? null;
  return (
    <SettingCard
      title={t`Still in another client`}
      description={t`Imported torrents stay paused here until they have stopped in the other client, so only one client runs each. Taking them over pauses each running torrent there, waits until it has stopped, then starts it here. Torrents already stopped there stay paused here. Close µTorrent and BitTorrent first, and BiglyBT or Vuze unless its Web Remote plugin is on. Resuming a single torrent takes over just that one.`}
    >
      <TakeOverList slug={slug} empty={<Empty><Trans>No imported torrent is waiting on another client.</Trans></Empty>} />
    </SettingCard>
  );
}

/** The space's torrents still waiting on another client, and the button that takes them over. `empty`: what to show with none; `hint`: what to say above them. */
export function TakeOverList({ slug, empty = null, hint = null }: { slug: string | null; empty?: ReactNode; hint?: ReactNode }) {
  const [waiting, setWaiting] = useState<ImportSource[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The logins typed for the clients that ask for one, by `keyOf`.
  const [logins, setLogins] = useState<Record<string, LoginDraft>>({});
  // The take-over started here: it runs in the background (the jobs tray shows it too).
  const [jobRef, setJobRef] = useState<JobRef | null>(null);
  const tracked = useJob(jobRef?.slug ?? null, jobRef?.id ?? null);
  const outcome = tracked?.job.outcome ?? null;
  const report = outcome?.kind === "takeOver" ? outcome.report : null;
  const running = tracked !== undefined && outcome === null;
  const load = useCallback(() => {
    api.importsWaiting(slug).then(setWaiting, (e: unknown) => setError(message(e)));
  }, [slug]);
  useEffect(load, [load]);
  // What's still waiting changes once the take-over ends.
  useEffect(() => {
    if (outcome !== null) load();
  }, [outcome, load]);

  async function takeOver() {
    setBusy(true);
    setError(null);
    try {
      const given = (waiting ?? []).flatMap((w) => {
        const login = loginOf(logins[keyOf(w)] ?? NO_LOGIN);
        return login ? [{ client: w.client, configDir: w.configDir, login }] : [];
      });
      const job = await api.startTakeOver(slug, given);
      trackJob(slug, job);
      setJobRef({ slug, id: job.id });
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }

  const total = waiting?.reduce((n, w) => n + w.torrents, 0) ?? 0;
  return (
    <>
      {waiting?.length === 0 && !report && empty}
      {total > 0 && !running && hint}
      {waiting && waiting.length > 0 && (
        <ul className="outcomes">
          {waiting.map((w) => (
            <li key={keyOf(w)}>
              {clientName(w.client)}, <CopyableValue value={w.configDir} what={t`folder path`} openFolder />: {plural({ torrents: w.torrents }, { one: "# torrent", other: "# torrents" })}
              <ClientLoginFields
                client={w.client}
                reach={w.reach}
                draft={logins[keyOf(w)] ?? NO_LOGIN}
                setDraft={(d) => setLogins({ ...logins, [keyOf(w)]: d })}
              />
            </li>
          ))}
        </ul>
      )}
      {total > 0 && !running && (
        <div>
          <button type="button" disabled={busy} onClick={() => void takeOver()}>
            {busy ? t`Starting…` : t`Take over all ${total}`}
          </button>
        </div>
      )}
      {running && tracked && <JobProgress job={tracked.job} />}
      {outcome?.kind === "failed" && <p className="error-text">{said(outcome.message)}</p>}
      {report && (
        <p className={report.skipped.length > 0 ? "error-text" : "ok-text"}>
          {report.takenOver + report.leftStopped > 0 &&
            plural({ count: report.takenOver + report.leftStopped }, { one: "Took over # torrent.", other: "Took over # torrents." })}
          {report.takenOver + report.leftStopped + report.skipped.length === 0 && t`Nothing was left to take over.`}
          {report.leftStopped > 0 && ` ${leftStopped(report.leftStopped)}`}
          {report.skipped.length > 0 && ` ${t`${{ count: report.skipped.length }} couldn't be taken over, and stayed paused:`}`}
        </p>
      )}
      {report && <SkippedList skipped={report.skipped} />}
      {error && <p className="error-text">{said(error)}</p>}
    </>
  );
}
