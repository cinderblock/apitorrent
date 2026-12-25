// Speeds over time and all-time totals: a click on the sidebar's transfer chart, or on the
// rates in the status bar.

import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";

import { said } from "../i18n/said";
import { isRtl } from "../i18n/direction";
import { api } from "../api/client";
import type { HistoryRange } from "../api/generated/HistoryRange";
import type { TransferHistory } from "../api/generated/TransferHistory";
import type { TransferTotals } from "../api/generated/TransferTotals";
import { formatBytes, formatDateTime, formatRate, formatRatio, formatUtc, NO_RATE } from "../format";
import { Tip } from "./Tip";
import { markLabel, speedMarks, stepPath, stretchAt, stretches, stretchLabel, timeMarks, type Stretch } from "./transfer";
import "./transfer.css";

const POLL_MS = 15_000;

const RANGES: { range: HistoryRange; label: string }[] = [
  { range: "day", label: t`Day` },
  { range: "week", label: t`Week` },
  { range: "month", label: t`Month` },
  { range: "year", label: t`Year` },
  { range: "all", label: t({ message: "All", context: "time range" }) },
];

function rate(bytesPerSecond: number): string {
  return formatRate(Math.round(bytesPerSecond)) || NO_RATE;
}

/** Poll a history. While another range loads, the last one stays. */
function useHistory(range: HistoryRange, server: boolean) {
  const [state, setState] = useState<{ history: TransferHistory; range: HistoryRange; server: boolean } | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      try {
        const history = await api.transfer(range, server);
        if (stopped) return;
        setState({ history, range, server });
        setError(null);
      } catch (e) {
        if (stopped) return;
        setError(e instanceof Error ? e.message : String(e));
      }
      timer = setTimeout(() => void poll(), POLL_MS);
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [range, server]);
  return { state, error, loading: state?.range !== range || state.server !== server };
}

export function TransferDialog({
  space,
  serverAdmin,
  onClose,
}: {
  /** The current space's name, when there are several. */
  space: string | null;
  /** May see the whole server's. */
  serverAdmin: boolean;
  onClose: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
  }, []);
  const [range, setRange] = useState<HistoryRange>("day");
  const bothScopes = serverAdmin && space !== null;
  // With one space, an admin sees the server's: it also has what deleted spaces transferred.
  const [server, setServer] = useState(serverAdmin && !bothScopes);
  const { state, error, loading } = useHistory(range, server);

  return (
    <dialog ref={dialog} className="dialog transfer-dialog" onClose={onClose} aria-labelledby="transfer-title">
      <h2 id="transfer-title">
        <Trans>Speeds and totals</Trans>
      </h2>
      {bothScopes && (
        <div className="segmented" role="group" aria-label={t`Whose transfers`}>
          <button type="button" className={server ? "" : "active"} aria-pressed={!server} onClick={() => setServer(false)}>
            {space}
          </button>
          <button type="button" className={server ? "active" : ""} aria-pressed={server} onClick={() => setServer(true)}>
            <Trans>Whole server</Trans>
          </button>
        </div>
      )}
      {error && (
        <p className="error-text" role="alert">
          {said(error)}
        </p>
      )}
      {state ? (
        <div className={loading ? "transfer-body transfer-stale" : "transfer-body"} aria-busy={loading}>
          <Totals totals={state.history.totals} />
          <div className="segmented transfer-ranges" role="group" aria-label={t`How far back`}>
            {RANGES.map((r) => (
              <button key={r.range} type="button" className={r.range === range ? "active" : ""} aria-pressed={r.range === range} onClick={() => setRange(r.range)}>
                {r.label}
              </button>
            ))}
          </div>
          <SpeedsOverTime history={state.history} range={state.range} />
          <Counting totals={state.history.totals} server={state.server} />
        </div>
      ) : (
        !error && (
          <p className="muted">
            <Trans>Loading…</Trans>
          </p>
        )
      )}
      <div className="actions">
        <button type="button" className="primary" onClick={onClose}>
          <Trans>Done</Trans>
        </button>
      </div>
    </dialog>
  );
}

function Totals({ totals }: { totals: TransferTotals }) {
  return (
    <dl className="transfer-totals">
      <div>
        <dt>
          <Trans>Downloaded in all</Trans>
        </dt>
        <dd>{formatBytes(totals.downloaded)}</dd>
      </div>
      <div>
        <dt>
          <Trans>Uploaded in all</Trans>
        </dt>
        <dd>{formatBytes(totals.uploaded)}</dd>
      </div>
      <div>
        <dt>
          <Trans>Ratio</Trans>
        </dt>
        <dd>{formatRatio(totals.uploaded, totals.downloaded)}</dd>
      </div>
    </dl>
  );
}

