// A minimal client-side router: the path, and a way to change it. The daemon serves
// index.html for unknown paths, so these survive a reload.

import { useSyncExternalStore, type MouseEvent } from "react";

import { slugOf, spaceHome, stripPrefix, withPrefix } from "./spaces/prefix";

const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  window.addEventListener("popstate", listener);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("popstate", listener);
  };
}

/** Go to an app path (`/rules`), staying in the current space (`/s/<slug>/rules`). */
export function navigate(path: string, { replace = false }: { replace?: boolean } = {}): void {
  const target = withPrefix(location.pathname, path);
  if (replace) history.replaceState(null, "", target);
  else history.pushState(null, "", target);
  for (const l of listeners) l();
}

/**
 * Go to an app path in the space `slug` (`null`: the page's own). Another space is another
 * page: everything loaded so far belongs to this one.
 */
export function navigateIn(slug: string | null, path: string): void {
  if (slug === null || slug === slugOf(location.pathname)) navigate(path);
  else location.assign(spaceHome(slug) + path.replace(/^\//, ""));
}

/** A link inside the app: a real href (so it can open in a new tab), routed in place on a plain click. */
export function onAppLink(e: MouseEvent, go: () => void): void {
  if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  go();
}

/** The app path, without the space prefix. */
export function usePath(): string {
  return useSyncExternalStore(subscribe, () => stripPrefix(location.pathname));
}
