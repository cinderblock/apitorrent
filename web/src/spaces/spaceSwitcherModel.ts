import { plural, t as tr } from "@lingui/core/macro";

import type { SpaceStats } from "../api/generated/SpaceStats";
import type { SpaceView } from "../api/generated/SpaceView";

/** Number of curated accent tones defined in `spaceSwitcher.css`. */
export const SPACE_TONE_COUNT = 8;

/**
 * Deterministic color tone index (0..7) for a space's monogram badge.
 * `default` always takes tone 0 (the neutral/accent anchor); other slugs hash stably.
 */
export function spaceTone(slug: string): number {
  if (slug === "default") return 0;
  let hash = 2166136261;
  for (let i = 0; i < slug.length; i++) {
    hash ^= slug.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return 1 + (Math.abs(hash) % (SPACE_TONE_COUNT - 1));
}

/**
 * Compact 1–2 character monogram for a space avatar:
 * - Multi-word names take the initials of the first two words ("Linux ISOs" -> "LI").
 * - Short single-word names/acronyms of 2 chars keep both ("TV" -> "TV", "4K" -> "4K").
 * - Longer single-word names take their first character ("Movies" -> "M").
 */
export function spaceInitials(name: string, slug: string): string {
  const words = name
    .trim()
    .split(/[\s\-_/]+/)
    .map((w) => w.replace(/^[^a-zA-Z0-9]+|[^a-zA-Z0-9]+$/g, ""))
    .filter(Boolean);
  if (words.length >= 2) {
    return (words[0]![0]! + words[1]![0]!).toUpperCase();
  }
  const single = words[0] ?? slug.trim();
  if (!single) return "?";
  if (single.length <= 2) return single.toUpperCase();
  return single[0]!.toUpperCase();
}

/** Filter spaces by matching every whitespace-separated word against name, slug, or description. */
export function filterSpaces(spaces: readonly SpaceView[], query: string): SpaceView[] {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (terms.length === 0) return [...spaces];
  return spaces.filter((s) => {
    const haystack = `${s.name} ${s.slug} ${s.description}`.toLowerCase();
    return terms.every((t) => haystack.includes(t));
  });
}

export interface SpacesSummary {
  hasStats: boolean;
  torrents: number;
  downloading: number;
  seeding: number;
  errors: number;
  downloadRate: number;
  uploadRate: number;
  /** Errors in spaces other than the currently open space. */
  otherErrors: number;
  /** Downloading torrents in spaces other than the currently open space. */
  otherDownloading: number;
}

/** Aggregate live stats across all visible spaces, plus attention signals for other spaces. */
export function summarizeSpaces(spaces: readonly SpaceView[], currentSlug: string): SpacesSummary {
  let hasStats = false;
  let torrents = 0;
  let downloading = 0;
  let seeding = 0;
  let errors = 0;
  let downloadRate = 0;
  let uploadRate = 0;
  let otherErrors = 0;
  let otherDownloading = 0;

  for (const s of spaces) {
    const st: SpaceStats | undefined = s.stats;
    if (!st) continue;
    hasStats = true;
    torrents += st.torrents;
    downloading += st.downloading;
    seeding += st.seeding;
    errors += st.errors;
    downloadRate += st.downloadRate;
    uploadRate += st.uploadRate;
    if (s.slug !== currentSlug) {
      otherErrors += st.errors;
      otherDownloading += st.downloading;
    }
  }

  return {
    hasStats,
    torrents,
    downloading,
    seeding,
    errors,
    downloadRate,
    uploadRate,
    otherErrors,
    otherDownloading,
  };
}

export type SpaceActivity = "error" | "downloading" | "transferring" | "idle";

/** Highest-priority activity signal for a space's status dot. */
export function spaceActivity(stats: SpaceStats | undefined): SpaceActivity {
  if (!stats) return "idle";
  if (stats.errors > 0) return "error";
  if (stats.downloading > 0 || stats.downloadRate > 0) return "downloading";
  if (stats.uploadRate > 0) return "transferring";
  return "idle";
}

export function formatTorrentCount(count: number): string {
  if (count === 0) return tr`Empty`;
  return plural(count, { one: "# torrent", other: "# torrents" });
}
