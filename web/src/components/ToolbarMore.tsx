import { t } from "@lingui/core/macro";
import { Trans } from "@lingui/react/macro";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { IconMore } from "./Icons";
import { ThemePicker } from "./ThemePicker";
import { Tooltip } from "./Tooltip";

export interface MoreItem {
  label: string;
  onSelect: () => void;
}

interface MenuProps {
  /** The button's text. */
  label: ReactNode;
  /** The button's and the menu's accessible name. */
  name: string;
  items: MoreItem[];
  className?: string;
  /** Open above the button (a bar at the bottom of the screen). */
  up?: boolean;
  /** More content under the items. */
  children?: ReactNode;
  disabled?: boolean;
  /** Optional hover tooltip for icon-only menu buttons. */
  tooltip?: string;
}

/** A button that opens a short menu. Closes on a choice, Escape or a click outside. */
export function MenuButton({ label, name, items, className = "", up = false, children, disabled = false, tooltip }: MenuProps) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const outside = (e: PointerEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        // The menu closes, not whatever the Escape would otherwise do (clear the selection).
        e.stopPropagation();
        setOpen(false);
        button.current?.focus();
      }
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", key, true);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", key, true);
    };
  }, [open]);

  const trigger = (
    <button ref={button} type="button" aria-label={name} aria-haspopup="menu" aria-expanded={open} disabled={disabled} onClick={() => setOpen((o) => !o)}>
      {label}
    </button>
  );

  return (
    <div className={`toolbar-more ${className}`} ref={root}>
      {tooltip ? (
        <Tooltip label={tooltip} disabled={open}>
          {trigger}
        </Tooltip>
      ) : (
        trigger
      )}
      {open && (
        <div className={`toolbar-more-menu ${up ? "menu-up" : ""}`} role="menu" aria-label={name}>
          {items.map((item) => (
            <button
              key={item.label}
              type="button"
              role="menuitem"
              onClick={() => {
                setOpen(false);
                item.onSelect();
              }}
            >
              {item.label}
            </button>
          ))}
          {children}
        </div>
      )}
    </div>
  );
}

/**
 * The phone toolbar's "More" menu: the less-used toolbar buttons and the theme picker,
 * so the toolbar keeps to one row above the search box.
 */
export function ToolbarMore({ items }: { items: MoreItem[] }) {
  return (
    <MenuButton label={<IconMore />} name={t`More`} tooltip={t`More`} items={items} className="narrow-only">
      <label className="toolbar-more-theme">
        <span><Trans>Theme</Trans></span>
        <ThemePicker />
      </label>
    </MenuButton>
  );
}
