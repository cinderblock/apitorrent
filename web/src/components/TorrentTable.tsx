import { isolate, isRtl } from "../i18n/direction";
import { downloadOf } from "../state/downloads";
import { ph, plural, t as tr } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { defaultRangeExtractor, useVirtualizer, type Range } from "@tanstack/react-virtual";
import { useEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent, type MouseEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";

import type { QueuePlaceRequest } from "../api/generated/QueuePlaceRequest";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatBytes, formatDateTime, formatEta, formatPercent, formatRate, formatRatio, formatTransferRate } from "../format";
import { DEFAULT_CHART_OPTIONS, type ChartOptions } from "../state/chartOptions";
import { loadColumnPrefs, MAX_COLUMN_WIDTH, MIN_COLUMN_WIDTH, placeColumn, resizeColumn, saveColumnPrefs, toggleColumn, visibleColumns, type ColumnInfo, type ColumnPrefs } from "../state/columns";
import type { RateSeries } from "../state/history";
import { draggedRows, QUEUE_DRAG, queuePlacement, type DropAt } from "../state/queueDrag";
import { etaSeconds, primaryTracker, remainingBytes, type Sort, type SortKey } from "../state/torrents";
import { whyStopped } from "./certificateModel";
import { clientName } from "./clients";
import { ColumnChooser } from "./ColumnChooser";
import { ContextMenu } from "./ContextMenu";
import type { ContextMenuEntry, Point } from "./contextMenuModel";
import { IconColumns, IconEyeOff, IconRefresh, IconSortAsc, IconSortDesc } from "./Icons";
import { formatSeedingTime } from "./SeedLimitsFields";
import { BandwidthSparkline } from "./Sparkline";
import { StatusCell } from "./StatusCell";
import { Tooltip } from "./Tooltip";

import "./queueDrag.css";

const ROW_HEIGHT = 30;
const HEAD_HEIGHT = 30;

/** The drag data type of a column header being moved. */
const COLUMN_DRAG = "application/x-apitorrent-column";

export interface Column extends ColumnInfo {
  id: SortKey;
  label: string;
  /** Default pixel width (also the column's minimum width before scrolling horizontally). */
  width: number;
  /** Optional flex share when the table has spare horizontal space. */
  flex?: number;
  align?: "end";
  render: (t: TorrentSummary, series?: RateSeries, chartOptions?: ChartOptions) => React.ReactNode;
}

function eta(t: TorrentSummary): string {
  const s = etaSeconds(t);
  return Number.isFinite(s) ? formatEta(s) : "";
}

function formatSwarm(connected: number, swarm: number | null | undefined): string {
  if (swarm != null) return `${connected} (${swarm})`;
  return connected > 0 ? `${connected}` : "";
}

