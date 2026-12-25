// Details → Pieces: a square for each piece, or for a few when there are many. States differ in
// shape as well as colour: a square fills from the bottom as pieces arrive, is striped where
// they are downloading, and is crossed out where no connected peer has one.

import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { said } from "../i18n/said";
import { isRtl } from "../i18n/direction";
import { api } from "../api/client";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { formatBytes } from "../format";
import { useTheme } from "../theme";
import { applyUpdate, cellOf, cells, missingByReach, piecesPerCell, reachOf, type Cell, type PieceMap, type Reach } from "./pieceMap";
import "./pieceMap.css";
import { formatNumber } from "../i18n/format";

const POLL_MS = 1500;
/** Once every piece is here, little changes. */
const DONE_POLL_MS = 15_000;
/** A square and the gap after it, in CSS pixels. */
const SIZE = 11;
const STEP = SIZE + 2;
/** Rows drawn at most; beyond them a square stands for more pieces. */
const ROWS = 28;

/** Poll a torrent's map: undefined while loading, null while the server doesn't know it. */
function usePieceMap(id: string): { map: PieceMap | null | undefined; error: string | null } {
  const [map, setMap] = useState<PieceMap | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let have: PieceMap | null = null;
    const poll = async () => {
      let next = POLL_MS;
      if (!document.hidden || !have) {
        try {
          const update = await api.pieces(id, have?.revision);
          if (stopped) return;
          have = update && applyUpdate(have, update);
          if (have?.pieces.every((p) => p >> 6 >= 2)) next = DONE_POLL_MS;
          setMap(have);
          setError(null);
        } catch (e) {
          if (stopped) return;
          setError(e instanceof Error ? e.message : String(e));
        }
      }
      timer = setTimeout(() => void poll(), next);
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [id]);
  return { map, error };
}

export function PiecesTab({ summary, pieceLength }: { summary: TorrentSummary; pieceLength: number }) {
  const { map, error } = usePieceMap(summary.id);
  if (error && !map) return <p className="error-text">{said(error)}</p>;
  if (map === undefined) return <p className="muted"><Trans>Loading…</Trans></p>;
  if (map === null || map.pieces.length === 0) {
    return (
      <p className="muted">
        {summary.state === "metadata" ? (
          <Trans>The pieces show here once the magnet link&apos;s metadata has arrived.</Trans>
        ) : (
          <Trans>The pieces show here once the files have been checked.</Trans>
        )}
      </p>
    );
  }
  return (
    <>
      {error && <p className="error-text">{said(error)}</p>}
      <PieceMapView map={map} pieceLength={pieceLength} />
    </>
  );
}

export function PieceMapView({ map, pieceLength }: { map: PieceMap; pieceLength: number }) {
  const count = map.pieces.length;
  const [columns, setColumns] = useState(0);
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setColumns(Math.max(1, Math.floor((el.clientWidth + 2) / STEP)));
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const perCell = piecesPerCell(count, Math.max(1, columns) * ROWS);
  const squares = useMemo(() => cells(map, perCell), [map, perCell]);
  const all = useMemo(() => cellOf(map, 0, count), [map, count]);
  const reach = useMemo(() => missingByReach(map), [map]);

  return (
    <div className="pieces">
      <p>
        {pieceLength > 0
          ? plural({ pieces: count }, { one: `# piece of ${{ size: formatBytes(pieceLength) }}.`, other: `# pieces of ${{ size: formatBytes(pieceLength) }} each.` })
          : plural({ pieces: count }, { one: "# piece.", other: "# pieces." })}{" "}
        {perCell > 1 && plural({ pieces: perCell }, { one: "Each square is # piece.", other: "Each square is # pieces, filled as they arrive." })}{" "}
        <Availability cell={all} seeds={map.seeds} />
      </p>
      <Legend all={all} reach={reach} />
      <div ref={box} className="pieces-box">
        {columns > 0 && <Grid squares={squares} columns={columns} label={describe(all, true)} />}
      </div>
    </div>
  );
}

function Availability({ cell, seeds }: { cell: Cell; seeds: number }) {
  const full = seeds > 0 ? plural({ seeds }, { one: "# connected peer has every piece.", other: "# connected peers have every piece." }) : null;
  if (cell.rarest === null) return <>{full}</>;
  return (
    <>
      {full ??
        (cell.rarest === 0
          ? t`The connected peers don't have every missing piece between them.`
          : plural({ peers: cell.rarest }, { one: "The rarest missing piece is with # connected peer.", other: "The rarest missing piece is with # connected peers." }))}
    </>
  );
}

