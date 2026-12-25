import { t as tr } from "@lingui/core/macro";
import { useSyncExternalStore } from "react";

import { said } from "../i18n/said";
import { IconX } from "./Icons";
import "./toast.css";

export type ToastTone = "info" | "ok" | "err";

export interface ToastItem {
  id: number;
  text: string;
  tone: ToastTone;
}

const DEFAULT_MS = 2800;
const ERROR_MS = 5000;
const MAX_TOASTS = 4;

let nextId = 1;
let items: ToastItem[] = [];
const timers = new Map<number, ReturnType<typeof setTimeout>>();
const listeners = new Set<() => void>();

function emit() {
  for (const l of listeners) l();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getSnapshot(): ToastItem[] {
  return items;
}

export function dismissToast(id: number): void {
  const timer = timers.get(id);
  if (timer !== undefined) {
    clearTimeout(timer);
    timers.delete(id);
  }
  const next = items.filter((t) => t.id !== id);
  if (next.length !== items.length) {
    items = next;
    emit();
  }
}

export function clearToasts(): void {
  for (const timer of timers.values()) clearTimeout(timer);
  timers.clear();
  if (items.length > 0) {
    items = [];
    emit();
  }
}

export function showToast(text: string, tone: ToastTone = "info", durationMs?: number): number {
  const id = nextId++;
  items = [...items.slice(-(MAX_TOASTS - 1)), { id, text, tone }];
  emit();
  const ms = durationMs ?? (tone === "err" ? ERROR_MS : DEFAULT_MS);
  if (ms > 0) {
    timers.set(
      id,
      setTimeout(() => dismissToast(id), ms),
    );
  }
  return id;
}

/** Copy text to the clipboard and show a short toast confirming it. */
export async function copyText(text: string, what?: string): Promise<boolean> {
  try {
    if (!navigator.clipboard?.writeText) {
      throw new Error("Clipboard unavailable");
    }
    await navigator.clipboard.writeText(text);
    showToast(what ? tr`Copied ${what}` : tr`Copied`, "ok");
    return true;
  } catch {
    showToast(what ? tr`Couldn't copy ${what}` : tr`Couldn't copy`, "err");
    return false;
  }
}

export function ToastHost() {
  const toasts = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  if (toasts.length === 0) return null;
  return (
    <div className="toast-host" role="status" aria-live="polite" aria-atomic="false">
      {toasts.map((t) => (
        <div key={t.id} className={`toast toast-${t.tone}`}>
          <span className="toast-dot" aria-hidden="true" />
          <span className="toast-text">{said(t.text)}</span>
          <button type="button" className="toast-close" aria-label={tr`Dismiss notification`} onClick={() => dismissToast(t.id)}>
            <IconX size={13} />
          </button>
        </div>
      ))}
    </div>
  );
}
