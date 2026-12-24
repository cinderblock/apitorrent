import { plural, t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useState, type ReactNode } from "react";

import { api } from "../api/client";
import type { StorageVolume } from "../api/generated/StorageVolume";
import { formatBytes } from "../format";
import { CopyableValue } from "./CopyableValue";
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

/** How long a click's highlight stays in the hover; `storage-flash` in storage.css fades within it. */
const FLASH_MS = 1_200;

/** A click's highlight: the disk clicked, and a count that restarts the fade on every click. */
type Flash = { mountPoint: string; press: number };

/**
 * One status bar segment per disk holding this space's folders or torrents: a usage meter
 * and, by the chosen mode, free space, percent used, free of total or torrents' size. A
 * click moves every segment to the next mode; hovering shows all the numbers, and a click
 * briefly highlights the ones the segment now shows.
 */
export function StorageStatus() {
  const [volumes, setVolumes] = useState<StorageVolume[] | null>(null);
  const [mode, setMode] = useState<StorageMode>(loadStorageMode);
  const [flash, setFlash] = useState<Flash | null>(null);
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
  // Dropped once it has faded, so opening the hover again doesn't replay it.
  useEffect(() => {
    if (!flash) return;
    const timer = setTimeout(() => setFlash(null), FLASH_MS);
    return () => clearTimeout(timer);
  }, [flash]);
  if (!volumes || volumes.length === 0) return null;
  const labels = volumeLabels(volumes);
  const next = nextMode(mode);
  const press = (mountPoint: string) => {
    setMode(next);
    saveStorageMode(next);
    setFlash((f) => ({ mountPoint, press: (f?.press ?? 0) + 1 }));
  };
  return (
    <>
      {volumes.map((v, i) => {
        const text = segmentText(v, mode);
        const tone = volumeTone(v);
        return (
          <Tip
            key={v.mountPoint}
            label={t`Disk ${{ disk: labels[i] ?? v.mountPoint }}: ${text}. Details; press to show ${{ next: STORAGE_MODE_NAMES[next] }}`}
            className="storage-tip"
            buttonClassName={`storage-seg storage-${tone}`}
            onPress={() => press(v.mountPoint)}
            trigger={
              <>
                <span className="storage-meter" aria-hidden="true">
                  <span style={{ width: `${usedFraction(v) * 100}%` }} />
                </span>
                <span className="storage-name" dir="ltr">{labels[i] ?? v.mountPoint}</span>
                <span>{text}</span>
              </>
            }
          >
            <VolumeDetail
              volume={v}
              nextName={STORAGE_MODE_NAMES[next]}
              flash={flash?.mountPoint === v.mountPoint ? { mode, press: flash.press } : undefined}
            />
          </Tip>
        );
      })}
    </>
  );
}

/**
 * Everything about one disk, for its hover. Spans only: the bubble sits in a span. `flash`
 * highlights the numbers that mode shows in the segment, anew for each `press`.
 */
export function VolumeDetail({
  volume: v,
  nextName,
  flash,
}: {
  volume: StorageVolume;
  nextName: string;
  flash?: { mode: StorageMode; press: number };
}) {
  const problem = volumeProblem(v);
  /** A number, highlighted when one of `modes` was just clicked to. */
  const num = (text: string, ...modes: StorageMode[]): ReactNode =>
    flash && modes.includes(flash.mode) ? (
      <span key={flash.press} className="storage-flash">
        {text}
      </span>
    ) : (
      text
    );
  // The segment's free space is what's available here, which has its own row when it differs.
  const ownAvailable = v.available !== v.free;
  const rows: [string, ReactNode][] =
    v.error === null
      ? [
          [t`Size`, num(formatBytes(v.total), "freeOfTotal")],
          [
            t`Used`,
            <>
              {formatBytes(v.total - v.free)} ({num(percentUsed(v), "used")})
            </>,
          ],
          [
            t`Free`,
            <>
              {ownAvailable ? formatBytes(v.free) : num(formatBytes(v.free), "free", "freeOfTotal")} ({percentFree(v)})
            </>,
          ],
          ...(ownAvailable
            ? [[t`Available here`, num(formatBytes(v.available), "free", "freeOfTotal")] as [string, ReactNode]]
            : []),
          // With no torrents there's no size row: their count stands in for it.
          [t`Torrents`, v.torrents > 0 ? `${v.torrents}` : num("0", "torrents")],
          ...(v.torrents > 0
            ? ([
                [t`Their size`, num(formatBytes(v.torrentsSize), "torrents")],
                [t`On disk`, formatBytes(v.torrentsHave)],
                [t`Still to download`, formatBytes(v.torrentsLeft)],
              ] as [string, ReactNode][])
            : []),
        ]
      : [];
  return (
    <span className="storage-detail">
      <CopyableValue value={v.mountPoint} what={t`folder path`} mono={false} openFolder className="storage-mount" />
      {(v.device !== null || v.fileSystem !== null) && (
        <span className="muted">{[v.device, v.fileSystem].filter((s) => s !== null).join(" · ")}</span>
      )}
      {problem && <span className={`storage-problem storage-${volumeTone(v)}`}>{problem}</span>}
      {rows.length > 0 && (
        <span className="storage-rows" role="table" aria-label={t`Disk ${{ mountPoint: v.mountPoint }}`}>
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
          <span className="muted">{plural({ folders: v.locations.length }, { one: "Folder here", other: "Folders here" })}</span>
          {v.locations.map((l) => (
            <CopyableValue key={l} value={l} what={t`folder path`} openFolder className="storage-path" />
          ))}
        </span>
      )}
      <span className="muted storage-hint"><Trans>Click to show {nextName}.</Trans></span>
    </span>
  );
}
