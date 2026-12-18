// Whether the Deluge import dialog is open, and on which job: any page can open it (the
// empty torrent list, Settings → Deluge, a new space on the Spaces page, the jobs tray), and
// one place renders it.

import { useSyncExternalStore } from "react";

import type { SpaceSettings } from "../api/generated/SpaceSettings";

/** A job the dialog follows instead of starting at the first step. */
export interface JobRef {
  slug: string | null;
  id: number;
}

/**
 * A new space to import into, as far as the space editor had it: the wizard starts with
 * "a new space" chosen and these filled in, and fills the rest from what Deluge holds.
 */
export interface NewSpaceSeed {
  name: string;
  slug: string;
  description: string;
  settings: SpaceSettings;
}

/** `null`: closed. */
type DialogState = { job: JobRef | null; newSpace: NewSpaceSeed | null } | null;

let state: DialogState = null;
const listeners = new Set<() => void>();

function emit() {
  for (const l of listeners) l();
}

export function showDelugeImport(job: JobRef | null = null, newSpace: NewSpaceSeed | null = null): void {
  state = { job, newSpace };
  emit();
}

export function closeDelugeImport(): void {
  state = null;
  emit();
}

export function useDelugeImportDialog(): DialogState {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}