export const COLUMNS: Column[] = [
  // Queue order: lower numbers get the free slots first.
  { id: "queuePosition", label: "#", width: 44, align: "end", defaultVisible: false, render: (t) => `${t.queuePosition + 1}` },
  {
    id: "name",
    label: tr`Name`,
    width: 220,
    flex: 1,
    defaultVisible: true,
    required: true,
    render: (t) => (
      <span className="cell-name" dir="auto" title={t.name}>
        {t.leftoverIn && <bdi className="chip chip-leftover"><Trans>{ph({ client: clientName(t.leftoverIn.client) })} leftover</Trans></bdi>} {t.name}
      </span>
    ),
  },
  { id: "size", label: tr`Size`, width: 82, align: "end", defaultVisible: true, render: (t) => formatBytes(t.size) },
  {
    id: "remaining",
    label: tr`Remaining`,
    width: 86,
    align: "end",
    defaultVisible: false,
    render: (t) => {
      const left = remainingBytes(t);
      return left > 0 ? formatBytes(left) : "";
    },
  },
  { id: "state", label: tr`Status`, width: 136, defaultVisible: true, render: (t) => <StatusCell torrent={t} /> },
  // The bar alone, for sorting by progress whatever the status.
  {
    id: "progress",
    label: tr`Progress`,
    width: 100,
    defaultVisible: false,
    render: (t) => (
      <div className={`progress progress-${t.state}`} role="progressbar" aria-valuenow={Math.round(t.progress * 100)} aria-valuemin={0} aria-valuemax={100}>
        <div className="progress-fill" style={{ width: `${t.progress * 100}%` }} />
        <span className="progress-text">{formatPercent(t.progress)}</span>
      </div>
    ),
  },
  { id: "downloadRate", label: tr`Down`, width: 82, align: "end", defaultVisible: true, render: (t) => formatRate(t.downloadRate) },
  { id: "uploadRate", label: tr`Up`, width: 82, align: "end", defaultVisible: true, render: (t) => formatRate(t.uploadRate) },
  // Down and Up in one column, to show in place of those two.
  {
    id: "speed",
    label: tr`Speed`,
    width: 176,
    align: "end",
    defaultVisible: false,
    render: (t) => (
      <span className="cell-speed">
        <span>
          {t.downloadRate > 0 && (
            <>
              <span className="spark-down-text">↓</span> {formatRate(t.downloadRate)}
            </>
          )}
        </span>
        <span>
          {t.uploadRate > 0 && (
            <>
              <span className="spark-up-text">↑</span> {formatRate(t.uploadRate)}
            </>
          )}
        </span>
      </span>
    ),
  },
  {
    id: "activity",
    label: tr`Activity`,
    width: 84,
    defaultVisible: false,
    render: (t, series, chartOptions = DEFAULT_CHART_OPTIONS) => (
      <Tooltip
        className="cell-spark"
        label={`↓ ${formatTransferRate(t.downloadRate, chartOptions.unit)}  ↑ ${formatTransferRate(t.uploadRate, chartOptions.unit)}`}
      >
        <BandwidthSparkline
          down={chartOptions.showDownload ? (series?.down ?? []) : []}
          up={chartOptions.showUpload ? (series?.up ?? []) : []}
          width={72}
          height={18}
          scale={chartOptions.scale}
          independentScale={chartOptions.independentScale}
          filled={chartOptions.filled}
          smooth={chartOptions.smooth}
        />
      </Tooltip>
    ),
  },
  {
    id: "peers",
    label: tr`Peers (seeds)`,
    width: 96,
    align: "end",
    defaultVisible: true,
    // Connected peers, with how many of them are seeds.
    render: (t) => (t.peers > 0 ? `${t.peers} (${t.seeds})` : ""),
  },
  {
    id: "seeds",
    label: tr`Seeds`,
    width: 80,
    align: "end",
    defaultVisible: false,
    render: (t) => formatSwarm(t.seeds, t.trackerSeeds),
  },
  {
    id: "trackerSeeds",
    label: tr`Swarm seeds`,
    width: 94,
    align: "end",
    defaultVisible: false,
    render: (t) => (t.trackerSeeds != null ? `${t.trackerSeeds}` : ""),
  },
  {
    id: "trackerLeechers",
    label: tr`Swarm leechers`,
    width: 104,
    align: "end",
    defaultVisible: false,
    render: (t) => (t.trackerLeechers != null ? `${t.trackerLeechers}` : ""),
  },
  { id: "ratio", label: tr`Ratio`, width: 56, align: "end", defaultVisible: true, render: (t) => (downloadOf(t) ? "" : formatRatio(t.uploaded, t.downloaded)) },
  { id: "eta", label: tr`ETA`, width: 74, align: "end", defaultVisible: true, render: eta },
  {
    id: "tracker",
    label: tr`Tracker`,
    width: 120,
    defaultVisible: true,
    render: (t) => {
      const host = primaryTracker(t);
      if (!host) return "";
      const extra = (t.trackers?.length ?? 0) - 1;
      return (
        <span className="cell-tracker" title={t.trackers?.join("\n")}>
          {host}
          {extra > 0 && <span className="muted"> +{extra}</span>}
        </span>
      );
    },
  },
  { id: "downloaded", label: tr`Downloaded`, width: 92, align: "end", defaultVisible: false, render: (t) => formatBytes(t.downloaded) },
  { id: "uploaded", label: tr`Uploaded`, width: 92, align: "end", defaultVisible: false, render: (t) => formatBytes(t.uploaded) },
  {
    id: "seedingSecs",
    label: tr`Seeding time`,
    width: 96,
    align: "end",
    defaultVisible: false,
    render: (t) => ((t.seedingSecs ?? 0) > 0 ? formatSeedingTime(t.seedingSecs) : ""),
  },
  {
    id: "downloadLimit",
    label: tr`Down limit`,
    width: 88,
    align: "end",
    defaultVisible: false,
    render: (t) => formatRate(t.downloadLimit ?? 0),
  },
  {
    id: "uploadLimit",
    label: tr`Up limit`,
    width: 88,
    align: "end",
    defaultVisible: false,
    render: (t) => formatRate(t.uploadLimit ?? 0),
  },
  {
    id: "libraryBytes",
    label: tr`Library saved`,
    width: 96,
    align: "end",
    defaultVisible: false,
    render: (t) => ((t.libraryBytes ?? 0) > 0 ? formatBytes(t.libraryBytes) : ""),
  },
  { id: "label", label: tr`Label`, width: 100, defaultVisible: false, render: (t) => isolate(t.label ?? "") },
  { id: "tags", label: tr`Tags`, width: 140, defaultVisible: false, render: (t) => (t.tags ?? []).map(isolate).join(", ") },
  { id: "group", label: tr`Group`, width: 100, defaultVisible: false, render: (t) => isolate(t.group ?? "") },
  {
    id: "savePath",
    label: tr`Save path`,
    width: 160,
    flex: 0.6,
    defaultVisible: false,
    render: (t) => (
      <span className="cell-path" dir="ltr" title={t.savePath}>
        {t.savePath}
      </span>
    ),
  },
  {
    id: "pieces",
    label: tr`Pieces`,
    width: 88,
    align: "end",
    defaultVisible: false,
    render: (t) => (t.piecesTotal > 0 ? `${t.piecesHave}/${t.piecesTotal}` : ""),
  },
  {
    id: "private",
    label: tr`Privacy`,
    width: 72,
    defaultVisible: false,
    render: (t) => (downloadOf(t) ? "" : t.private ? tr`Private` : tr`Public`),
  },
  {
    id: "infoHash",
    label: tr`Info hash`,
    width: 140,
    defaultVisible: false,
    render: (t) => {
      if (downloadOf(t)) return "";
      const hash = t.infoHashV1 ?? t.infoHashV2 ?? t.id;
      return (
        <span className="cell-path" dir="ltr" title={hash}>
          {hash}
        </span>
      );
    },
  },
  {
    id: "error",
    label: tr`Error`,
    width: 180,
    defaultVisible: false,
    render: (t) => {
      const error = whyStopped(t);
      return error ? (
        <span className="error-text" title={error}>
          {error}
        </span>
      ) : (
        ""
      );
    },
  },
  {
    id: "addedAt",
    label: tr`Added`,
    width: 132,
    defaultVisible: true,
    render: (t) => formatDateTime(t.addedAt),
  },
  {
    id: "completedAt",
    label: tr`Completed`,
    width: 132,
    defaultVisible: false,
    render: (t) => (t.completedAt != null ? formatDateTime(t.completedAt) : ""),
  },
  {
    id: "importedAt",
    label: tr`Imported`,
    width: 132,
    defaultVisible: false,
    render: (t) => (t.importedAt != null ? formatDateTime(t.importedAt) : ""),
  },
];

