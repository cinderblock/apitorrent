// Files being saved from the server to this computer. The app has the list and works through it
// (save_queue.rs): a page only shows it, so changing spaces, which loads another page, doesn't
// disturb it. <SavesStatus> in the status bar is where it is shown.

import { t as tr } from "@lingui/core/macro";
import { useSyncExternalStore } from "react";

import { showToast } from "../components/Toast";
import { desktop, isDesktop, type Save, type SavesView } from "./bridge";

let view: SavesView = { rev: -1, atOnce: null, temporaryNames: false, saves: [] };
const listeners = new Set<() => void>();

/** What became of saves since the page last heard: those that are done now, and that failed. */
export function changesIn(before: SavesView, now: SavesView): { done: Save[]; failed: Save[] } {
  const was = new Map(before.saves.map((s) => [s.id, s.state]));
  // The first list a page gets isn't news.
  const news = (state: Save["state"]) => (before.rev < 0 ? [] : now.saves.filter((s) => s.state === state && was.get(s.id) !== state));
  return { done: news("done"), failed: news("failed") };
}

function apply(next: SavesView): void {
  // The answer to the page's question can come after a newer event.
  if (next.rev <= view.rev) return;
  const { done, failed } = changesIn(view, next);
  view = next;
  for (const l of listeners) l();
  if (listeners.size === 0) return;
  for (const { name } of done) showToast(tr`Saved ${name}`, "ok");
  for (const { name } of failed) showToast(tr`Couldn't save ${name}`, "err");
}

let started = false;

function start(): void {
  if (started || !isDesktop()) return;
  started = true;
  const failed = (e: unknown) => console.error("[apitorrent] the list of downloads:", e);
  // Listen first, so that nothing falls in between.
  desktop.onSaves(apply).then(() => desktop.saves().then(apply)).catch(failed);
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  start();
  return () => listeners.delete(listener);
}

export function useSaves(): SavesView {
  return useSyncExternalStore(
    subscribe,
    () => view,
    () => view,
  );
}

/** Ask where to save what is at an API path, and put it in the app's list. */
export async function saveInApp(path: string, name: string): Promise<void> {
  // The app's windows share the numbers, and each has a page of its own.
  const id = crypto.getRandomValues(new Uint32Array(1))[0]!;
  const added = await desktop.saveContent(path, name, id);
  // A torrent's own window has no status bar.
  if (added && listeners.size === 0) showToast(tr`Saving ${name} to this computer. Check progress in the main window.`);
}
