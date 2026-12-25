// The programs the server runs when torrents are added or finish. For looking at only: they are
// options of the daemon, so that signing in here is never enough to run something there.

import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { said } from "../i18n/said";
import { api } from "../api/client";
import type { ProgramsStatus } from "../api/generated/ProgramsStatus";
import { SettingCard, SettingRow } from "./controls";

/** Shown only when the server runs a program. */
export function ProgramsCard() {
  const [programs, setPrograms] = useState<ProgramsStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.programs().then(setPrograms, (e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  }, []);
  return <ProgramsView programs={programs} error={error} />;
}

/** The card itself, from what the server said. */
export function ProgramsView({ programs, error }: { programs: ProgramsStatus | null; error: string | null }) {
  if (!error && !programs?.onAdded && !programs?.onFinished) return null;
  return (
    <SettingCard
      title={t`Programs`}
      description={
        <Trans>
          Programs the server runs when a download is added or finishes. They are set when it is started, with <code>--on-added</code> and{" "}
          <code>--on-finished</code>, and can&apos;t be changed from the web UI or the API. Their arguments aren&apos;t shown.
        </Trans>
      }
    >
      {error && <p className="error-text">{said(error)}</p>}
      {programs?.onAdded && (
        <SettingRow label={t`When a download is added`} wide>
          <code>{programs.onAdded}</code>
        </SettingRow>
      )}
      {programs?.onFinished && (
        <SettingRow label={t`When a download finishes`} wide>
          <code>{programs.onFinished}</code>
        </SettingRow>
      )}
    </SettingCard>
  );
}
