// Files being saved from the server to this computer: the app writes them, and <DesktopNotices>
// shows how far each one is, with a way to stop it.

import { t as tr } from "@lingui/core/macro";
import { useSyncExternalStore } from "react";

import { Channel, desktop, type SaveProgress } from "./bridge";
import { addNotice } from "./notices";

export interface Save extends SaveProgress {
  id: number;
  name: string;
}

let saves: readonly Save[] = [];
const listeners = new Set<() => void>();

function set(next: readonly Save[]): void {
  saves = next;
  for (const l of listeners) l();
}

/** Save what is at an API path where the user says. Resolves once it is saved or cancelled. */
export async function saveInApp(path: string, name: string): Promise<void> {
  // The app's windows share the numbers, and each has a page of its own.
  const id = crypto.getRandomValues(new Uint32Array(1))[0]!;
  const progress = new Channel<SaveProgress>();
  progress.onmessage = (p) => {
    set([...saves.filter((s) => s.id !== id), { id, name, ...p }]);
  };
  try {
    if (await desktop.saveContent(path, name, id, progress)) addNotice(tr`Saved ${name}`);
  } finally {
    progress.onmessage = () => {};
    set(saves.filter((s) => s.id !== id));
  }
}

export function useSaves(): readonly Save[] {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => saves,
    () => saves,
  );
}
