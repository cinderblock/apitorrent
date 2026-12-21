// The pure side of searching for torrents in the Add dialog: which of a search's results are
// shown, in what order, and how old they are.

import { plural, t as tr } from "@lingui/core/macro";

import type { SearchResult } from "../api/generated/SearchResult";
import { formatLocale } from "../i18n/format";

export type SearchSort = "title" | "size" | "seeders" | "published";

export interface SearchView {
  /** Words that must all be in the title. */
  text: string;
  /** Leave out those with fewer, and those whose seeders aren't known. */
  minSeeders: number;
  /** Show only what these found; empty for all of them. */
  indexers: readonly string[];
  sort: SearchSort;
  descending: boolean;
}

export const DEFAULT_VIEW: SearchView = { text: "", minSeeders: 0, indexers: [], sort: "seeders", descending: true };

/** Sort by a column: the other way round if it already is, otherwise from its useful end. */
export function sortedBy(view: SearchView, sort: SearchSort): SearchView {
  return { ...view, sort, descending: view.sort === sort ? !view.descending : sort !== "title" };
}

export function shownResults(results: readonly SearchResult[], view: SearchView): SearchResult[] {
  const words = view.text.toLowerCase().split(/\s+/).filter(Boolean);
  const shown = results.filter((r) => {
    const title = r.title.toLowerCase();
    return (
      words.every((w) => title.includes(w)) &&
      (view.minSeeders <= 0 || (r.seeders ?? -1) >= view.minSeeders) &&
      (view.indexers.length === 0 || r.indexers.some((i) => view.indexers.includes(i)))
    );
  });
  const way = view.descending ? -1 : 1;
  return shown.sort((a, b) => {
    if (view.sort === "title") {
      return way * a.title.localeCompare(b.title, formatLocale(), { numeric: true, sensitivity: "base" });
    }
    const [x, y] = [a[view.sort], b[view.sort]];
    // What isn't known comes last either way.
    if (x === null || y === null) return Number(x === null) - Number(y === null);
    return way * (x - y);
  });
}

/** Every place that found something, with how many results it has, by name. */
export function indexersOf(results: readonly SearchResult[]): { name: string; count: number }[] {
  const counts = new Map<string, number>();
  for (const r of results) for (const i of r.indexers) counts.set(i, (counts.get(i) ?? 0) + 1);
  return [...counts].map(([name, count]) => ({ name, count })).sort((a, b) => a.name.localeCompare(b.name));
}

/** How long ago it was published: "12 min", "5 h", "3 days", "4 months", "2 years". */
export function formatAge(ms: number, now: number): string {
  const minutes = Math.max(0, Math.floor((now - ms) / 60_000));
  if (minutes < 60) return tr`${minutes} min`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return tr`${hours} h`;
  const days = Math.floor(hours / 24);
  if (days < 61) return plural(days, { one: "# day", other: "# days" });
  const months = Math.floor(days / 30.44);
  if (months < 24) return plural(months, { one: "# month", other: "# months" });
  const years = Math.floor(days / 365.25);
  return plural(years, { one: "# year", other: "# years" });
}
