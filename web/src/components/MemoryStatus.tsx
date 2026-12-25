import { ph, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState } from "react";

import { api } from "../api/client";
import type { MemoryUsage } from "../api/generated/MemoryUsage";
import { formatBytes } from "../format";
import {
  type BarPart,
  barParts,
  canSwitch,
  columnName,
  effectiveMode,
  groupName,
  loadMemoryMode,
  type MemoryGroup,
  type MemoryMode,
  memoryRows,
  memoryText,
  otherModeName,
  partName,
  partsOf,
  saveMemoryMode,
  spaceColumns,
  spaceTotal,
} from "./memory";
import { Tip } from "./Tip";
import "./memory.css";

const POLL_MS = 5_000;

/**
 * The status bar's memory segment: what the whole apitorrent process uses or, after a click,
 * what the page's space holds of it (when the user has several spaces). Hovering breaks it
 * down: by space, then the server's own parts.
 */
export function MemoryStatus() {
  const [usage, setUsage] = useState<MemoryUsage | null>(null);
  const [chosen, setChosen] = useState<MemoryMode>(loadMemoryMode);
  useEffect(() => {
    let alive = true;
    const load = () =>
      api.memory().then(
        (m) => alive && setUsage(m),
        // A daemon from before this has no such route: show nothing.
        () => alive && setUsage(null),
      );
    load();
    const timer = setInterval(load, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, []);
  if (!usage) return null;
  const mode = effectiveMode(usage, chosen);
  const text = memoryText(usage, mode);
  const next = canSwitch(usage) ? otherModeName(usage, mode) : undefined;
  const press = () => {
    const to = mode === "all" ? "space" : "all";
    setChosen(to);
    saveMemoryMode(to);
  };
  return (
    <Tip
      label={next ? t`${text}. Details; press to show memory for ${next}` : t`${text}. Details`}
      className="memory-tip"
      buttonClassName="memory-seg"
      onPress={next ? press : undefined}
      trigger={text}
    >
      <MemoryDetail usage={usage} nextName={next} />
    </Tip>
  );
}

/** The breakdown for the hover. Spans only: the bubble sits in a span. */
export function MemoryDetail({ usage, nextName }: { usage: MemoryUsage; nextName?: string }) {
  const rows = memoryRows(usage.spaces);
  const columns = spaceColumns(rows);
  const other = usage.server.find((p) => p.kind === "otherSpaces");
  const bar = barParts(usage);
  const total = bar.reduce((n, p) => n + p.bytes, 0);
  const groups = bar.map((p) => p.group).filter((g) => g !== "spaces");
  const describe = (p: BarPart) => `${groupName(p.group, usage)} ${formatBytes(p.bytes)}`;
  return (
    <span className="memory-detail">
      <span className="memory-title">
        <span><Trans>All of apitorrent</Trans></span>
        <span>{usage.process === null ? t`unavailable` : formatBytes(usage.process)}</span>
      </span>
      {total > 0 && (
        <span className="memory-bar" role="img" aria-label={bar.map(describe).join(", ")}>
          {bar.map((p) => (
            <span key={p.group} className={`memory-bar-part memory-${p.group}`} style={{ flexGrow: p.bytes }} />
          ))}
        </span>
      )}
      <span className="memory-grid" role="table" aria-label={t`Memory by space`} style={{ gridTemplateColumns: `minmax(0, 1fr) repeat(${columns.length + 1}, auto)` }}>
        <span className="memory-row memory-head" role="row">
          <span role="columnheader">
            <Swatch group="spaces" shown={total > 0} />
            <Trans>Space</Trans>
          </span>
          {columns.map((c) => (
            <span key={c} role="columnheader">{columnName(c)}</span>
          ))}
          <span role="columnheader"><Trans>Total</Trans></span>
        </span>
        {rows.map((r) => (
          <span key={r.key} className={r.here ? "memory-row memory-here" : "memory-row"} role="row">
            <span className="memory-name" role="rowheader">
              {r.name}
              {r.here && rows.length > 1 && <span className="muted"> <Trans>(this space)</Trans></span>}
            </span>
            {columns.map((c) => (
              <span key={c} role="cell">{formatBytes(r[c])}</span>
            ))}
            <span role="cell">{formatBytes(spaceTotal(r))}</span>
          </span>
        ))}
        {other && other.bytes > 0 && (
          <span className="memory-row memory-muted" role="row">
            <span role="rowheader"><Trans>Other spaces</Trans></span>
            {columns.map((c) => (
              <span key={c} role="cell" />
            ))}
            <span role="cell">{formatBytes(other.bytes)}</span>
          </span>
        )}
      </span>
      {groups.length > 0 && (
        <span className="memory-grid memory-parts" role="table" aria-label={t`The server's memory`}>
          {groups.map((g) => (
            <MemoryGroupRows key={g} group={g} usage={usage} bytes={bar.find((p) => p.group === g)?.bytes ?? 0} />
          ))}
        </span>
      )}
      <span>
        <Trans>
          Pieces being downloaded use {ph({ piecesUsed: formatBytes(usage.piecesUsed) })} of the server&apos;s {ph({ piecesLimit: formatBytes(usage.piecesLimit) })}{" "}
          memory limit.
        </Trans>
      </span>
      <span className="muted memory-hint">
        <Trans>
          A space&apos;s state is what its torrents keep while they run: pieces had and wanted, file tables, trackers and
          the peers they know. Peers are their connections and buffers. Kept for reuse is memory freed and held by the
          allocator, which it hands out again before asking the system for more.
        </Trans>
        {usage.shared && ` ${t`A torrent in more than one space counts in each, but is only kept in memory once.`}`}
      </span>
      {nextName && <span className="muted memory-hint"><Trans>Click to show memory for {nextName}.</Trans></span>}
    </span>
  );
}

/** A group's heading row with its colour, and a row for each part it has. */
function MemoryGroupRows({ group, usage, bytes }: { group: MemoryGroup; usage: MemoryUsage; bytes: number }) {
  const parts = partsOf(usage, group);
  // A group of one part shows just the heading, named for the part.
  const items = group === "plugins" ? (parts[0]?.items ?? []) : parts.length > 1 ? parts.map((p) => ({ name: partName(p.kind), bytes: p.bytes })) : [];
  const name = parts.length === 1 && group !== "plugins" ? partName(parts[0]!.kind) : groupName(group, usage);
  return (
    <>
      <span className="memory-row memory-group" role="row">
        <span role="rowheader">
          <Swatch group={group} shown />
          {name}
        </span>
        <span role="cell">{formatBytes(bytes)}</span>
      </span>
      {items.map((i) => (
        <span key={i.name} className="memory-row memory-item" role="row">
          <span role="rowheader" dir="auto">{i.name}</span>
          <span role="cell">{formatBytes(i.bytes)}</span>
        </span>
      ))}
    </>
  );
}

function Swatch({ group, shown }: { group: MemoryGroup; shown: boolean }) {
  return shown ? <span className={`memory-swatch memory-${group}`} aria-hidden /> : null;
}
