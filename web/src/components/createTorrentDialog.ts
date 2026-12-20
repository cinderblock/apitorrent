// Whether the "Create a torrent" dialog is open, and on which job: the Add dialog and the jobs
// tray open it, and one place renders it (see Jobs.tsx).

import { useSyncExternalStore } from "react";

import type { JobRef } from "./importDialog";

/** `null`: closed. `job`: follow that one, instead of starting with the form. */
type DialogState = { job: JobRef | null } | null;

let state: DialogState = null;
const listeners = new Set<() => void>();

function set(next: DialogState) {
  state = next;
  for (const l of listeners) l();
}

export function showCreateTorrent(job: JobRef | null = null): void {
  set({ job });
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