const REACH_LABEL: Record<Reach, string> = {
  none: t`Missing, and no connected peer has it`,
  one: t`Missing, 1 peer has it`,
  few: t`Missing, 2 to 4 peers have it`,
  many: t`Missing, 5 or more peers have it`,
};

/** What each square means, and how many pieces are so: the map in words. */
function Legend({ all, reach }: { all: Cell; reach: Record<Reach, number> }) {
  const one = (part: Partial<Cell>): Cell => ({ from: 0, to: 1, here: 0, downloading: 0, missing: 0, skipped: 0, rarest: null, ...part });
  const items: { key: string; cell: Cell; label: ReactNode; count: number }[] = [
    { key: "here", cell: one({ here: 1 }), label: t`Here`, count: all.here },
    { key: "downloading", cell: one({ downloading: 1 }), label: t`Downloading`, count: all.downloading },
    { key: "many", cell: one({ missing: 1, rarest: 5 }), label: REACH_LABEL.many, count: reach.many },
    { key: "few", cell: one({ missing: 1, rarest: 2 }), label: REACH_LABEL.few, count: reach.few },
    { key: "one", cell: one({ missing: 1, rarest: 1 }), label: REACH_LABEL.one, count: reach.one },
    { key: "none", cell: one({ missing: 1, rarest: 0 }), label: REACH_LABEL.none, count: reach.none },
    { key: "skipped", cell: one({ skipped: 1 }), label: t`Not wanted`, count: all.skipped },
  ];
  return (
    <ul className="pieces-legend">
      {items
        .filter((i) => i.count > 0 || i.key === "here")
        .map((i) => (
          <li key={i.key}>
            <Canvas squares={[i.cell]} columns={1} />
            <span>{i.label}</span> <strong>{formatNumber(i.count)}</strong>
          </li>
        ))}
    </ul>
  );
}

/** A square, or all of them, in words. */
function describe(c: Cell, whole = false): string {
  const parts = [
    c.here > 0 && t`${{ number: formatNumber(c.here) }} here`,
    c.downloading > 0 && t`${{ number: formatNumber(c.downloading) }} downloading`,
    c.missing > 0 && t`${{ number: formatNumber(c.missing) }} missing`,
    c.skipped > 0 && t`${{ number: formatNumber(c.skipped) }} not wanted`,
  ].filter(Boolean);
  const said = parts.join(", ");
  return whole ? t`Piece map: ${said}` : said;
}

function pieceRange(c: Cell): string {
  const first = formatNumber(c.from + 1);
  const last = formatNumber(c.to);
  return c.to - c.from === 1 ? t`Piece ${first}` : t`Pieces ${first} to ${last}`;
}

function rarity(c: Cell): string | null {
  if (c.rarest === null) return null;
  if (c.to - c.from === 1) {
    return c.rarest === 0 ? t`No connected peer has it` : plural({ peers: c.rarest }, { one: "# connected peer has it", other: "# connected peers have it" });
  }
  return c.rarest === 0
    ? t`Rarest missing: no connected peer`
    : plural({ peers: c.rarest }, { one: "Rarest missing: # connected peer", other: "Rarest missing: # connected peers" });
}

/** The squares, with one's numbers beside it on hover, on a tap, or with the arrow keys. */
function Grid({ squares, columns, label }: { squares: readonly Cell[]; columns: number; label: string }) {
  const [at, setAt] = useState<number | null>(null);
  const cell = at === null ? undefined : squares[at];
  const pick = (e: { clientX: number; clientY: number; currentTarget: HTMLElement }) => {
    const r = e.currentTarget.getBoundingClientRect();
    const column = Math.floor((e.clientX - r.left) / STEP);
    const index = Math.floor((e.clientY - r.top) / STEP) * columns + column;
    setAt(column >= 0 && column < columns && index >= 0 && index < squares.length ? index : null);
  };
  const keys = (e: KeyboardEvent) => {
    const by = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: columns, ArrowUp: -columns }[e.key];
    if (e.key === "Escape" && at !== null) {
      e.stopPropagation();
      setAt(null);
    } else if (by !== undefined) {
      e.preventDefault();
      setAt(Math.min(squares.length - 1, Math.max(0, at === null ? 0 : at + by)));
    }
  };
  const x = at === null ? 0 : (at % columns) * STEP;
  const y = at === null ? 0 : Math.floor(at / columns) * STEP;
  const along = columns > 1 ? (x / ((columns - 1) * STEP)) * 100 : 0;
  return (
    <div
      className="pieces-grid"
      dir="ltr"
      role="group"
      aria-label={label}
      tabIndex={0}
      onPointerMove={pick}
      onPointerDown={pick}
      onPointerLeave={(e) => {
        if (e.pointerType === "mouse") setAt(null);
      }}
      onBlur={() => setAt(null)}
      onKeyDown={keys}
    >
      <Canvas squares={squares} columns={columns} picked={at} />
      {cell && (
        <div
          className="pieces-tip"
          dir={isRtl() ? "rtl" : undefined}
          role="status"
          // As far left of the square as the square is along the row, so it always fits.
          style={{ top: y + STEP + 4, left: `${along}%`, transform: `translateX(-${along}%)` }}
        >
          <strong>{pieceRange(cell)}</strong>
          <span>{describe(cell)}</span>
          {rarity(cell) && <span>{rarity(cell)}</span>}
        </div>
      )}
    </div>
  );
}

