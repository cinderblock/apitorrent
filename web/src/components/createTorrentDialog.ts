// Whether the "Create a torrent" dialog is open, and on what: the Add dialog, the torrents'
// menu, and the jobs tray open it, and one place renders it (see Jobs.tsx).

import { useSyncExternalStore } from "react";

import type { JobRef } from "./importDialog";

/**
 * `null`: closed. `job`: follow that one, instead of starting with the form. `pack`: make a
 * pack of these torrents, rather than a torrent of something on the server's disks.
 */
type DialogState = { job: JobRef | null; pack: string[] | null } | null;

let state: DialogState = null;
const listeners = new Set<() => void>();

function set(next: DialogState) {
  state = next;
  for (const l of listeners) l();
}

export function showCreateTorrent(job: JobRef | null = null): void {
  set({ job, pack: null });
}

export function showMakePack(torrents: string[]): void {
  set({ job: null, pack: torrents });
}

export function closeCreateTorrent(): void {
  set(null);
}

export function useCreateTorrentDialog(): DialogState {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}
