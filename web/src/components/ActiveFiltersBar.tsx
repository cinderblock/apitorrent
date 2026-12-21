import { t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";

import type { ReactNode } from "react";

import type { ExcludeStateFilter, StateFilter, View } from "../state/torrents";
import { IconBan, IconX } from "./Icons";
import "./detailUx.css";

export const FILTER_LABELS: Record<StateFilter, string> = {
  all: tr`All`,
  active: tr`Active`,
  downloading: tr`Downloading`,
  seeding: tr`Seeding`,
  paused: tr`Paused`,
  queued: tr`Queued`,
  checking: tr`Checking`,
  moving: tr`Moving`,
  metadata: tr`Fetching metadata`,
  error: tr`Errors`,
};

interface Props {
  view: View;
  shown: number;
  total: number;
  onClearFilter: () => void;
  onClearLabel: () => void;
  onClearTag: (t: string) => void;
  onClearGroup: () => void;
  onClearTracker: () => void;
  onClearSearch: () => void;
  onRemoveExcludeFilter?: (f: ExcludeStateFilter) => void;
  onRemoveExcludeLabel?: (l: string) => void;
  onRemoveExcludeTag: (t: string) => void;
  onRemoveExcludeGroup?: (g: string) => void;
  onRemoveExcludeTracker?: (t: string) => void;
  onInvertFilter?: (f: ExcludeStateFilter, excluded: boolean) => void;
  onInvertLabel?: (l: string, excluded: boolean) => void;
  onInvertTag: (t: string) => void;
  onInvertGroup?: (g: string, excluded: boolean) => void;
  onInvertTracker?: (t: string, excluded: boolean) => void;
  onClearAll: () => void;
  /** After the chips: saving these filters. */
  children?: ReactNode;
}

export function hasActiveFilters(view: View): boolean {
  return (
    view.filter !== "all" ||
    (view.excludeFilters?.length ?? 0) > 0 ||
    view.label !== null ||
    (view.excludeLabels?.length ?? 0) > 0 ||
    (view.tags?.length ?? 0) > 0 ||
    (view.excludeTags?.length ?? 0) > 0 ||
    (view.group ?? null) !== null ||
    (view.excludeGroups?.length ?? 0) > 0 ||
    (view.tracker ?? null) !== null ||
    (view.excludeTrackers?.length ?? 0) > 0 ||
    view.search.trim() !== ""
  );
}

interface FilterChip {
  id: string;
  key: string;
  value: string;
  excluded?: boolean;
  onInvert?: () => void;
  onClear: () => void;
}

/** Compact chip strip shown above the list whenever any view filter or search is active. */
export function ActiveFiltersBar({
  view,
  shown,
  total,
  onClearFilter,
  onClearLabel,
  onClearTag,
  onClearGroup,
  onClearTracker,
  onClearSearch,
  onRemoveExcludeFilter,
  onRemoveExcludeLabel,
  onRemoveExcludeTag,
  onRemoveExcludeGroup,
  onRemoveExcludeTracker,
  onInvertFilter,
  onInvertLabel,
  onInvertTag,
  onInvertGroup,
  onInvertTracker,
  onClearAll,
  children,
}: Props) {
  if (!hasActiveFilters(view)) return null;

  const chips: FilterChip[] = [];
  if (view.filter !== "all") {
    const f = view.filter;
    chips.push({
      id: "status",
      key: tr`Status`,
      value: FILTER_LABELS[f],
      onInvert: onInvertFilter ? () => onInvertFilter(f, false) : undefined,
      onClear: onClearFilter,
    });
  }
  for (const f of view.excludeFilters ?? []) {
    chips.push({
      id: `not-status-${f}`,
      key: tr`Not status`,
      value: FILTER_LABELS[f],
      excluded: true,
      onInvert: onInvertFilter ? () => onInvertFilter(f, true) : undefined,
      onClear: () => (onRemoveExcludeFilter ? onRemoveExcludeFilter(f) : onClearFilter()),
    });
  }
  if (view.label !== null) {
    const l = view.label;
    chips.push({
      id: "label",
      key: tr`Label`,
      value: l,
      onInvert: onInvertLabel ? () => onInvertLabel(l, false) : undefined,
      onClear: onClearLabel,
    });
  }
  for (const l of view.excludeLabels ?? []) {
    chips.push({
      id: `not-label-${l}`,
      key: tr`Not label`,
      value: l,
      excluded: true,
      onInvert: onInvertLabel ? () => onInvertLabel(l, true) : undefined,
      onClear: () => (onRemoveExcludeLabel ? onRemoveExcludeLabel(l) : onClearLabel()),
    });
  }
  for (const t of view.tags ?? []) {
    chips.push({ id: `tag-${t}`, key: tr`Tag`, value: t, onInvert: () => onInvertTag(t), onClear: () => onClearTag(t) });
  }
  for (const t of view.excludeTags ?? []) {
    chips.push({
      id: `not-tag-${t}`,
      key: tr`Not tag`,
      value: t,
      excluded: true,
      onInvert: () => onInvertTag(t),
      onClear: () => onRemoveExcludeTag(t),
    });
  }
  if (view.group) {
    const g = view.group;
    chips.push({
      id: "group",
      key: tr`Group`,
      value: g,
      onInvert: onInvertGroup ? () => onInvertGroup(g, false) : undefined,
      onClear: onClearGroup,
    });
  }
  for (const g of view.excludeGroups ?? []) {
    chips.push({
      id: `not-group-${g}`,
      key: tr`Not group`,
      value: g,
      excluded: true,
      onInvert: onInvertGroup ? () => onInvertGroup(g, true) : undefined,
      onClear: () => (onRemoveExcludeGroup ? onRemoveExcludeGroup(g) : onClearGroup()),
    });
  }
  if (view.tracker) {
    const t = view.tracker;
    chips.push({
      id: "tracker",
      key: tr`Tracker`,
      value: t,
      onInvert: onInvertTracker ? () => onInvertTracker(t, false) : undefined,
      onClear: onClearTracker,
    });
  }
  for (const t of view.excludeTrackers ?? []) {
    chips.push({
      id: `not-tracker-${t}`,
      key: tr`Not tracker`,
      value: t,
      excluded: true,
      onInvert: onInvertTracker ? () => onInvertTracker(t, true) : undefined,
      onClear: () => (onRemoveExcludeTracker ? onRemoveExcludeTracker(t) : onClearTracker()),
    });
  }
  if (view.search.trim() !== "") {
    chips.push({ id: "search", key: tr`Search`, value: view.search.trim(), onClear: onClearSearch });
  }

  return (
    <div className="active-filters" role="region" aria-label={tr`Active filters`}>
      <span className="active-filters-count">
        <Trans>Showing {shown} of {total}</Trans>
      </span>
      {chips.map((c) => {
        const label = (
          <span className="filter-chip-label">
            <span className="filter-chip-key">{c.key}:</span>
            {c.value}
          </span>
        );
        return (
          <span key={c.id} className={`filter-chip ${c.excluded ? "filter-chip-excluded" : ""}`}>
            {c.onInvert ? (
              <button
                type="button"
                className="filter-chip-toggle"
                title={
                  c.excluded
                    ? tr`${{ filter: c.key }}: ${{ value: c.value }} — click to include instead`
                    : tr`${{ filter: c.key }}: ${{ value: c.value }} — click to exclude instead`
                }
                onClick={c.onInvert}
              >
                {c.excluded && <IconBan size={11} className="filter-exclude-icon" />}
                {label}
              </button>
            ) : (
              <>
                {c.excluded && <IconBan size={11} className="filter-exclude-icon" />}
                <span className="filter-chip-label" title={`${c.key}: ${c.value}`}>
                  <span className="filter-chip-key">{c.key}:</span>
                  {c.value}
                </span>
              </>
            )}
            <button
              type="button"
              className="filter-chip-x"
              aria-label={tr`Remove filter ${{ filter: c.key }}: ${{ value: c.value }}`}
              onClick={c.onClear}
            >
              <IconX size={11} />
            </button>
          </span>
        );
      })}
      {children}
      {chips.length > 1 && (
        <button type="button" className="link active-filters-clear" onClick={onClearAll}>
          <Trans>Clear all</Trans>
        </button>
      )}
    </div>
  );
}
