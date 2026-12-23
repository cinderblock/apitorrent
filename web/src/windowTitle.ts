// Keeps the OS window title (desktop) and browser tab title in sync with the connected
// server, active space (when there are several), and current page.

import { t } from "@lingui/core/macro";
import { useEffect, useSyncExternalStore } from "react";

import { desktop, isDesktop, type ProfileView } from "./desktop/bridge";
import { useSpaceContext } from "./spaces/context";

export interface DesktopTarget {
  id: string;
  name: string;
  detail: string | null;
  local: boolean;
}

let cached: DesktopTarget | null = null;
let loading = false;
const listeners = new Set<() => void>();

function publish(next: DesktopTarget | null): void {
  cached = next;
  for (const l of listeners) l();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

function detailOf(profile: ProfileView): string | null {
  if (profile.mode === "local") return t`Local`;
  try {
    return new URL(profile.baseUrl).host;
  } catch {
    return profile.baseUrl;
  }
}

/** Refresh the active desktop profile info (name + host) from the Tauri backend. */
export function refreshDesktopTarget(): void {
  if (!isDesktop()) return;
  void desktop.state().then(
    (s) => {
      const active = s.profiles.find((p) => p.id === s.connection?.profileId);
      publish(active ? { id: active.id, name: active.name, detail: detailOf(active), local: active.mode === "local" } : null);
    },
    () => {},
  );
}

/** The active desktop connection's display name and host, or null in a browser. */
export function useDesktopTarget(): DesktopTarget | null {
  useEffect(() => {
    if (!isDesktop() || loading) return;
    loading = true;
    refreshDesktopTarget();
  }, []);
  return useSyncExternalStore(subscribe, () => cached);
}

/** Build the window / tab title from connection, space and optional page name. */
export function formatWindowTitle(opts: { server?: string | null; space?: string | null; page?: string | null }): string {
  const parts: string[] = [];
  if (opts.page) parts.push(opts.page);
  const where = [opts.server, opts.space].filter(Boolean).join(" · ");
  if (where) parts.push(where);
  parts.push("apitorrent");
  return parts.join(" — ");
}

/** Keep `document.title` and (on desktop) the native window title updated. */
export function useWindowTitle(page?: string): void {
  const target = useDesktopTarget();
  const spaceCtx = useSpaceContext();
  const space = spaceCtx && spaceCtx.spaces.length > 1 ? spaceCtx.current.name : null;
  const server = isDesktop() ? target?.name ?? null : typeof location !== "undefined" ? location.host || null : null;
  const title = formatWindowTitle({ server, space, page });

  useEffect(() => {
    document.title = title;
    if (isDesktop()) {
      void desktop.setTitle(title).catch(() => {});
    }
  }, [title]);
}
