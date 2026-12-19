import type { ImportSkip } from "../api/generated/ImportSkip";

/** Torrents that stayed behind, with why: a reason they share is said once. */
export function SkippedList({ skipped }: { skipped: readonly ImportSkip[] }) {
  const byReason = new Map<string, string[]>();
  for (const s of skipped) byReason.set(s.reason, [...(byReason.get(s.reason) ?? []), s.name]);
  if (byReason.size === 0) return null;
  return (
    <ul className="outcomes">
      {[...byReason].map(([reason, names]) => (
        <li key={reason}>
          {names.join(", ")}: <span className="muted">{reason}</span>
        </li>
      ))}
    </ul>
  );
}
