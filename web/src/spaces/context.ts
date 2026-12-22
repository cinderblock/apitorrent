// The page's space, loaded once: what the switcher shows and what the caller may do here.

import { useSyncExternalStore } from "react";

import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceRole } from "../api/generated/SpaceRole";
import type { SpaceView } from "../api/generated/SpaceView";
import { spacesApi } from "./api";

let current: SpaceContext | null = null;
let loading: Promise<void> | null = null;
let refreshing: Promise<void> | null = null;
const listeners = new Set<() => void>();

function notify() {
  for (const l of listeners) l();
}

/** Load (or reload) the context. Failures leave it empty: the UI then acts as before spaces. */
export function loadSpaceContext(): Promise<void> {
  loading ??= spacesApi
    .context()
    .then((c) => {
      current = c;
    })
    .catch(() => {
      current = null;
    })
    .finally(() => {
      loading = null;
      notify();
    });
  return loading;
}

/** Refresh the visible spaces (and their live stats) without touching the user's last-space record. */
export function refreshSpaces(): Promise<void> {
  if (current === null) return loadSpaceContext();
  refreshing ??= spacesApi
    .list()
    .then((spaces) => {
      if (current === null) return;
      const updatedCurrent = spaces.find((s) => s.id === current!.current.id) ?? current.current;
      current = { ...current, current: updatedCurrent, spaces };
      notify();
    })
    .catch(() => {
      // Keep the existing snapshot if the refresh fails.
    })
    .finally(() => {
      refreshing = null;
    });
  return refreshing;
}

/** Apply a freshly updated space view into the cached context immediately. */
export function applySpaceUpdate(updated: SpaceView): void {
  if (current === null) return;
  const spaces = current.spaces.map((s) => (s.id === updated.id ? updated : s));
  const updatedCurrent = current.current.id === updated.id ? updated : current.current;
  current = { ...current, current: updatedCurrent, spaces };
  notify();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  if (current === null && loading === null) void loadSpaceContext();
  return () => listeners.delete(l);
}

export function useSpaceContext(): SpaceContext | null {
  return useSyncExternalStore(subscribe, () => current, () => current);
}

const RANK: Record<SpaceRole, number> = { viewer: 0, user: 1, admin: 2 };

/** Whether a role is `at least` another. */
export function atLeast(role: SpaceRole, least: SpaceRole): boolean {
  return RANK[role] >= RANK[least];
}
