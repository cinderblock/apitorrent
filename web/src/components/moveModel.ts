// What moving torrents here from another machine shows: where each torrent is now, how many are
// where, and whether they fit. Apart from the components that show it, so it can be tested.

import { plural, t } from "@lingui/core/macro";

import type { ClientInstall } from "../api/generated/ClientInstall";
import type { ImportPreviewTorrent } from "../api/generated/ImportPreviewTorrent";
import type { Move } from "../api/generated/Move";
import type { MoveTorrent } from "../api/generated/MoveTorrent";
import type { RemoteMachine } from "../api/generated/RemoteMachine";
import type { StorageVolume } from "../api/generated/StorageVolume";

export interface MoveCounts {
  /** Here, and it ran there: it runs here. */
  running: number;
  /** Here, and stopped as it was there. */
  stopped: number;
  /** Stopped there, and not started here yet. */
  switching: number;
  /** Still there, as it was. */
  waiting: number;
  /** Not moved: still there. */
  failed: number;
}

export function moveCounts(torrents: readonly MoveTorrent[]): MoveCounts {
  const n: MoveCounts = { running: 0, stopped: 0, switching: 0, waiting: 0, failed: 0 };
  for (const x of torrents) {
    if (x.state === "here") n[x.ran === true ? "running" : "stopped"]++;
    else n[x.state]++;
  }
  return n;
}

/** How many are where: "12 moved, running here", "87 still on old-box". */
export function countLines(m: Move): string[] {
  const n = moveCounts(m.torrents);
  const { host } = m.machine;
  return [
    n.running > 0 && plural({ torrents: n.running }, { one: "# moved, and runs here", other: "# moved, and run here" }),
    n.stopped > 0 && plural({ torrents: n.stopped }, { one: "# moved, stopped as it was there", other: "# moved, stopped as they were there" }),
    n.switching > 0 && plural({ torrents: n.switching }, { one: "# switching", other: "# switching" }),
    n.waiting > 0 && plural({ torrents: n.waiting }, { one: `# still on ${host}`, other: `# still on ${host}` }),
    n.failed > 0 && plural({ torrents: n.failed }, { one: "# couldn't be moved", other: "# couldn't be moved" }),
  ].filter((l) => l !== false);
}

/** What a stopped move leaves: nothing is lost, and where each torrent is. */
export function leftText(m: Move): string {
  const n = moveCounts(m.torrents);
  const here = n.running + n.stopped;
  const there = m.torrents.length - here;
  const { host } = m.machine;
  const stay = plural({ torrents: here }, { one: "# torrent is here.", other: "# torrents are here." });
  return `${stay} ${plural({ torrents: there }, { one: `# is still on ${host}.`, other: `# are still on ${host}.` })}`;
}

/** Whether it has something to do, without trying failed ones again. */
export function hasMore(m: Move): boolean {
  return m.torrents.some((x) => x.state === "waiting" || x.state === "switching");
}

/** Whether the move has to do with this client, and isn't done. */
export function isMoving(m: Move, c: ClientInstall, there: RemoteMachine): boolean {
  return (m.job !== null || hasMore(m)) && m.client === c.client && m.configDir === c.configDir && machineName(m.machine) === machineName(there);
}

/** Bytes to copy at most: what the client has of each torrent. */
export function bytesToCopy(torrents: readonly ImportPreviewTorrent[]): number {
  return torrents.reduce((n, x) => n + Math.ceil(x.size * (x.progress ?? 1)), 0);
}

const slashes = (p: string) => p.replace(/\\/g, "/");

/** The disk a folder is on, of those the server told about: the deepest mount above it. */
export function volumeOf(folder: string, volumes: readonly StorageVolume[]): StorageVolume | null {
  const path = `${slashes(folder).replace(/\/+$/, "")}/`;
  let best: StorageVolume | null = null;
  for (const v of volumes) {
    const mount = `${slashes(v.mountPoint).replace(/\/+$/, "")}/`;
    if (v.error === null && path.startsWith(mount) && (best === null || v.mountPoint.length > best.mountPoint.length)) best = v;
  }
  return best;
}

/** `me@old-box`, `me@old-box:2222`: how a machine is shown. */
export function machineName(m: RemoteMachine): string {
  return `${m.username}@${m.host}${m.port === 22 ? "" : `:${m.port}`}`;
}

/** Where a torrent of a move is, in a few words. `now`: it is the one being worked on. */
export function whereIs(x: MoveTorrent, host: string, now: boolean): string {
  switch (x.state) {
    case "here":
      return x.ran === true ? t`Here, running` : t`Here, stopped as it was there`;
    case "switching":
      return now ? t`Switching: stopped on ${host}, starting here` : t`Stopped on ${host}, not started here yet`;
    case "waiting":
      return now ? t`Being copied; unchanged on ${host} until that is done` : t`On ${host}, as it was`;
    case "failed":
      return x.stoppedThere ? t`Not moved, and stopped on ${host}` : t`Not moved: still on ${host}, as it was`;
  }
}
