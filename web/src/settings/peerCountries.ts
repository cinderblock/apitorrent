// What the settings page says about the database peers' countries are looked up in. No React.

import { t } from "@lingui/core/macro";

import type { PeerCountriesSettings } from "../api/generated/PeerCountriesSettings";
import type { PeerCountriesStatus } from "../api/generated/PeerCountriesStatus";
import { formatLocale } from "../i18n/format";

/** Databases are made for a day, not for a moment: the date is the same in any time zone. */
function madeOn(ms: number): string {
  return new Date(ms).toLocaleDateString(formatLocale(), { dateStyle: "medium", timeZone: "UTC" });
}

export function countriesLines(s: PeerCountriesStatus): { text: string | null; problem: string | null } {
  const problem = s.error === null ? null : t`Countries can't be shown: ${{ error: s.error }}`;
  if (s.downloading) return { text: t`Downloading the database…`, problem: null };
  if (s.database !== null) {
    const made = s.builtAt ? madeOn(s.builtAt) : null;
    return { text: made ? t`Using ${{ database: s.database }}, made on ${made}.` : t`Using ${{ database: s.database }}.`, problem };
  }
  return { text: problem ? null : t`No database loaded yet. It loads when someone looks at a torrent with peers.`, problem };
}

/** What's wrong with the setting, as the server's own check would say (`countries::validate`). */
export function countriesProblem(c: PeerCountriesSettings): string | null {
  const file = c.file.trim();
  // A full path on the server, which may run Windows or not.
  if (!c.enabled || file === "" || /^(\/|[a-z]:[\\/]|\\\\)/i.test(file)) return null;
  return t`The file with peers' countries must be a full path on the server.`;
}
