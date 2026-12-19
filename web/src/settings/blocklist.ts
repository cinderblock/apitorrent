// What the settings page says about the blocklist in force. No React here.

import type { BlocklistSettings } from "../api/generated/BlocklistSettings";
import type { BlocklistStatus } from "../api/generated/BlocklistStatus";

function count(n: number, one: string, many: string): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

/** The status in sentences: what went wrong, if anything, and what's in force. */
export function blocklistLines(s: BlocklistStatus, enabled: boolean, when: (ms: number) => string): { text: string[]; problem: string | null } {
  const text: string[] = [];
  let problem: string | null = null;
  if (enabled) {
    if (s.updatedAt !== null) {
      const skipped = s.skipped > 0 ? ` ${count(s.skipped, "line", "lines")} couldn't be read and ${s.skipped === 1 ? "was" : "were"} left out.` : "";
      text.push(`Blocking ${count(s.ranges, "address range", "address ranges")}, updated ${when(s.updatedAt)}.${skipped}`);
    } else if (s.refreshing) {
      text.push("Loading the list for the first time.");
    } else {
      text.push("No list loaded yet, so nothing is blocked.");
    }
    if (s.error !== null && !s.refreshing) {
      const at = s.failedAt === null ? "" : ` at ${when(s.failedAt)}`;
      const kept = s.updatedAt === null ? "" : s.fromEarlierSource ? " Still using the list from the earlier source." : " Still using the last good list.";
      problem = `The refresh${at} failed: ${s.error}.${kept}`;
    }
    if (s.nextRefreshAt !== null) text.push(`${problem ? "Trying again" : "Next refresh"}: ${when(s.nextRefreshAt)}.`);
  }
  if (s.fixedRanges > 0) {
    text.push(`${enabled ? "Also blocking" : "Blocking"} ${count(s.fixedRanges, "address range", "address ranges")} from the server's --blocklist option.`);
  }
  return { text, problem };
}

/** What's wrong with the setting, as the daemon's own check would say (`blocklist::validate`). */
export function blocklistProblem(b: BlocklistSettings): string | null {
  if (!b.enabled) return null;
  const source = b.source.trim();
  if (source === "") return "The blocklist needs a file or a URL.";
  if (/^https?:\/\//i.test(source)) return URL.canParse(source) ? null : "The blocklist's URL can't be used.";
  // A full path on the server, which may run Windows or not.
  if (/^(\/|[a-z]:[\\/]|\\\\)/i.test(source)) return null;
  return "The blocklist must be an http:// or https:// URL, or the full path of a file on the server.";
}
