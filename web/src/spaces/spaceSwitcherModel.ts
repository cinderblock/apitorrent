import { plural, t as tr } from "@lingui/core/macro";

import type { SpaceStats } from "../api/generated/SpaceStats";
import type { SpaceView } from "../api/generated/SpaceView";

const COLORS = ["slate", "blue", "green", "violet", "amber", "cyan", "rose", "indigo"] as const;

/** The badge colors, as the server names them. Each one's place is its `.space-tone-N`. */
export function spaceColors(): { id: string; label: string; tone: number }[] {
  const labels: Record<(typeof COLORS)[number], string> = {
    slate: tr({ message: "Slate", context: "color" }),
    blue: tr({ message: "Blue", context: "color" }),
    green: tr({ message: "Green", context: "color" }),
    violet: tr({ message: "Violet", context: "color" }),
    amber: tr({ message: "Amber", context: "color" }),
    cyan: tr({ message: "Cyan", context: "color" }),
    rose: tr({ message: "Rose", context: "color" }),
    indigo: tr({ message: "Indigo", context: "color" }),
  };
  return COLORS.map((id, tone) => ({ id, label: labels[id], tone }));
}

/** Number of curated accent tones defined in `spaceSwitcher.css`. */
export const SPACE_TONE_COUNT = COLORS.length;

/**
 * Color tone index (0..7) for a space's monogram badge.
 * Uses the space's explicit `color` when set; otherwise `default` takes tone 0 and other
 * slugs hash stably.
 */
export function spaceTone(slug: string, color?: string | null): number {
  const chosen = COLORS.findIndex((c) => c === color);
  if (chosen >= 0) return chosen;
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
 * - Uses the custom `icon` when set.
 * - Multi-word names take the initials of the first two words ("Linux ISOs" -> "LI").
 * - Short single-word names/acronyms of 2 chars keep both ("TV" -> "TV", "4K" -> "4K").
 * - Longer single-word names take their first character ("Movies" -> "M").
 */
export function spaceInitials(name: string, slug: string, icon?: string | null): string {
  const custom = icon?.trim();
  if (custom) return custom;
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

/** What is wrong with a badge's icon, by the server's rule. Empty is fine: the initials. */
export function validateSpaceIcon(raw: string): string | null {
  const s = raw.trim();
  const scalars = [...s];
  // An emoji can be several code points: a variation selector, or parts joined into one.
  const visible = scalars.filter((c) => c !== "\uFE0E" && c !== "\uFE0F");
  if (/\p{Cc}/u.test(s) || scalars.length > 8 || (!s.includes("\u200D") && visible.length > 2)) {
    return tr`Use 1 or 2 characters, or one emoji.`;
  }
  return null;
}

/** Whether the caller may edit a space's display fields (name, description, icon, color). */
export function canEditSpace(space: Pick<SpaceView, "role">, serverAdmin: boolean): boolean {
  return serverAdmin || space.role === "admin";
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