const BY_ID = new Map(COLUMNS.map((c) => [c.id as string, c]));

interface Props {
  rows: TorrentSummary[];
  selected: ReadonlySet<string>;
  sort: Sort;
  onSort: (key: SortKey) => void;
  /** Set sort key and direction directly (from the header context menu). */
  onSetSort?: (sort: Sort) => void;
  onSelect: (ids: Set<string>, focus: string | null) => void;
  focus: string | null;
  onOpen: (id: string) => void;
  /** A click on the empty space under the rows: select nothing. */
  onClear: () => void;
  onKey: (e: KeyboardEvent) => void;
  /** Right-click or ContextMenu key on a torrent row. */
  onRowContextMenu?: (anchor: Point, id: string) => void;
  /** Right-click on empty space in the table body. */
  onEmptyContextMenu?: (anchor: Point, openColumns: () => void) => void;
  /** A checkbox on each row, and one in the header for all rows. */
  checkboxes?: boolean;
  /** What to show when there are no rows. */
  empty: ReactNode;
  /** Per-torrent bandwidth history, for the Activity sparkline column. */
  history?: ReadonlyMap<string, RateSeries>;
  /** Shared chart visual preferences applied to Activity sparklines. */
  chartOptions?: ChartOptions;
  /** Reorder the queue; given, rows can be dragged while sorted by queue position. */
  onQueuePlace?: (req: QueuePlaceRequest) => void;
}

