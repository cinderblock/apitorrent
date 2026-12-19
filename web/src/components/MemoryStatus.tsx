import { useEffect, useState } from "react";

import { api } from "../api/client";
import type { MemoryUsage } from "../api/generated/MemoryUsage";
import { formatBytes } from "../format";
import {
  canSwitch,
  effectiveMode,
  loadMemoryMode,
  type MemoryMode,
  memoryRows,
  memoryText,
  otherModeName,
  saveMemoryMode,
} from "./memory";
import { Tip } from "./Tip";
import "./memory.css";

const POLL_MS = 5_000;

/**
 * The status bar's memory segment: what the whole apitorrent process uses or, after a click,
 * what the page's space holds of it (when the user has several spaces). Hovering breaks it
 * down by space.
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
      label={next ? `${text}. Details; press to show ${next}` : `${text}. Details`}
      className="memory-tip"
      buttonClassName="memory-seg"
      onPress={next ? press : undefined}
      trigger={text}
    >
      <MemoryDetail usage={usage} nextName={next} />
    </Tip>
  );
}

/** The breakdown by space, for the hover. Spans only: the bubble sits in a span. */
export function MemoryDetail({ usage, nextName }: { usage: MemoryUsage; nextName?: string }) {
  const rows = memoryRows(usage.spaces);
  return (
    <span className="memory-detail">
      <span className="memory-title">
        <span>All of apitorrent</span>
        <span>{usage.process === null ? "unavailable" : formatBytes(usage.process)}</span>
      </span>
      <span className="memory-grid" role="table" aria-label="Memory by space">
        <span className="memory-row memory-head" role="row">
          <span role="columnheader">Space</span>
          <span role="columnheader">Pieces</span>
          <span role="columnheader">Metadata</span>
          <span role="columnheader">Total</span>
        </span>
        {rows.map((r) => (
          <span key={r.key} className={r.here ? "memory-row memory-here" : "memory-row"} role="row">
            <span className="memory-name" role="rowheader">
              {r.name}
              {r.here && rows.length > 1 && <span className="muted"> (this space)</span>}
            </span>
            <span role="cell">{formatBytes(r.pieces)}</span>
            <span role="cell">{formatBytes(r.metadata)}</span>
            <span role="cell">{formatBytes(r.pieces + r.metadata)}</span>
          </span>
        ))}
        {usage.other !== null && (
          <span className="memory-row memory-other" role="row">
            <span role="rowheader">Everything else</span>
            <span role="cell" />
            <span role="cell" />
            <span role="cell">{formatBytes(usage.other)}</span>
          </span>
        )}
      </span>
      <span>
        Pieces being downloaded use {formatBytes(usage.piecesUsed)} of the server&apos;s {formatBytes(usage.piecesLimit)}{" "}
        limit.
      </span>
      <span className="muted memory-hint">
        A space counts its torrents&apos; pieces and metadata. Connections, the DHT, the database, plugins and the program
        itself are in everything else.
        {usage.shared && " A torrent in several spaces counts in each of them."}
      </span>
      {nextName && <span className="muted memory-hint">Click to show {nextName}.</span>}
    </span>
  );
}
