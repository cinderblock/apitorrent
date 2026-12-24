import { t } from "@lingui/core/macro";
import { useEffect, useRef, useState, type MouseEvent, type ReactNode } from "react";

import { isDesktop } from "../desktop/bridge";
import { runPathAction, usePathAvailable } from "../desktop/PathActions";
import { IconCheck, IconCopy, IconFolder } from "./Icons";
import { copyText } from "./Toast";
import "./copyable.css";

const COPIED_MS = 1500;

/** True when `sel` already covers the entire text of `el`. */
export function isElementFullySelected(el: Node, sel: Selection | null): boolean {
  if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return false;
  const text = el.textContent ?? "";
  if (!text) return false;
  return sel.toString() === text && sel.containsNode(el, true);
}

/** Select the full text contents of `el`. */
export function selectElementContents(
  el: Node,
  sel: Selection | null = typeof window !== "undefined" ? window.getSelection() : null,
): boolean {
  if (!sel || typeof document === "undefined") return false;
  const range = document.createRange();
  range.selectNodeContents(el);
  sel.removeAllRanges();
  sel.addRange(range);
  return true;
}

export interface CopyableValueProps {
  /** Exact string to render, select as a complete unit on first click, and copy. */
  value: string;
  /** Short translated noun for the copy toast and the buttons' labels (e.g. t`IP address`). */
  what: string;
  /** Render the text in monospace (default: true). */
  mono?: boolean;
  /** Show an on-hover button to open this folder when accessible on this machine. */
  openFolder?: boolean;
  /** Show the on-hover copy button (default: true). */
  copyable?: boolean;
  /** Extra class on the outer wrapper. */
  className?: string;
  /** Extra class on the text element (e.g. "key"). */
  valueClassName?: string;
  /** Inside a <Trans>, the value's placeholder, so the sentence keeps it. What shows is `value`. */
  children?: ReactNode;
}

/**
 * Displays an atomic string (IP address, folder path, info-hash, pairing code, URL) as a
 * single unit:
 * - First click selects the entire string so Ctrl+C works without double-click breaking on
 *   dots, colons, slashes, or hyphens. Drag-selecting a substring still works.
 * - Hovering (or keyboard focus) reveals a compact copy button, and for folders accessible
 *   from this machine (desktop mode, local or mapped remote path), an open-folder button.
 *
 * Uses only phrasing elements (`<span>`, `<button>`) so it is valid inside tooltips (`Tip`),
 * paragraphs, `<dd>`, and table cells.
 */
export function CopyableValue({
  value,
  what,
  mono = true,
  openFolder = false,
  copyable = true,
  className,
  valueClassName,
}: CopyableValueProps) {
  const textRef = useRef<HTMLSpanElement>(null);
  const hadFullSelectionRef = useRef(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [copied, setCopied] = useState(false);

  const pathAvailable = usePathAvailable(openFolder ? value : null);
  const canOpenFolder = openFolder && isDesktop() && pathAvailable === null;

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) clearTimeout(timerRef.current);
    };
  }, []);

  const onMouseDown = () => {
    const el = textRef.current;
    if (!el || typeof window === "undefined") {
      hadFullSelectionRef.current = false;
      return;
    }
    hadFullSelectionRef.current = isElementFullySelected(el, window.getSelection());
  };

  const onTextClick = (e: MouseEvent<HTMLSpanElement>) => {
    // Inside a <label>, the click would go on to focus its control and drop the selection.
    e.preventDefault();
    if (e.detail > 1) return;
    const el = textRef.current;
    if (!el || typeof window === "undefined") return;
    const sel = window.getSelection();
    if (sel && !sel.isCollapsed) return;
    if (hadFullSelectionRef.current) return;
    selectElementContents(el, sel);
  };

  const onCopyClick = (e: MouseEvent<HTMLButtonElement>) => {
    e.preventDefault();
    e.stopPropagation();
    void copyText(value, what).then((ok) => {
      if (!ok) return;
      setCopied(true);
      if (timerRef.current !== null) clearTimeout(timerRef.current);
      timerRef.current = setTimeout(() => {
        timerRef.current = null;
        setCopied(false);
      }, COPIED_MS);
    });
  };

  const onOpenFolderClick = (e: MouseEvent<HTMLButtonElement>) => {
    e.preventDefault();
    e.stopPropagation();
    runPathAction("openFolder", value);
  };

  const hasActions = copyable || canOpenFolder;
  const wrapClass = ["copyable", copied ? "copyable-copied" : "", className ?? ""].filter(Boolean).join(" ");
  const textClass = ["copyable-text", mono ? "copyable-mono" : "", valueClassName ?? ""].filter(Boolean).join(" ");

  return (
    <span className={wrapClass}>
      <span ref={textRef} dir="ltr" className={textClass} onMouseDown={onMouseDown} onClick={onTextClick}>
        {value}
      </span>
      {hasActions && (
        <span className="copyable-actions">
          {copyable && (
            <button
              type="button"
              className={copied ? "copyable-btn copyable-btn-copied" : "copyable-btn"}
              aria-label={copied ? t`Copied ${what}` : t`Copy ${what}`}
              onClick={onCopyClick}
            >
              {copied ? <IconCheck size={12} /> : <IconCopy size={12} />}
            </button>
          )}
          {canOpenFolder && (
            <button
              type="button"
              className="copyable-btn"
              aria-label={t`Open folder`}
              onClick={onOpenFolderClick}
            >
              <IconFolder size={12} />
            </button>
          )}
        </span>
      )}
    </span>
  );
}
