import { useEffect, useState } from "react";

import { api } from "../api/client";
import type { StorageVolume } from "../api/generated/StorageVolume";
import { formatBytes } from "../format";
import {
  STORAGE_MODE_NAMES,
  type StorageMode,
  loadStorageMode,
  nextMode,
  percentFree,
  percentUsed,
  saveStorageMode,
  segmentText,
  usedFraction,
  volumeLabels,
  volumeProblem,
  volumeTone,
} from "./storage";
import { Tip } from "./Tip";
import "./storage.css";

/** Disks change slowly; this is often enough to see a download fill one. */
const POLL_MS = 15_000;

/**
 * One status bar segment per disk holding this space's folders or torrents: a usage meter
 * and, by the chosen mode, free space, percent used, free of total or torrents' size. A
 * click moves every segment to the next mode; hovering shows all the numbers.
 */
export function StorageStatus() {
  const [volumes, setVolumes] = useState<StorageVolume[] | null>(null);
  const [mode, setMode] = useState<StorageMode>(loadStorageMode);
  useEffect(() => {
    let alive = true;
    const load = () =>
      api.storage().then(
        (v) => alive && setVolumes(v),
        // A daemon from before this has no such route: show nothing.
        () => alive && setVolumes(null),
      );
    load();
    const timer = setInterval(load, POLL_MS);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, []);
  if (!volumes || volumes.length === 0) return null;
  const labels = volumeLabels(volumes);
  const next = nextMode(mode);
  const press = () => {
    setMode(next);
    saveStorageMode(next);
  };
  return (
    <>
      {volumes.map((v, i) => {
        const text = segmentText(v, mode);
        const tone = volumeTone(v);
        return (
          <Tip
            key={v.mountPoint}
            label={`Disk ${labels[i] ?? v.mountPoint}: ${text}. Details; press to show ${STORAGE_MODE_NAMES[next]}`}
            className="storage-tip"
            buttonClassName={`storage-seg storage-${tone}`}
            onPress={press}
            trigger={
              <>
                <span className="storage-meter" aria-hidden="true">
                  <span style={{ width: `${usedFraction(v) * 100}%` }} />
                </span>
                <span className="storage-name">{labels[i] ?? v.mountPoint}</span>
                <span>{text}</span>
              </>
            }
          >
            <VolumeDetail volume={v} nextName={STORAGE_MODE_NAMES[next]} />
          </Tip>
        );
      })}
    </>
  );
}

/** Everything about one disk, for its hover. Spans only: the bubble sits in a span. */
export function VolumeDetail({ volume: v, nextName }: { volume: StorageVolume; nextName: string }) {
  const problem = volumeProblem(v);
  const rows: [string, string][] =
    v.error === null
      ? [
          ["Size", formatBytes(v.total)],
          ["Used", `${formatBytes(v.total - v.free)} (${percentUsed(v)})`],
          ["Free", `${formatBytes(v.free)} (${percentFree(v)})`],
          ...(v.available !== v.free ? [["Available here", formatBytes(v.available)] as [string, string]] : []),
          ["Torrents", `${v.torrents}`],
          ...(v.torrents > 0
            ? ([
                ["Their size", formatBytes(v.torrentsSize)],
                ["On disk", formatBytes(v.torrentsHave)],
                ["Still to download", formatBytes(v.torrentsLeft)],
              ] as [string, string][])
            : []),
        ]
      : [];
  return (
    <span className="storage-detail">
      <span className="storage-mount">{v.mountPoint}</span>
      {(v.device !== null || v.fileSystem !== null) && (
        <span className="muted">{[v.device, v.fileSystem].filter((s) => s !== null).join(" · ")}</span>
      )}
      {problem && <span className={`storage-problem storage-${volumeTone(v)}`}>{problem}</span>}
      {rows.length > 0 && (
        <span className="storage-rows" role="table" aria-label={`Disk ${v.mountPoint}`}>
          {rows.map(([k, val]) => (
            <span key={k} className="storage-row" role="row">
              <span role="rowheader">{k}</span>
              <span role="cell">{val}</span>
            </span>
          ))}
        </span>
      )}
      {v.locations.length > 0 && (
        <span className="storage-locations">
          <span className="muted">{v.locations.length === 1 ? "Folder" : "Folders"} here</span>
          {v.locations.map((l) => (
            <span key={l} className="storage-path">
              {l}
            </span>
          ))}
        </span>
      )}
      <span className="muted storage-hint">Click to show {nextName}.</span>
    </span>
  );
}
