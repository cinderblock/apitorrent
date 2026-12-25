import { useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";

import { isRtl } from "../i18n/direction";
import {
  clampMenuPosition,
  cleanEntries,
  firstEnabledIndex,
  isInteractive,
  lastEnabledIndex,
  nextEnabledIndex,
  submenuPosition,
  type ContextMenuEntry,
  type ContextMenuHeader,
  type Point,
  type Rect,
} from "./contextMenuModel";
import { IconCheck, IconChevronRight } from "./Icons";
import "./contextMenu.css";

export interface ContextMenuProps {
  /** Screen coordinates where the menu should open. */
  anchor: Point;
  /** Accessible label for the menu. */
  ariaLabel: string;
  /** Optional contextual header shown at the top of the menu. */
  header?: ContextMenuHeader;
  entries: readonly ContextMenuEntry[];
  onClose: () => void;
}

interface SubmenuPanelProps {
  parentRect: Rect;
  ariaLabel: string;
  entries: readonly ContextMenuEntry[];
  onCloseAll: () => void;
  onCloseSub: () => void;
  focusFirst?: boolean;
}

function SubmenuPanel({ parentRect, ariaLabel, entries, onCloseAll, onCloseSub, focusFirst = false }: SubmenuPanelProps) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<Point>(() => ({ x: parentRect.right - 2, y: parentRect.top - 5 }));
  const [active, setActive] = useState<number>(() => (focusFirst ? firstEnabledIndex(entries) : -1));

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    setPos(
      submenuPosition(
        parentRect,
        { width: rect.width, height: rect.height },
        { width: window.innerWidth, height: window.innerHeight },
      ),
    );
  }, [parentRect, entries]);

  useEffect(() => {
    if (focusFirst) ref.current?.focus();
  }, [focusFirst]);

  function onKeyDown(e: ReactKeyboardEvent<HTMLDivElement>) {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      e.stopPropagation();
      setActive((i) => nextEnabledIndex(entries, i, 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      e.stopPropagation();
      setActive((i) => nextEnabledIndex(entries, i, -1));
    } else if (e.key === "Home") {
      e.preventDefault();
      e.stopPropagation();
      setActive(firstEnabledIndex(entries));
    } else if (e.key === "End") {
      e.preventDefault();
      e.stopPropagation();
      setActive(lastEnabledIndex(entries));
    } else if (isRtl() ? e.key === "ArrowRight" : e.key === "ArrowLeft") {
      e.preventDefault();
      e.stopPropagation();
      onCloseSub();
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onCloseAll();
    } else if (e.key === "Enter" || e.key === " ") {
      const entry = active >= 0 ? entries[active] : undefined;
      if (entry && entry.kind === "action" && !entry.disabled) {
        e.preventDefault();
        e.stopPropagation();
        onCloseAll();
        entry.onSelect();
      }
    }
  }

  return (
    <div
      ref={ref}
      className="ctx-menu ctx-menu-sub"
      role="menu"
      aria-label={ariaLabel}
      tabIndex={-1}
      style={{ left: pos.x, top: pos.y }}
      onKeyDown={onKeyDown}
      onContextMenu={(e) => e.preventDefault()}
    >
      {entries.map((entry, idx) => {
        if (entry.kind === "separator") {
          return <div key={entry.id ?? `sep-${idx}`} className="ctx-sep" role="separator" />;
        }
        if (entry.kind === "label") {
          return (
            <div key={entry.id ?? `lbl-${idx}`} className="ctx-section-label">
              {entry.text}
            </div>
          );
        }
        if (entry.kind === "submenu") return null;
        return (
          <button
            key={entry.id}
            type="button"
            role={entry.checked !== undefined ? "menuitemcheckbox" : "menuitem"}
            aria-checked={entry.checked}
            disabled={entry.disabled}
            title={entry.title}
            className={[
              "ctx-item",
              active === idx ? "ctx-item-active" : "",
              entry.danger ? "ctx-item-danger" : "",
              entry.checked ? "ctx-item-checked" : "",
            ]
              .filter(Boolean)
              .join(" ")}
            onMouseEnter={() => setActive(entry.disabled ? -1 : idx)}
            onClick={() => {
              if (entry.disabled) return;
              onCloseAll();
              entry.onSelect();
            }}
          >
            <span className="ctx-icon" aria-hidden="true">
              {entry.checked ? <IconCheck size={14} /> : entry.icon ?? null}
            </span>
            <span className="ctx-label" dir="auto">{entry.label}</span>
            {entry.hint && <span className="ctx-hint">{entry.hint}</span>}
            {entry.shortcut && <kbd className="ctx-shortcut">{entry.shortcut}</kbd>}
          </button>
        );
      })}
    </div>
  );
}

