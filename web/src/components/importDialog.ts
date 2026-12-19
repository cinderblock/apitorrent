// Whether the import dialog is open, and on which job: any page can open it (the
// empty torrent list, Settings → Import, a new space on the Spaces page, the jobs tray), and
// one place renders it.

import { useSyncExternalStore } from "react";

import type { ClientKind } from "../api/generated/ClientKind";
import type { SpaceSettings } from "../api/generated/SpaceSettings";
import type { Place } from "./oneClick";

/** A job the dialog follows instead of starting at the first step. */
export interface JobRef {
  slug: string | null;
  id: number;
}

/**
 * A new space to import into, as far as the space editor had it: the wizard starts with
 * "a new space" chosen and these filled in, and fills the rest from what the other client holds.
 */
export interface NewSpaceSeed {
  name: string;
  slug: string;
  description: string;
  settings: SpaceSettings;
}

/** A found installation to start from, and the space chosen for it. */
export interface ImportPick {
  client: ClientKind;
  configDir: string;
  place: Place;
}

/** `null`: closed. */
type DialogState = { job: JobRef | null; newSpace: NewSpaceSeed | null; pick: ImportPick | null } | null;

let state: DialogState = null;
const listeners = new Set<() => void>();

function emit() {
  for (const l of listeners) l();
}

export function showImport(job: JobRef | null = null, newSpace: NewSpaceSeed | null = null, pick: ImportPick | null = null): void {
  state = { job, newSpace, pick };
  emit();
}

export function closeImport(): void {
  state = null;
  emit();
}

export function useImportDialog(): DialogState {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}