/** Since when it counts, and what it started with. */
function Counting({ totals, server }: { totals: TransferTotals; server: boolean }) {
  const started = totals.startedWithDownloaded > 0 || totals.startedWithUploaded > 0;
  return (
    <p className="muted transfer-counting">
      <Tip label={t`Counting since ${{ time: formatDateTime(totals.since) }}. Show in UTC`} trigger={<Trans>Counting since {ph({ time: formatDateTime(totals.since) })}.</Trans>} buttonClassName="transfer-since">
        {formatUtc(totals.since)}
      </Tip>{" "}
      {started && (
        <>
          <Trans>
            The totals include {ph({ downloaded: formatBytes(totals.startedWithDownloaded) })} downloaded and {ph({ uploaded: formatBytes(totals.startedWithUploaded) })} uploaded before then by the torrents
            that were here at the time.
          </Trans>{" "}
        </>
      )}
      {server ? (
        <Trans>Removing a torrent or a space doesn&apos;t reduce the totals. What imported torrents transferred in another client isn&apos;t included.</Trans>
      ) : (
        <Trans>Removing a torrent doesn&apos;t reduce the totals. What imported torrents transferred in another client isn&apos;t included.</Trans>
      )}
    </p>
  );
}

function SpeedsOverTime({ history, range }: { history: TransferHistory; range: HistoryRange }) {
  const all = useMemo(() => stretches(history), [history]);
  const [table, setTable] = useState(false);
  const sum = (of: (s: Stretch) => number) => formatBytes(all.reduce((n, s) => n + of(s), 0));
  return (
    <>
      <ul className="transfer-legend">
        <li>
          <span className="transfer-key down" aria-hidden="true" />
          <Trans>Download</Trans> <strong>{sum((s) => s.downloaded)}</strong>
        </li>
        <li>
          <span className="transfer-key up" aria-hidden="true" />
          <Trans>Upload</Trans> <strong>{sum((s) => s.uploaded)}</strong>
        </li>
        <li className="transfer-view">
          <button type="button" className="link" aria-pressed={table} onClick={() => setTable(!table)}>
            {table ? <Trans>Show as a chart</Trans> : <Trans>Show as a table</Trans>}
          </button>
        </li>
      </ul>
      {table ? <Table all={all} range={range} /> : <Chart all={all} history={history} range={range} />}
    </>
  );
}

const HEIGHT = 220;
const LEFT = 76;
const RIGHT = 8;
/** About what the numbers beside the line need. */
const TIP_WIDTH = 240;
const TOP = 10;
const BOTTOM = 24;