/** Static/presentational menu panel (also usable in SSR tests without a portal). */
export function ContextMenuPanel({ anchor, ariaLabel, header, entries, onClose }: ContextMenuProps) {
  const cleaned = useMemo(() => cleanEntries(entries), [entries]);
  const rootRef = useRef<HTMLDivElement>(null);
  const itemRefs = useRef<Map<number, HTMLButtonElement>>(new Map());
  const [pos, setPos] = useState<Point>(anchor);
  const [active, setActive] = useState<number>(-1);
  const [openSub, setOpenSub] = useState<{ index: number; rect: Rect; keyboard: boolean } | null>(null);
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useLayoutEffect(() => {
    const el = rootRef.current;
    if (!el || typeof window === "undefined") return;
    const rect = el.getBoundingClientRect();
    setPos(
      clampMenuPosition(
        anchor,
        { width: rect.width, height: rect.height },
        { width: window.innerWidth, height: window.innerHeight },
      ),
    );
  }, [anchor, cleaned]);

  useEffect(() => {
    rootRef.current?.focus();
    const clearHover = () => {
      if (hoverTimer.current !== null) {
        clearTimeout(hoverTimer.current);
        hoverTimer.current = null;
      }
    };
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Element | null;
      if (target?.closest(".ctx-menu")) return;
      onClose();
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    const onDismiss = () => onClose();
    const onWheel = (e: WheelEvent) => {
      const target = e.target as Element | null;
      if (!target?.closest(".ctx-menu")) onClose();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", onDismiss);
    window.addEventListener("blur", onDismiss);
    window.addEventListener("wheel", onWheel, { passive: true });
    return () => {
      clearHover();
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", onDismiss);
      window.removeEventListener("blur", onDismiss);
      window.removeEventListener("wheel", onWheel);
    };
  }, [onClose]);

  function openSubmenuAt(idx: number, keyboard: boolean) {
    const btn = itemRefs.current.get(idx);
    if (!btn) return;
    const r = btn.getBoundingClientRect();
    setOpenSub({
      index: idx,
      rect: { left: r.left, top: r.top, right: r.right, bottom: r.bottom },
      keyboard,
    });
  }

  function scheduleSubmenu(idx: number | null) {
    if (hoverTimer.current !== null) {
      clearTimeout(hoverTimer.current);
      hoverTimer.current = null;
    }
    if (idx === null) {
      hoverTimer.current = setTimeout(() => setOpenSub(null), 120);
    } else {
      hoverTimer.current = setTimeout(() => openSubmenuAt(idx, false), 60);
    }
  }

  function onKeyDown(e: ReactKeyboardEvent<HTMLDivElement>) {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      e.stopPropagation();
      setOpenSub(null);
      setActive((i) => nextEnabledIndex(cleaned, i, 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      e.stopPropagation();
      setOpenSub(null);
      setActive((i) => nextEnabledIndex(cleaned, i, -1));
    } else if (e.key === "Home") {
      e.preventDefault();
      e.stopPropagation();
      setOpenSub(null);
      setActive(firstEnabledIndex(cleaned));
    } else if (e.key === "End") {
      e.preventDefault();
      e.stopPropagation();
      setOpenSub(null);
      setActive(lastEnabledIndex(cleaned));
    } else if (isRtl() ? e.key === "ArrowLeft" : e.key === "ArrowRight") {
      const entry = active >= 0 ? cleaned[active] : undefined;
      if (entry && entry.kind === "submenu" && !entry.disabled) {
        e.preventDefault();
        e.stopPropagation();
        openSubmenuAt(active, true);
      }
    } else if (e.key === "Enter" || e.key === " ") {
      const entry = active >= 0 ? cleaned[active] : undefined;
      if (!entry || !isInteractive(entry)) return;
      e.preventDefault();
      e.stopPropagation();
      if (entry.kind === "submenu") {
        openSubmenuAt(active, true);
      } else {
        onClose();
        entry.onSelect();
      }
    }
  }

  if (cleaned.length === 0) return null;

  const activeSubEntry = openSub !== null ? cleaned[openSub.index] : undefined;

  return (
    <>
      <div
        ref={rootRef}
        className="ctx-menu"
        role="menu"
        aria-label={ariaLabel}
        tabIndex={-1}
        style={{ left: pos.x, top: pos.y }}
        onKeyDown={onKeyDown}
        onContextMenu={(e) => e.preventDefault()}
      >
        {header && (
          <div className="ctx-header">
            <div className="ctx-header-title" dir="auto" title={header.title}>
              {header.title}
            </div>
            {header.subtitle && (
              <div className="ctx-header-sub" title={header.subtitle}>
                {header.subtitle}
              </div>
            )}
          </div>
        )}
        {cleaned.map((entry, idx) => {
          if (entry.kind === "separator") {
            return <div key={entry.id ?? `sep-${idx}`} className="ctx-sep" role="separator" />;
          }
          if (entry.kind === "label") {
            return (
              <div key={entry.id ?? `lbl-${idx}`} className="ctx-section-label">
                {entry.text}
              </div>
            );
          }
          if (entry.kind === "submenu") {
            const isOpen = openSub?.index === idx;
            return (
              <button
                key={entry.id}
                ref={(el) => {
                  if (el) itemRefs.current.set(idx, el);
                  else itemRefs.current.delete(idx);
                }}
                type="button"
                role="menuitem"
                aria-haspopup="menu"
                aria-expanded={isOpen}
                disabled={entry.disabled}
                className={["ctx-item", active === idx || isOpen ? "ctx-item-active" : ""].filter(Boolean).join(" ")}
                onMouseEnter={() => {
                  setActive(entry.disabled ? -1 : idx);
                  if (!entry.disabled) scheduleSubmenu(idx);
                }}
                onClick={() => {
                  if (!entry.disabled) openSubmenuAt(idx, true);
                }}
              >
                <span className="ctx-icon" aria-hidden="true">
                  {entry.icon ?? null}
                </span>
                <span className="ctx-label" dir="auto">{entry.label}</span>
                {entry.hint && <span className="ctx-hint">{entry.hint}</span>}
                <span className="ctx-chevron" aria-hidden="true">
                  <IconChevronRight size={13} />
                </span>
              </button>
            );
          }
          return (
            <button
              key={entry.id}
              type="button"
              role={entry.checked !== undefined ? "menuitemcheckbox" : "menuitem"}
              aria-checked={entry.checked}
              disabled={entry.disabled}
              title={entry.title}
              className={[
                "ctx-item",
                active === idx ? "ctx-item-active" : "",
                entry.danger ? "ctx-item-danger" : "",
                entry.checked ? "ctx-item-checked" : "",
              ]
                .filter(Boolean)
                .join(" ")}
              onMouseEnter={() => {
                setActive(entry.disabled ? -1 : idx);
                scheduleSubmenu(null);
              }}
              onClick={() => {
                if (entry.disabled) return;
                onClose();
                entry.onSelect();
              }}
            >
              <span className="ctx-icon" aria-hidden="true">
                {entry.checked ? <IconCheck size={14} /> : entry.icon ?? null}
              </span>
              <span className="ctx-label" dir="auto">{entry.label}</span>
              {entry.hint && <span className="ctx-hint">{entry.hint}</span>}
              {entry.shortcut && <kbd className="ctx-shortcut">{entry.shortcut}</kbd>}
            </button>
          );
        })}
      </div>
      {openSub && activeSubEntry?.kind === "submenu" && (
        <div
          onMouseEnter={() => {
            if (hoverTimer.current !== null) {
              clearTimeout(hoverTimer.current);
              hoverTimer.current = null;
            }
          }}
        >
          <SubmenuPanel
            parentRect={openSub.rect}
            ariaLabel={activeSubEntry.label}
            entries={activeSubEntry.items}
            onCloseAll={onClose}
            onCloseSub={() => {
              setOpenSub(null);
              rootRef.current?.focus();
            }}
            focusFirst={openSub.keyboard}
          />
        </div>
      )}
    </>
  );
}

/** Floating context menu rendered into document.body so overflow containers never clip it. */
export function ContextMenu(props: ContextMenuProps) {
  if (typeof document === "undefined") {
    return <ContextMenuPanel {...props} />;
  }
  return createPortal(<ContextMenuPanel {...props} />, document.body);
}
