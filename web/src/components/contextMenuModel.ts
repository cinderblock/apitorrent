import type { ReactNode } from "react";

import { isRtl } from "../i18n/direction";

export interface ContextMenuHeader {
  title: string;
  subtitle?: string;
}

export interface ContextMenuAction {
  kind: "action";
  id: string;
  label: string;
  icon?: ReactNode;
  shortcut?: string;
  /** Subtle secondary note on the right (e.g. "Deluge first" or count). */
  hint?: string;
  checked?: boolean;
  danger?: boolean;
  disabled?: boolean;
  title?: string;
  onSelect: () => void;
}

export interface ContextMenuSubmenu {
  kind: "submenu";
  id: string;
  label: string;
  icon?: ReactNode;
  /** Subtle current-value hint shown beside the submenu chevron. */
  hint?: string;
  disabled?: boolean;
  items: ContextMenuEntry[];
}

export interface ContextMenuSeparator {
  kind: "separator";
  id?: string;
}

export interface ContextMenuSectionLabel {
  kind: "label";
  id?: string;
  text: string;
}

export type ContextMenuEntry =
  | ContextMenuAction
  | ContextMenuSubmenu
  | ContextMenuSeparator
  | ContextMenuSectionLabel;

export interface Point {
  x: number;
  y: number;
}

export interface Size {
  width: number;
  height: number;
}

export interface Rect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/** Remove empty submenus, consecutive separators, and leading/trailing separators. */
export function cleanEntries(entries: readonly ContextMenuEntry[]): ContextMenuEntry[] {
  const out: ContextMenuEntry[] = [];
  for (const raw of entries) {
    if (raw.kind === "submenu") {
      const cleaned = cleanEntries(raw.items);
      if (cleaned.length === 0) continue;
      out.push({ ...raw, items: cleaned });
      continue;
    }
    if (raw.kind === "separator") {
      if (out.length === 0 || out[out.length - 1]!.kind === "separator") continue;
      out.push(raw);
      continue;
    }
    out.push(raw);
  }
  while (out.length > 0 && out[out.length - 1]!.kind === "separator") {
    out.pop();
  }
  return out;
}

export function isInteractive(entry: ContextMenuEntry): entry is ContextMenuAction | ContextMenuSubmenu {
  return (entry.kind === "action" || entry.kind === "submenu") && !entry.disabled;
}

/** Find the next interactive entry index moving by `delta` (+1 or -1), wrapping around. */
export function nextEnabledIndex(entries: readonly ContextMenuEntry[], current: number, delta: 1 | -1): number {
  const n = entries.length;
  if (n === 0) return -1;
  let i = current < 0 ? (delta > 0 ? 0 : n - 1) : (current + delta + n) % n;
  for (let steps = 0; steps < n; steps++) {
    if (isInteractive(entries[i]!)) return i;
    i = (i + delta + n) % n;
  }
  return -1;
}

export function firstEnabledIndex(entries: readonly ContextMenuEntry[]): number {
  return entries.findIndex(isInteractive);
}

export function lastEnabledIndex(entries: readonly ContextMenuEntry[]): number {
  for (let i = entries.length - 1; i >= 0; i--) {
    if (isInteractive(entries[i]!)) return i;
  }
  return -1;
}

/**
 * Place a context menu near `anchor` without overflowing `viewport`.
 * Opens towards the end of the line and down, flips when it would extend past that edge, then clamps
 * to `margin`.
 */
export function clampMenuPosition(anchor: Point, menu: Size, viewport: Size, margin = 8): Point {
  const maxX = Math.max(margin, viewport.width - menu.width - margin);
  const maxY = Math.max(margin, viewport.height - menu.height - margin);
  const fitsRight = anchor.x + menu.width + margin <= viewport.width;
  const fitsLeft = anchor.x - menu.width - margin >= 0;
  const rawX = (isRtl() ? !fitsLeft : fitsRight) ? anchor.x : anchor.x - menu.width;
  const rawY = anchor.y + menu.height + margin > viewport.height ? anchor.y - menu.height : anchor.y;
  return {
    x: Math.round(Math.min(maxX, Math.max(margin, rawX))),
    y: Math.round(Math.min(maxY, Math.max(margin, rawY))),
  };
}

/**
 * Place a submenu beside `itemRect`: to its right by default (its left from right to left),
 * flipping if there isn't room there, and clamping vertically within `viewport`.
 */
export function submenuPosition(itemRect: Rect, submenu: Size, viewport: Size, margin = 8): Point {
  const overlap = 2;
  const rightX = itemRect.right - overlap;
  const leftX = itemRect.left - submenu.width + overlap;
  let x = rightX;
  if (isRtl()) {
    x = leftX >= margin ? leftX : Math.min(rightX, Math.max(margin, viewport.width - submenu.width - margin));
  } else if (rightX + submenu.width + margin > viewport.width) {
    x = leftX >= margin ? leftX : Math.max(margin, viewport.width - submenu.width - margin);
  }
  const maxY = Math.max(margin, viewport.height - submenu.height - margin);
  const y = Math.min(maxY, Math.max(margin, itemRect.top - 5));
  return { x: Math.round(x), y: Math.round(y) };
}

/**
 * Whether the browser/WebView2 native context menu should be allowed at `target`.
 * Keeps native Cut/Copy/Paste in text inputs, link menus on `<a href>`, Copy when text
 * is selected, and Shift+Right-Click as a power-user escape hatch.
 */
export function shouldAllowNativeContextMenu(
  target: EventTarget | null,
  shiftKey: boolean,
  selectedText = "",
): boolean {
  if (shiftKey) return true;
  if (selectedText.trim().length > 0) return true;
  if (!target || typeof (target as Element).closest !== "function") return false;
  const el = target as Element;
  if (el.closest('input, textarea, select, [contenteditable="true"], [contenteditable=""], a[href]')) {
    return true;
  }
  return false;
}