/** What draws a square: read from the page, so that both themes work. */
type Inks = { here: string; line: string; mark: string; tint: Record<Reach, string>; pick: string };

function inks(el: HTMLElement): Inks {
  const style = getComputedStyle(el);
  const ink = (name: string) => style.getPropertyValue(`--piece-${name}`).trim();
  return {
    here: ink("here"),
    line: ink("line"),
    mark: ink("mark"),
    pick: ink("pick"),
    tint: { none: ink("none"), one: ink("one"), few: ink("few"), many: ink("many") },
  };
}

function Canvas({ squares, columns, picked = null }: { squares: readonly Cell[]; columns: number; picked?: number | null }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const theme = useTheme();
  const [dark, setDark] = useState(false);
  useEffect(() => {
    // The system's own switch between light and dark, while the theme follows it.
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const changed = () => setDark(media.matches);
    changed();
    media.addEventListener("change", changed);
    return () => media.removeEventListener("change", changed);
  }, []);
  const width = columns * STEP - 2;
  const height = Math.ceil(squares.length / columns) * STEP - 2;

  useLayoutEffect(() => {
    const el = canvas.current;
    const g = el?.getContext("2d");
    if (!el || !g) return;
    const scale = window.devicePixelRatio || 1;
    el.width = Math.round(width * scale);
    el.height = Math.round(height * scale);
    g.scale(scale, scale);
    const ink = inks(el);
    squares.forEach((c, i) => {
      const x = (i % columns) * STEP;
      const y = Math.floor(i / columns) * STEP;
      draw(g, ink, c, x, y);
      if (i === picked) {
        g.strokeStyle = ink.pick;
        g.lineWidth = 2;
        g.strokeRect(x, y, SIZE, SIZE);
      }
    });
  }, [squares, columns, picked, width, height, theme, dark]);

  return <canvas ref={canvas} style={{ width, height }} aria-hidden="true" />;
}

function draw(g: CanvasRenderingContext2D, ink: Inks, c: Cell, x: number, y: number) {
  const total = c.to - c.from;
  if (c.skipped === total) {
    // Nothing to wait for: a dash.
    g.fillStyle = ink.mark;
    g.fillRect(x + 3, y + SIZE / 2 - 0.5, SIZE - 6, 1);
    return;
  }
  const reach = c.rarest === null ? null : reachOf(c.rarest);
  if (reach) {
    g.fillStyle = ink.tint[reach];
    g.fillRect(x, y, SIZE, SIZE);
  }
  // Never empty when something is there, nor full when something is not.
  const share = (n: number) => (n === 0 ? 0 : Math.min(SIZE, Math.max(2, Math.round((n / total) * SIZE))));
  let here = share(c.here);
  if (c.here < total && here >= SIZE - 1) here = SIZE - 2;
  g.fillStyle = ink.here;
  g.fillRect(x, y + SIZE - here, SIZE, here);
  const coming = c.downloading === total ? SIZE : Math.min(SIZE - here, share(c.downloading));
  if (coming > 0) {
    g.save();
    g.beginPath();
    g.rect(x, y + SIZE - here - coming, SIZE, coming);
    g.clip();
    g.strokeStyle = ink.here;
    g.lineWidth = 1.5;
    g.beginPath();
    for (let d = -SIZE; d <= SIZE; d += 4) {
      g.moveTo(x + d, y + SIZE);
      g.lineTo(x + d + SIZE, y);
    }
    g.stroke();
    g.restore();
  }
  if (c.here < total) {
    g.strokeStyle = ink.line;
    g.lineWidth = 1;
    g.strokeRect(x + 0.5, y + 0.5, SIZE - 1, SIZE - 1);
  }
  if (reach === "none") {
    g.strokeStyle = ink.mark;
    g.lineWidth = 1.5;
    g.beginPath();
    g.moveTo(x + 3, y + 3);
    g.lineTo(x + SIZE - 3, y + SIZE - 3);
    g.moveTo(x + SIZE - 3, y + 3);
    g.lineTo(x + 3, y + SIZE - 3);
    g.stroke();
  }
}