/** The width of the checkbox column (px). */
const CHECK_WIDTH_PX = 20;
const COLUMN_GAP_PX = 8;
/** Left padding, then the room for the column button and its fade (.table-head, .tr in styles.css). */
const ROW_HORIZONTAL_PADDING_PX = 12 + 48;

/** The header's box: checked when every row is selected, a dash when some are. */
function AllBox({ rows, selected, onSelect }: { rows: TorrentSummary[]; selected: ReadonlySet<string>; onSelect: (ids: Set<string>) => void }) {
  const box = useRef<HTMLInputElement>(null);
  const count = rows.filter((r) => selected.has(r.id)).length;
  const all = rows.length > 0 && count === rows.length;
  const some = count > 0 && !all;
  useEffect(() => {
    if (box.current) box.current.indeterminate = some;
  }, [some]);
  return (
    <span className="th th-check" role="columnheader">
      <input
        ref={box}
        type="checkbox"
        aria-label={all || some ? tr`Select none` : tr`Select all`}
        checked={all}
        disabled={rows.length === 0}
        onChange={() => onSelect(all || some ? new Set() : new Set(rows.map((r) => r.id)))}
      />
    </span>
  );
}

export function TorrentTable({
  rows,
  selected,
  sort,
  onSort,
  onSetSort,
  onSelect,
  focus,
  onOpen,
  onClear,
  onKey,
  onRowContextMenu,
  onEmptyContextMenu,
  checkboxes = false,
  empty,
  history,
  chartOptions = DEFAULT_CHART_OPTIONS,
  onQueuePlace,
}: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const [prefs, setPrefs] = useState<ColumnPrefs | null>(loadColumnPrefs);
  const [choosing, setChoosing] = useState(false);
  const [headerMenu, setHeaderMenu] = useState<{ anchor: Point; column: Column | null } | null>(null);
  // A header being dragged to a new place, and where it would land (before that column, or
  // last for null).
  const [dragged, setDragged] = useState<string | null>(null);
  const [dropBefore, setDropBefore] = useState<string | null | undefined>(undefined);
  // Live width while dragging a column's resize handle.
  const [resizing, setResizing] = useState<{ id: string; width: number } | null>(null);
  // Rows being dragged to a new place in the queue, the row the drag started on, and where
  // they would land.
  const reorderable = onQueuePlace !== undefined && sort.key === "queuePosition";
  const [rowDrag, setRowDrag] = useState<{ ids: string[]; source: string } | null>(null);
  const [dropAt, setDropAt] = useState<DropAt | null>(null);
  const dragLabel = useRef<HTMLDivElement>(null);
  // The row a drag started on stays rendered while scrolled away: its element gets dragend.
  const dragSource = useRef(-1);
  dragSource.current = rowDrag ? rows.findIndex((r) => r.id === rowDrag.source) : -1;
  const columns = useMemo(() => visibleColumns(COLUMNS, prefs).map((id) => BY_ID.get(id)!), [prefs]);

  const { template, minTableWidth } = useMemo(() => {
    const tracks: string[] = [];
    let total = ROW_HORIZONTAL_PADDING_PX;
    if (checkboxes) {
      tracks.push(`${CHECK_WIDTH_PX}px`);
      total += CHECK_WIDTH_PX;
    }
    for (const c of columns) {
      const custom = resizing?.id === c.id ? resizing.width : prefs?.widths?.[c.id];
      const px = custom ?? c.width;
      total += px;
      if (custom !== undefined || !c.flex) {
        tracks.push(`${px}px`);
      } else {
        tracks.push(`minmax(${px}px, ${c.flex}fr)`);
      }
    }
    const trackCount = columns.length + (checkboxes ? 1 : 0);
    if (trackCount > 1) total += (trackCount - 1) * COLUMN_GAP_PX;
    return { template: tracks.join(" "), minTableWidth: total };
  }, [checkboxes, columns, prefs?.widths, resizing]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
    // The header sticks over the top of the scroller, so that much less of the rows shows.
    scrollPaddingEnd: HEAD_HEIGHT,
    rangeExtractor: (range: Range) => {
      const shown = defaultRangeExtractor(range);
      const pinned = dragSource.current;
      return pinned < 0 || shown.includes(pinned) ? shown : [...shown, pinned].sort((a, b) => a - b);
    },
  });

  function changePrefs(next: ColumnPrefs | null) {
    setPrefs(next);
    saveColumnPrefs(next);
  }

  function endDrag() {
    setDragged(null);
    setDropBefore(undefined);
  }

  function endRowDrag() {
    setRowDrag(null);
    setDropAt(null);
  }

  function startRowDrag(e: DragEvent, id: string) {
    const ids = draggedRows(rows, selected, id);
    if (!selected.has(id)) onSelect(new Set([id]), id);
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData(QUEUE_DRAG, JSON.stringify(ids));
    if (ids.length > 1 && dragLabel.current) {
      dragLabel.current.textContent = plural({ count: ids.length }, { one: "# torrent", other: "# torrents" });
      e.dataTransfer.setDragImage(dragLabel.current, -12, -12);
    }
    setRowDrag({ ids, source: id });
  }

  /** Show where a drop would land, and accept it. */
  function overRow(e: DragEvent, at: DropAt) {
    if (!rowDrag) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    setDropAt((prev) => (prev?.id === at.id && prev.side === at.side ? prev : at));
  }

  function dropRows(e: DragEvent, at: DropAt) {
    if (!rowDrag) return;
    e.preventDefault();
    e.stopPropagation();
    const req = queuePlacement(rows, rowDrag.ids, at, sort.descending);
    if (req) onQueuePlace?.(req);
    endRowDrag();
  }

  /** Above or below the row under the pointer, by which half it is in. */
  function rowSide(e: DragEvent, id: string): DropAt {
    const box = e.currentTarget.getBoundingClientRect();
    return { id, side: e.clientY < box.top + box.height / 2 ? "above" : "below" };
  }

  /** Under the last row: below it. */
  function belowLast(): DropAt | null {
    const last = rows[rows.length - 1];
    return last ? { id: last.id, side: "below" } : null;
  }

  function startResize(e: ReactPointerEvent<HTMLSpanElement>, id: string) {
    e.preventDefault();
    e.stopPropagation();
    const cell = e.currentTarget.parentElement;
    if (!cell) return;
    const startX = e.clientX;
    const startWidth = cell.getBoundingClientRect().width;
    let latest = Math.round(startWidth);
    setResizing({ id, width: latest });

    const move = (ev: globalThis.PointerEvent) => {
      latest = Math.round(Math.max(MIN_COLUMN_WIDTH, Math.min(MAX_COLUMN_WIDTH, startWidth + (ev.clientX - startX) * (isRtl() ? -1 : 1))));
      setResizing({ id, width: latest });
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      setResizing(null);
      changePrefs(resizeColumn(COLUMNS, prefs, id, latest));
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }

  /** Where a drop over header `index` would land: before it, or before the next one. */
  function dropTarget(e: DragEvent, index: number): string | null {
    const box = e.currentTarget.getBoundingClientRect();
    const after = e.clientX > box.left + box.width / 2 !== isRtl();
    return after ? (columns[index + 1]?.id ?? null) : columns[index]!.id;
  }

  function click(e: MouseEvent, index: number) {
    const id = rows[index]!.id;
    if (e.shiftKey && focus !== null) {
      const from = rows.findIndex((r) => r.id === focus);
      const [a, b] = from < index ? [from, index] : [index, from];
      const range = new Set(rows.slice(Math.max(a, 0), b + 1).map((r) => r.id));
      onSelect(e.ctrlKey || e.metaKey ? new Set([...selected, ...range]) : range, focus);
    } else if (e.ctrlKey || e.metaKey) {
      const next = new Set(selected);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      onSelect(next, id);
    } else {
      onSelect(new Set([id]), id);
    }
  }

  /** A row's box: add or drop that row, leaving the rest of the selection alone. */
  function toggle(id: string) {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    onSelect(next, next.has(id) ? id : focus === id ? null : focus);
  }

  function move(e: KeyboardEvent) {
    if ((e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) && focus && onRowContextMenu) {
      e.preventDefault();
      const rowEl = scroller.current?.querySelector<HTMLElement>(".tr.focused");
      const rect = rowEl?.getBoundingClientRect();
      const anchor = rect ? { x: rect.left + Math.min(180, rect.width / 2), y: rect.bottom } : { x: 160, y: 160 };
      onRowContextMenu(anchor, focus);
      return;
    }
    if (e.key === "Enter" && focus && selected.has(focus)) {
      e.preventDefault();
      onOpen(focus);
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") {
      onKey(e);
      return;
    }
    e.preventDefault();
    if (rows.length === 0) return;
    const current = focus === null ? -1 : rows.findIndex((r) => r.id === focus);
    const next =
      e.key === "Home" ? 0
      : e.key === "End" ? rows.length - 1
      : e.key === "ArrowDown" ? Math.min(rows.length - 1, current + 1)
      : Math.max(0, current - 1);
    const id = rows[next]!.id;
    onSelect(e.shiftKey ? new Set([...selected, id]) : new Set([id]), id);
    virtualizer.scrollToIndex(next);
  }

  function buildHeaderMenuEntries(column: Column | null): ContextMenuEntry[] {
    const entries: ContextMenuEntry[] = [];
    const applySort = (key: SortKey, descending: boolean) => {
      if (onSetSort) onSetSort({ key, descending });
      else if (sort.key !== key || sort.descending !== descending) onSort(key);
    };
    if (column) {
      entries.push(
        {
          kind: "action",
          id: "sort-asc",
          label: tr`Sort ascending`,
          icon: <IconSortAsc size={14} />,
          checked: sort.key === column.id && !sort.descending,
          onSelect: () => applySort(column.id, false),
        },
        {
          kind: "action",
          id: "sort-desc",
          label: tr`Sort descending`,
          icon: <IconSortDesc size={14} />,
          checked: sort.key === column.id && sort.descending,
          onSelect: () => applySort(column.id, true),
        },
        { kind: "separator" },
      );
      if (!column.required) {
        entries.push({
          kind: "action",
          id: "hide-col",
          label: tr`Hide "${{ column: column.label === "#" ? tr`Queue #` : column.label }}"`,
          icon: <IconEyeOff size={14} />,
          onSelect: () => changePrefs(toggleColumn(COLUMNS, prefs, column.id)),
        });
      }
      if (prefs?.widths?.[column.id] !== undefined) {
        entries.push({
          kind: "action",
          id: "reset-col-width",
          label: tr`Reset "${{ label: column.label }}" width`,
          icon: <IconRefresh size={14} />,
          onSelect: () => changePrefs(resizeColumn(COLUMNS, prefs, column.id, null)),
        });
      }
      entries.push({ kind: "separator" });
    }
    entries.push({
      kind: "action",
      id: "choose-columns",
      label: tr`Choose columns…`,
      icon: <IconColumns size={14} />,
      onSelect: () => setChoosing(true),
    });
    if (prefs !== null) {
      entries.push({
        kind: "action",
        id: "reset-all-columns",
        label: tr`Reset columns to defaults`,
        icon: <IconRefresh size={14} />,
        onSelect: () => changePrefs(null),
      });
    }
    return entries;
  }

  return (
    <div className={`table ${resizing ? "table-resizing" : ""}`} role="grid" aria-rowcount={rows.length} aria-multiselectable="true">
      <div className="table-scroll" ref={scroller}>
        <div className="table-canvas" style={{ minWidth: minTableWidth }}>
          <div className="table-head-wrap" style={{ height: HEAD_HEIGHT }}>
            <div
              className="table-head"
              role="row"
              style={{ gridTemplateColumns: template }}
              onContextMenu={(e) => {
                if (e.shiftKey) return;
                e.preventDefault();
                e.stopPropagation();
                const cell = (e.target as Element).closest<HTMLElement>("[data-col-id]");
                const colId = cell?.dataset.colId;
                setHeaderMenu({ anchor: { x: e.clientX, y: e.clientY }, column: colId ? (BY_ID.get(colId) ?? null) : null });
              }}
            >
              {checkboxes && <AllBox rows={rows} selected={selected} onSelect={(ids) => onSelect(ids, ids.size === 0 ? null : focus)} />}
              {columns.map((c, i) => (
                <div
                  key={c.id}
                  data-col-id={c.id}
                  role="columnheader"
                  aria-sort={sort.key === c.id ? (sort.descending ? "descending" : "ascending") : "none"}
                  className={[
                    "th-cell",
                    c.align === "end" ? "end" : "",
                    dragged === c.id ? "th-dragged" : "",
                    dragged !== null && dropBefore === c.id ? "drop-before" : "",
                    dragged !== null && dropBefore === null && i === columns.length - 1 ? "drop-after" : "",
                  ].join(" ")}
                  draggable={!resizing}
                  onDragStart={(e) => {
                    if (resizing) {
                      e.preventDefault();
                      return;
                    }
                    e.dataTransfer.effectAllowed = "move";
                    e.dataTransfer.setData(COLUMN_DRAG, c.id);
                    setDragged(c.id);
                  }}
                  onDragOver={(e) => {
                    if (dragged === null) return;
                    e.preventDefault();
                    e.dataTransfer.dropEffect = "move";
                    setDropBefore(dropTarget(e, i));
                  }}
                  onDrop={(e) => {
                    if (dragged === null) return;
                    e.preventDefault();
                    e.stopPropagation();
                    changePrefs(placeColumn(COLUMNS, prefs, dragged, dropTarget(e, i)));
                    endDrag();
                  }}
                  onDragEnd={endDrag}
                >
                  <button type="button" className={`th ${c.align === "end" ? "end" : ""}`} onClick={() => onSort(c.id)}>
                    <span className="th-label">{c.label}</span>
                    {sort.key === c.id && <span className="sort-arrow">{sort.descending ? "▾" : "▴"}</span>}
                  </button>
                  <span
                    className="th-resize"
                    aria-hidden="true"
                    title={tr`Drag to resize; double-click to reset width`}
                    onPointerDown={(e) => startResize(e, c.id)}
                    onDoubleClick={(e) => {
                      e.stopPropagation();
                      changePrefs(resizeColumn(COLUMNS, prefs, c.id, null));
                    }}
                  />
                </div>
              ))}
            </div>
            <button
              type="button"
              className="th th-columns"
              title={tr`Choose columns`}
              aria-label={tr`Choose columns`}
              aria-haspopup="dialog"
              aria-expanded={choosing}
              onClick={() => setChoosing((v) => !v)}
            >
              ⋮
            </button>
          </div>
          <div
            className="table-body"
            tabIndex={0}
            onKeyDown={move}
            onClick={(e) => {
              if (!(e.target as Element).closest(".tr")) onClear();
            }}
            onDragOver={(e) => {
              const at = belowLast();
              if (at && !(e.target as Element).closest(".tr")) overRow(e, at);
            }}
            onDragLeave={(e) => {
              if (rowDrag && !e.currentTarget.contains(e.relatedTarget as Node | null)) setDropAt(null);
            }}
            onDrop={(e) => {
              const at = belowLast();
              if (at && !(e.target as Element).closest(".tr")) dropRows(e, at);
            }}
            onContextMenu={(e) => {
              if (e.shiftKey) return;
              if ((e.target as Element).closest(".tr")) return;
              if (!onEmptyContextMenu) return;
              e.preventDefault();
              e.stopPropagation();
              onEmptyContextMenu({ x: e.clientX, y: e.clientY }, () => setChoosing(true));
            }}
          >
            {rows.length === 0 ? (
              <div className="empty">{empty}</div>
            ) : (
              <div className="table-rows" style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
                {virtualizer.getVirtualItems().map((v) => {
                  const t = rows[v.index]!;
                  const isSelected = selected.has(t.id);
                  return (
                    <div
                      key={t.id}
                      role="row"
                      aria-selected={isSelected}
                      className={[
                        "tr",
                        isSelected ? "selected" : "",
                        focus === t.id ? "focused" : "",
                        rowDrag?.ids.includes(t.id) ? "tr-dragged" : "",
                        dropAt?.id === t.id ? `drop-${dropAt.side}` : "",
                      ].join(" ")}
                      style={{ gridTemplateColumns: template, transform: `translateY(${v.start}px)`, height: ROW_HEIGHT }}
                      draggable={reorderable}
                      onDragStart={reorderable ? (e) => startRowDrag(e, t.id) : undefined}
                      onDragOver={(e) => overRow(e, rowSide(e, t.id))}
                      onDrop={(e) => dropRows(e, rowSide(e, t.id))}
                      onDragEnd={endRowDrag}
                      onMouseDown={(e) => {
                        if (e.shiftKey) e.preventDefault(); // don't select text
                      }}
                      onClick={(e) => click(e, v.index)}
                      onDoubleClick={() => onOpen(t.id)}
                      onContextMenu={(e) => {
                        if (e.shiftKey || !onRowContextMenu) return;
                        e.preventDefault();
                        e.stopPropagation();
                        onRowContextMenu({ x: e.clientX, y: e.clientY }, t.id);
                      }}
                    >
                      {checkboxes && (
                        <div role="gridcell" className="td td-check" onClick={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()}>
                          <input type="checkbox" tabIndex={-1} aria-label={tr`Select ${{ name: t.name }}`} checked={isSelected} onChange={() => toggle(t.id)} />
                        </div>
                      )}
                      {columns.map((c) => (
                        <div key={c.id} role="gridcell" className={`td ${c.align === "end" ? "end" : ""}`}>
                          {c.render(t, c.id === "activity" ? history?.get(t.id) : undefined, c.id === "activity" ? chartOptions : undefined)}
                        </div>
                      ))}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      </div>
      {choosing && <ColumnChooser columns={COLUMNS} prefs={prefs} onChange={changePrefs} onClose={() => setChoosing(false)} />}
      {headerMenu && (
        <ContextMenu
          anchor={headerMenu.anchor}
          ariaLabel={headerMenu.column ? tr`${{ label: headerMenu.column.label }} column options` : tr`Column options`}
          header={
            headerMenu.column
              ? { title: headerMenu.column.label === "#" ? tr`Queue position (#)` : headerMenu.column.label, subtitle: tr`Column options` }
              : { title: tr`Table columns` }
          }
          entries={buildHeaderMenuEntries(headerMenu.column)}
          onClose={() => setHeaderMenu(null)}
        />
      )}
      <div ref={dragLabel} className="queue-drag-label" aria-hidden="true" />
    </div>
  );
}
