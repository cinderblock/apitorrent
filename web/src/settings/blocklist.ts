// What the settings page says about the blocklist in force. No React here.

import { plural, t } from "@lingui/core/macro";

import type { BlocklistSettings } from "../api/generated/BlocklistSettings";
import type { BlocklistStatus } from "../api/generated/BlocklistStatus";

/** The status in sentences: what went wrong, if anything, and what's in force. */
export function blocklistLines(s: BlocklistStatus, enabled: boolean, when: (ms: number) => string): { text: string[]; problem: string | null } {
  const text: string[] = [];
  let problem: string | null = null;
  if (enabled) {
    if (s.updatedAt !== null) {
      const blocking = t`Blocking ${plural({ ranges: s.ranges }, { one: "# address range", other: "# address ranges" })}, updated ${{ when: when(s.updatedAt) }}.`;
      const skipped = plural(s.skipped, { one: "# line couldn't be read and was left out.", other: "# lines couldn't be read and were left out." });
      text.push(s.skipped > 0 ? `${blocking} ${skipped}` : blocking);
    } else if (s.refreshing) {
      text.push(t`Loading the list for the first time.`);
    } else {
      const others = s.fixedRanges > 0 || s.plugins.length > 0;
      text.push(others ? t`This list isn't loaded yet.` : t`No list loaded yet, so nothing is blocked.`);
    }
    if (s.error !== null && !s.refreshing) {
      const { error } = s;
      problem = s.failedAt === null ? t`Refresh failed: ${error}.` : t`Refresh failed (${{ when: when(s.failedAt) }}): ${error}.`;
      if (s.updatedAt !== null) problem += ` ${s.fromEarlierSource ? t`Still using the list from the earlier source.` : t`Still using the last good list.`}`;
    }
    if (s.nextRefreshAt !== null) {
      const next = when(s.nextRefreshAt);
      text.push(problem ? t`Trying again: ${next}.` : t`Next refresh: ${next}.`);
    }
  }
  let already = enabled && s.updatedAt !== null;
  if (s.fixedRanges > 0) {
    const ranges = plural(s.fixedRanges, { one: "# address range", other: "# address ranges" });
    text.push(already ? t`Also blocking ${ranges} from the server's --blocklist option.` : t`Blocking ${ranges} from the server's --blocklist option.`);
    already = true;
  }
  for (const p of s.plugins) {
    const ranges = plural(p.ranges, { one: "# address range", other: "# address ranges" });
    const { plugin } = p;
    const time = when(p.updatedAt);
    text.push(already ? t`Also blocking ${ranges} from the ${plugin} plugin, updated ${time}.` : t`Blocking ${ranges} from the ${plugin} plugin, updated ${time}.`);
    already = true;
  }
  return { text, problem };
}

/** What's wrong with the setting, as the daemon's own check would say (`blocklist::validate`). */
export function blocklistProblem(b: BlocklistSettings): string | null {
  if (!b.enabled) return null;
  const source = b.source.trim();
  if (source === "") return t`The blocklist needs a file or a URL.`;
  if (/^https?:\/\//i.test(source)) return URL.canParse(source) ? null : t`The blocklist's URL isn't valid.`;
  // A full path on the server, which may run Windows or not.
  if (/^(\/|[a-z]:[\\/]|\\\\)/i.test(source)) return null;
  return t`The blocklist must be an http:// or https:// URL, or the full path of a file on the server.`;
}
