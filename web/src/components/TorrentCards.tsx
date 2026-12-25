import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useVirtualizer } from "@tanstack/react-virtual";
import { useRef, type ReactNode } from "react";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatBytes, formatEta, formatRate } from "../format";
import { etaSeconds, type Sort, type SortKey } from "../state/torrents";
import type { Point } from "./contextMenuModel";
import { StatusCell } from "./StatusCell";
import { COLUMNS } from "./TorrentTable";

const CARD_HEIGHT = 84;

interface Props {
  rows: TorrentSummary[];
  selected: ReadonlySet<string>;
  sort: Sort;
  onSort: (key: SortKey) => void;
  onSelect: (ids: Set<string>, focus: string | null) => void;
  focus: string | null;
  onOpen: (id: string) => void;
  /** Right-click on a torrent card. */
  onRowContextMenu?: (anchor: Point, id: string) => void;
  /** False for a viewer, who has no actions to select torrents for. */
  selectable?: boolean;
  /** What to show when there are no rows. */
  empty: ReactNode;
}

/**
 * The torrent list on a phone: one card per torrent with the name, its status bar and the
 * numbers that matter, instead of a grid too wide for the screen. Tapping a card opens its
 * details; the checkbox adds it to the selection for the action bar.
 */
export function TorrentCards({ rows, selected, sort, onSort, onSelect, focus, onOpen, onRowContextMenu, selectable = true, empty }: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => CARD_HEIGHT,
    overscan: 8,
  });

  function toggle(id: string) {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    onSelect(next, focus);
  }

  return (
    <div className="cards">
      <div className="cards-sort">
        <label>
          <span className="muted"><Trans>Sort by</Trans> </span>
          <select value={sort.key} onChange={(e) => onSort(e.target.value as SortKey)}>
            {COLUMNS.map((c) => (
              <option key={c.id} value={c.id}>
                {c.label === "#" ? tr`Queue position` : c.label}
              </option>
            ))}
          </select>
        </label>
        <button type="button" aria-label={sort.descending ? tr`Sorted high to low; reverse` : tr`Sorted low to high; reverse`} onClick={() => onSort(sort.key)}>
          {sort.descending ? tr`↓ High first` : tr`↑ Low first`}
        </button>
        {selectable && rows.length > 0 && selected.size < rows.length && (
          <button type="button" onClick={() => onSelect(new Set(rows.map((r) => r.id)), focus)}>
            <Trans>Select all</Trans>
          </button>
        )}
        {selected.size > 0 && (
          <button type="button" onClick={() => onSelect(new Set(), focus)}>
            <Trans>Clear {ph({ size: selected.size })} selected</Trans>
          </button>
        )}
      </div>
      <div className="cards-body" ref={scroller}>
        {rows.length === 0 ? (
          <div className="empty">{empty}</div>
        ) : (
          <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
            {virtualizer.getVirtualItems().map((v) => {
              const t = rows[v.index]!;
              const eta = etaSeconds(t);
              const isSelected = selected.has(t.id);
              return (
                <div
                  key={t.id}
                  className={`card ${isSelected ? "selected" : ""}`}
                  style={{ transform: `translateY(${v.start}px)`, height: CARD_HEIGHT }}
                  onContextMenu={(e) => {
                    if (e.shiftKey || !onRowContextMenu) return;
                    e.preventDefault();
                    e.stopPropagation();
                    onRowContextMenu({ x: e.clientX, y: e.clientY }, t.id);
                  }}
                >
                  {selectable && (
                    <input type="checkbox" className="card-check" aria-label={tr`Select ${{ name: t.name }}`} checked={isSelected} onChange={() => toggle(t.id)} />
                  )}
                  <button type="button" className="card-main" onClick={() => onOpen(t.id)}>
                    <span className="card-name" dir="auto">{t.name}</span>
                    <StatusCell torrent={t} inline />
                    <span className="card-meta">
                      <span>{formatBytes(t.size)}</span>
                      {t.downloadRate > 0 && <span>↓ {formatRate(t.downloadRate)}</span>}
                      {t.uploadRate > 0 && <span>↑ {formatRate(t.uploadRate)}</span>}
                      {Number.isFinite(eta) && <span><Trans>{ph({ time: formatEta(eta) })} left</Trans></span>}
                      {t.peers > 0 && <span>{plural({ peers: t.peers }, { one: "# peer", other: "# peers" })}</span>}
                    </span>
                  </button>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
