import type { StateFilter, View } from "../state/torrents";
import { IconX } from "./Icons";
import "./detailUx.css";

const FILTER_LABELS: Record<StateFilter, string> = {
  all: "All",
  active: "Active",
  downloading: "Downloading",
  seeding: "Seeding",
  paused: "Paused",
  queued: "Queued",
  checking: "Checking",
  moving: "Moving",
  metadata: "Fetching metadata",
  error: "Errors",
};

interface Props {
  view: View;
  shown: number;
  total: number;
  onClearFilter: () => void;
  onClearLabel: () => void;
  onClearGroup: () => void;
  onClearTracker: () => void;
  onClearSearch: () => void;
  onClearAll: () => void;
}

export function hasActiveFilters(view: View): boolean {
  return (
    view.filter !== "all" ||
    view.label !== null ||
    (view.group ?? null) !== null ||
    (view.tracker ?? null) !== null ||
    view.search.trim() !== ""
  );
}

/** Compact chip strip shown above the list whenever any view filter or search is active. */
export function ActiveFiltersBar({
  view,
  shown,
  total,
  onClearFilter,
  onClearLabel,
  onClearGroup,
  onClearTracker,
  onClearSearch,
  onClearAll,
}: Props) {
  if (!hasActiveFilters(view)) return null;

  const chips: Array<{ id: string; key: string; value: string; onClear: () => void }> = [];
  if (view.filter !== "all") {
    chips.push({ id: "status", key: "Status", value: FILTER_LABELS[view.filter], onClear: onClearFilter });
  }
  if (view.label !== null) {
    chips.push({ id: "label", key: "Label", value: view.label, onClear: onClearLabel });
  }
  if (view.group) {
    chips.push({ id: "group", key: "Group", value: view.group, onClear: onClearGroup });
  }
  if (view.tracker) {
    chips.push({ id: "tracker", key: "Tracker", value: view.tracker, onClear: onClearTracker });
  }
  if (view.search.trim() !== "") {
    chips.push({ id: "search", key: "Search", value: view.search.trim(), onClear: onClearSearch });
  }

  return (
    <div className="active-filters" role="region" aria-label="Active filters">
      <span className="active-filters-count">
        Showing {shown} of {total}
      </span>
      {chips.map((c) => (
        <span key={c.id} className="filter-chip">
          <span className="filter-chip-label" title={`${c.key}: ${c.value}`}>
            <span className="filter-chip-key">{c.key}:</span>
            {c.value}
          </span>
          <button
            type="button"
            className="filter-chip-x"
            aria-label={`Remove ${c.key.toLowerCase()} filter`}
            onClick={c.onClear}
          >
            <IconX size={11} />
          </button>
        </span>
      ))}
      {chips.length > 1 && (
        <button type="button" className="link active-filters-clear" onClick={onClearAll}>
          Clear all
        </button>
      )}
    </div>
  );
}