function Chart({ all, history, range }: { all: readonly Stretch[]; history: TransferHistory; range: HistoryRange }) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [at, setAt] = useState<number | null>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setWidth(el.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  const { from, until } = history;
  const plot = Math.max(1, width - LEFT - RIGHT);
  const x = (ms: number) => LEFT + ((ms - from) / Math.max(1, until - from)) * plot;
  const marks = speedMarks(all.reduce((n, s) => Math.max(n, s.down, s.up), 0));
  const top = marks.at(-1)!;
  const floor = HEIGHT - BOTTOM;
  const y = (speed: number) => floor - (speed / top) * (floor - TOP);
  const times = timeMarks(from, until, Math.max(2, Math.floor(plot / 74)));
  const down = stepPath(all, (s) => y(s.down), x);
  const up = stepPath(all, (s) => y(s.up), x);
  // One could be gone after a poll.
  const index = at === null || all.length === 0 ? null : Math.min(at, all.length - 1);
  const picked = index === null ? undefined : all[index]!;

  const pick = (e: { clientX: number; currentTarget: HTMLElement }) => {
    const r = e.currentTarget.getBoundingClientRect();
    setAt(stretchAt(all, from + ((e.clientX - r.left - LEFT) / plot) * (until - from)));
  };
  const keys = (e: KeyboardEvent) => {
    const last = all.length - 1;
    const now = index ?? last;
    const to = { ArrowLeft: now - 1, ArrowRight: now + 1, Home: 0, End: last }[e.key];
    if (e.key === "Escape" && index !== null) {
      // Not the dialog too.
      e.preventDefault();
      setAt(null);
    } else if (to !== undefined && last >= 0) {
      e.preventDefault();
      setAt(index === null ? last : Math.min(last, Math.max(0, to)));
    }
  };

  const middle = picked ? x((picked.from + picked.to) / 2) : 0;
  return (
    <div
      ref={box}
      className="transfer-chart"
      dir="ltr"
      role="group"
      aria-label={t`Speeds over time. The arrow keys go through it.`}
      tabIndex={0}
      onPointerMove={pick}
      onPointerDown={pick}
      onPointerLeave={(e) => {
        if (e.pointerType === "mouse") setAt(null);
      }}
      onBlur={() => setAt(null)}
      onKeyDown={keys}
    >
      {width > 0 && (
        <svg width={width} height={HEIGHT} aria-hidden="true">
          {marks.map((m) => (
            <g key={m}>
              <line className={m === 0 ? "transfer-base" : "transfer-grid"} x1={LEFT} x2={width - RIGHT} y1={y(m)} y2={y(m)} />
              <text x={LEFT - 8} y={y(m)} dy="0.32em" textAnchor="end">
                {rate(m)}
              </text>
            </g>
          ))}
          {times.at.map((ms) => (
            <text key={ms} x={Math.min(x(ms), width - 24)} y={HEIGHT - 6} textAnchor={x(ms) < LEFT + 12 ? "start" : "middle"}>
              {markLabel(ms, times.unit, range)}
            </text>
          ))}
          {all.length > 0 && (
            <>
              <path className="transfer-area" d={`${down}V${floor}H${x(all[0]!.from).toFixed(1)}Z`} />
              <path className="transfer-line down" d={down} />
              <path className="transfer-line up" d={up} />
            </>
          )}
          {picked && (
            <>
              <line className="transfer-cross" x1={middle} x2={middle} y1={TOP} y2={floor} />
              <circle className="transfer-dot down" cx={middle} cy={y(picked.down)} r={4} />
              <circle className="transfer-dot up" cx={middle} cy={y(picked.up)} r={4} />
            </>
          )}
        </svg>
      )}
      {all.length === 0 && width > 0 && (
        <p className="transfer-empty muted" dir={isRtl() ? "rtl" : undefined}>
          <Trans>Counting has only just begun.</Trans>
        </p>
      )}
      {picked && (
        <div
          className="transfer-tip"
          dir={isRtl() ? "rtl" : undefined}
          role="status"
          style={tipPlace(middle, width)}
        >
          <Row kind="down" name={t`Download`} speed={picked.down} bytes={picked.downloaded} />
          <Row kind="up" name={t`Upload`} speed={picked.up} bytes={picked.uploaded} />
          <span className="transfer-when">{stretchLabel(picked, range)}</span>
          <small className="muted">{formatUtc(picked.from)}</small>
        </div>
      )}
    </div>
  );
}

/** Beside the line; above the chart where half of it is too narrow for that. */
function tipPlace(middle: number, width: number): CSSProperties {
  if (width < 2 * TIP_WIDTH + LEFT) {
    const along = (middle / width) * 100;
    return { top: "auto", bottom: "100%", left: `${along}%`, transform: `translateX(-${along}%)` };
  }
  return middle > (LEFT + width) / 2 ? { right: width - middle + 10 } : { left: middle + 10 };
}

function Row({ kind, name, speed, bytes }: { kind: "down" | "up"; name: ReactNode; speed: number; bytes: number }) {
  return (
    <span className="transfer-tip-row">
      <span className={`transfer-key ${kind}`} aria-hidden="true" />
      <strong>{rate(speed)}</strong>
      <span className="muted">
        {name} · {formatBytes(bytes)}
      </span>
    </span>
  );
}

function Table({ all, range }: { all: readonly Stretch[]; range: HistoryRange }) {
  return (
    <div className="transfer-table" tabIndex={0} role="group" aria-label={t`Speeds over time`}>
      <table className="list">
        <thead>
          <tr>
            <th scope="col">
              <Trans>When</Trans>
            </th>
            <th scope="col">
              <Trans>Download</Trans>
            </th>
            <th scope="col">
              <Trans>Upload</Trans>
            </th>
          </tr>
        </thead>
        <tbody>
          {all.toReversed().map((s) => (
            <tr key={s.from}>
              <td>
                {stretchLabel(s, range)} <small className="muted">{formatUtc(s.from)}</small>
              </td>
              <td>
                {rate(s.down)} <small className="muted">{formatBytes(s.downloaded)}</small>
              </td>
              <td>
                {rate(s.up)} <small className="muted">{formatBytes(s.uploaded)}</small>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
