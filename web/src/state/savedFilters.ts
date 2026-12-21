// Filters saved under a name: each person's own, in each space. The server keeps them, so they
// are there on every device. Sorting isn't part of them.

import { useCallback, useEffect, useState } from "react";

import { ApiRequestError, request } from "../api/client";
import type { SavedFilter } from "../api/generated/SavedFilter";
import type { SaveFilterRequest } from "../api/generated/SaveFilterRequest";
import type { TorrentFilters } from "../api/generated/TorrentFilters";
import { clearAllViewFilters, type View } from "./torrents";
import { formatLocale } from "../i18n/format";

/** What the list is filtered by now, in the form it is saved in. */
export function filtersOf(view: View): TorrentFilters {
  return {
    status: view.filter === "all" ? null : view.filter,
    excludeStatuses: [...(view.excludeFilters ?? [])],
    label: view.label,
    excludeLabels: [...(view.excludeLabels ?? [])],
    tags: [...(view.tags ?? [])],
    excludeTags: [...(view.excludeTags ?? [])],
    group: view.group ?? null,
    excludeGroups: [...(view.excludeGroups ?? [])],
    tracker: view.tracker ?? null,
    excludeTrackers: [...(view.excludeTrackers ?? [])],
    search: view.search.trim(),
  };
}

/** Filter the list by these and nothing else. The order of the list stays. */
export function applyFilters(view: View, f: TorrentFilters): View {
  return {
    ...clearAllViewFilters(view),
    filter: f.status ?? "all",
    excludeFilters: f.excludeStatuses,
    label: f.label,
    excludeLabels: f.excludeLabels,
    tags: f.tags,
    excludeTags: f.excludeTags,
    group: f.group,
    excludeGroups: f.excludeGroups,
    tracker: f.tracker,
    excludeTrackers: f.excludeTrackers,
    search: f.search,
  };
}

function sameSet(a: readonly string[], b: readonly string[]): boolean {
  const [x, y] = [new Set(a), new Set(b)];
  return x.size === y.size && [...x].every((v) => y.has(v));
}

/** Whether two show the same torrents: the order things were picked in doesn't matter. */
export function sameFilters(a: TorrentFilters, b: TorrentFilters): boolean {
  return (
    a.status === b.status &&
    a.label === b.label &&
    a.group === b.group &&
    a.tracker === b.tracker &&
    a.search === b.search &&
    sameSet(a.excludeStatuses, b.excludeStatuses) &&
    sameSet(a.excludeLabels, b.excludeLabels) &&
    sameSet(a.tags, b.tags) &&
    sameSet(a.excludeTags, b.excludeTags) &&
    sameSet(a.excludeGroups, b.excludeGroups) &&
    sameSet(a.excludeTrackers, b.excludeTrackers)
  );
}

/** The saved one the list shows now, if any. Of several that are the same, the one picked last. */
export function savedFor(view: View, saved: readonly SavedFilter[], picked: number | null): SavedFilter | null {
  const now = filtersOf(view);
  const same = saved.filter((s) => sameFilters(s.filters, now));
  return same.find((s) => s.id === picked) ?? same[0] ?? null;
}

const collator = new Intl.Collator(formatLocale(), { numeric: true, sensitivity: "base" });

export function byName(a: SavedFilter, b: SavedFilter): number {
  return collator.compare(a.name, b.name) || a.id - b.id;
}

const savedFiltersApi = {
  list: () => request<SavedFilter[]>("GET", "/filters"),
  create: (req: SaveFilterRequest) => request<SavedFilter>("POST", "/filters", req),
  change: (id: number, req: SaveFilterRequest) => request<SavedFilter>("PUT", `/filters/${id}`, req),
  remove: (id: number) => request<void>("DELETE", `/filters/${id}`),
};

export interface SavedFilters {
  /** By name; `null` until they are known, and with a server that has none. */
  list: readonly SavedFilter[] | null;
  create: (req: SaveFilterRequest) => Promise<SavedFilter>;
  change: (id: number, req: SaveFilterRequest) => Promise<SavedFilter>;
  remove: (id: number) => Promise<void>;
}

/** The person's saved filters, read again whenever the window gets the focus back: another
 * device may have changed them. `live` is whether the server answers at the moment. */
export function useSavedFilters(live: boolean): SavedFilters {
  const [list, setList] = useState<readonly SavedFilter[] | null>(null);

  const load = useCallback(async () => {
    try {
      setList((await savedFiltersApi.list()).sort(byName));
    } catch (e) {
      // A server from before there were any. Otherwise what is shown stays: the list of
      // torrents says when the server can't be reached.
      if (e instanceof ApiRequestError && e.status === 404) setList(null);
      else console.error("couldn't read the saved filters", e);
    }
  }, []);

  useEffect(() => {
    if (!live) return;
    void load();
    const again = () => void load();
    window.addEventListener("focus", again);
    return () => window.removeEventListener("focus", again);
  }, [live, load]);

  const put = (saved: SavedFilter) => {
    setList((l) => [...(l ?? []).filter((s) => s.id !== saved.id), saved].sort(byName));
    return saved;
  };

  return {
    list,
    create: async (req) => put(await savedFiltersApi.create(req)),
    change: async (id, req) => put(await savedFiltersApi.change(id, req)),
    remove: async (id) => {
      await savedFiltersApi.remove(id);
      setList((l) => (l ?? []).filter((s) => s.id !== id));
    },
  };
}
