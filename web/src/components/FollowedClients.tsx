// Settings → Import: the clients whose new torrents are imported as they appear, how that goes,
// and how to change or stop it. The import wizard starts it.

import { ph, plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useCallback, useEffect, useState } from "react";

import { said } from "../i18n/said";
import { ApiRequestError, api } from "../api/client";
import type { FollowedClient } from "../api/generated/FollowedClient";
import { formatDateTime } from "../format";
import { useSpaceContext } from "../spaces/context";
import { clientInfo } from "./clients";
import { CopyableValue } from "./CopyableValue";
import { SkippedList } from "./SkippedList";

const REFRESH_MS = 10_000;

function message(e: unknown): string {
  return e instanceof ApiRequestError ? e.message : String(e);
}

/** What becomes of a new torrent: it waits here, or it is taken over. */
export function ArrivalChoice({ takeOver, setTakeOver, client }: { takeOver: boolean; setTakeOver: (on: boolean) => void; client: string }) {
  return (
    <div className="segmented" role="radiogroup" aria-label={t`New torrents from ${client}`}>
      <button type="button" role="radio" aria-checked={!takeOver} onClick={() => setTakeOver(false)}>
        <Trans>Wait here, paused</Trans>
      </button>
      <button type="button" role="radio" aria-checked={takeOver} onClick={() => setTakeOver(true)}>
        <Trans>Take over automatically</Trans>
      </button>
    </div>
  );
}

/** What that choice means for this client. */
export function arrivalWords(client: string, takeOver: boolean, closeFirst: boolean): string {
  if (!takeOver) return t`Each one is added here, paused. Nothing changes in ${client} until you take it over.`;
  return closeFirst
    ? t`Each one waits here, paused, until ${client} is closed. Then the ones that were running there start here.`
    : t`Each one is stopped in ${client}, then started here if it was running there. If ${client} requires a login, the torrent waits here, paused, because apitorrent doesn't store logins.`;
}

/** The space's followed clients. Nothing when there are none. */
export function FollowedClients() {
  const slug = useSpaceContext()?.current.slug ?? null;
  const [followed, setFollowed] = useState<readonly FollowedClient[]>([]);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => {
    api.followedClients(slug).then(
      (f) => {
        setFollowed(f);
        setError(null);
      },
      (e: unknown) => setError(message(e)),
    );
  }, [slug]);
  useEffect(() => {
    load();
    const timer = setInterval(load, REFRESH_MS);
    return () => clearInterval(timer);
  }, [load]);

  function change(what: Promise<void>) {
    what.then(load, (e: unknown) => setError(message(e)));
  }

  return (
    <FollowedClientsView
      followed={followed}
      error={error}
      onTakeOver={(id, takeOver) => change(api.updateFollowedClient(id, { takeOver }, slug))}
      onStop={(id) => change(api.unfollowClient(id, slug))}
    />
  );
}

/** The list itself, from what the server said. */
export function FollowedClientsView({
  followed,
  error,
  onTakeOver,
  onStop,
}: {
  followed: readonly FollowedClient[];
  error: string | null;
  onTakeOver: (id: number, takeOver: boolean) => void;
  onStop: (id: number) => void;
}) {
  if (followed.length === 0 && !error) return null;
  return (
    <div className="found-cards">
      {followed.map((f) => {
        const { name, closeFirst = false } = clientInfo(f.client);
        return (
          <section key={f.id} className="found-card" aria-label={t`New torrents from ${name}`}>
            <div className="found-card-head">
              <strong><Trans>Importing new torrents from {name}</Trans></strong>
              <CopyableValue value={f.configDir} what={t`folder path`} openFolder />
            </div>
            <p className="muted">
              {f.imported === 0
                ? t`No torrents imported yet.`
                : plural({ count: f.imported }, { one: "# torrent imported.", other: "# torrents imported." })}{" "}
              {f.lastImport !== null && <Trans>Last imported: {ph({ date: formatDateTime(f.lastImport) })}.</Trans>}{" "}
              {f.lastChecked === null ? t`Not checked yet.` : <Trans>Last checked: {ph({ date: formatDateTime(f.lastChecked) })}.</Trans>}
            </p>
            {f.problem && <p className="error-text">{said(f.problem)}</p>}
            {f.waiting.length > 0 && (
              <div className="found-card-note">
                <span><Trans>Not imported or taken over yet. apitorrent keeps trying.</Trans></span>
                <SkippedList skipped={f.waiting} />
              </div>
            )}
            {f.warnings.length > 0 && (
              <ul className="outcomes muted">
                {f.warnings.map((w) => (
                  <li key={w}>{said(w)}</li>
                ))}
              </ul>
            )}
            <ArrivalChoice takeOver={f.takeOver} setTakeOver={(on) => onTakeOver(f.id, on)} client={name} />
            <p className="muted">{arrivalWords(name, f.takeOver, closeFirst)}</p>
            <div>
              <button type="button" onClick={() => onStop(f.id)}>
                <Trans>Stop importing new torrents</Trans>
              </button>
            </div>
          </section>
        );
      })}
      {error && <p className="error-text">{said(error)}</p>}
    </div>
  );
}
