// Cross-seeding in words: where a torrent's search is, and what is known about each match.

import { plural, t } from "@lingui/core/macro";

import type { CrossSeedMatch } from "../api/generated/CrossSeedMatch";
import type { CrossSeedSettings } from "../api/generated/CrossSeedSettings";
import type { CrossSeedState } from "../api/generated/CrossSeedState";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatBytes, formatDateTime, formatTime } from "../format";
import { isFullPath } from "./fileSettings";

/** The server's limits for the pause between searches. */
export const MIN_PAUSE_SECS = 30;
export const MAX_PAUSE_SECS = 86_400;

/**
 * Only what is here whole can be looked for elsewhere, and only what isn't kept to I2P: indexers
 * are on the Internet.
 */
export function canCrossSeed(t: Pick<TorrentSummary, "size" | "progress" | "network">): boolean {
  return t.size > 0 && t.progress >= 1 && t.network !== "i2p";
}

/** Where the search is, or when the last one was. */
export function describeSearch(s: CrossSeedState): string {
  switch (s.phase) {
    case "waiting":
      return s.startsAt === null
        ? t`Waiting for its turn.`
        : t`Waiting for its turn, no earlier than ${{ time: formatTime(s.startsAt) }}. Searches are spaced out so that no indexer gets too many requests.`;
    case "searching":
      return t`Searching your indexers…`;
    case "comparing":
      return t`Comparing files in the search results…`;
    case "idle":
      break;
  }
  if (s.searchedAt === null) return t`Not searched for yet.`;
  const time = formatDateTime(s.searchedAt);
  return s.matches.length === 0 ? t`Searched ${{ time }}. No matches found.` : t`Searched ${{ time }}.`;
}

/** What is known about a match, and what adding it would do. */
export function describeMatch(m: CrossSeedMatch): { text: string; tone: "ok" | "muted" | "warn" } {
  if (m.added) return { text: t`Added. It reuses the files you have.`, tone: "ok" };
  const here = formatBytes(m.here);
  const size = formatBytes(m.size);
  const partly =
    m.missingCount === 0
      ? ""
      : plural(
          { count: m.missingCount },
          {
            one: `You have ${{ here }} of ${{ size }}. # file is missing or different.`,
            other: `You have ${{ here }} of ${{ size }}. # files are missing or different.`,
          },
        );
  const also = (text: string) => (partly === "" ? text : `${text} ${partly}`);
  switch (m.obstacle) {
    case "incomplete":
      return { text: partly, tone: "muted" };
    case "otherDrive":
      return {
        text: also(
          t`Its files can't be linked to the folder for matches, usually because that is on another drive. Adding it makes a copy of up to ${{ size }}, if the library settings allow copying.`,
        ),
        tone: "muted",
      };
    case "failed":
      return { text: also(t`It couldn't be added. The server's log says why.`), tone: "warn" };
    case null:
      return { text: t`It was added, and removed since.`, tone: "muted" };
  }
}

/** The button that adds a match. */
export function addLabel(m: CrossSeedMatch): string {
  switch (m.obstacle) {
    case "incomplete":
      return t`Add and download the rest`;
    case "otherDrive":
      return t`Add a copy`;
    case "failed":
      return t`Try again`;
    case null:
      return t`Add again`;
  }
}

/** The files that are missing, by name as far as they are known, then how many more there are. */
export function missingFiles(m: CrossSeedMatch): string[] {
  const more = m.missingCount - m.missing.length;
  return more > 0 ? [...m.missing, plural({ more }, { one: "and # more", other: "and # more" })] : m.missing;
}

/** The server's own checks (`cross_seed::validate`). */
export function crossSeedProblem(s: CrossSeedSettings): string | null {
  if (s.pauseSecs < MIN_PAUSE_SECS || s.pauseSecs > MAX_PAUSE_SECS) {
    return t`The pause between cross-seed searches must be ${{ min: MIN_PAUSE_SECS }} to ${{ max: MAX_PAUSE_SECS }} seconds.`;
  }
  if (s.perDay < 1) return t`Cross-seeding needs at least one search per indexer a day.`;
  const folder = s.folder.trim();
  return folder !== "" && !isFullPath(folder) ? t`The folder for cross-seeds must be a full path: ${folder}` : null;
}
