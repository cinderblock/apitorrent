import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";

import { placeBeside } from "./placeBeside";

/** How long the pointer rests on the button before the panel opens, and how long it lingers after. */
const OPEN_AFTER_MS = 120;
const CLOSE_AFTER_MS = 250;

/**
 * A button with a small panel of controls beside it. The panel opens on hover (after a
 * moment), on keyboard focus (Tab then goes into it), on a right-click or the menu key, and on
 * a tap, since touch has no hover. A click with a mouse or the keyboard runs `onPress`;
 * without one it opens the panel to stay, and the next click closes it.
 *
 * Opened by hovering, it closes when the pointer leaves, except while a text box in it has the
 * focus or with `hold`, so moving the mouse away doesn't lose an edit. Opened any other way, it
 * stays. Escape, a click elsewhere, and a second tap always close it.
 *
 * For an explanation without controls, use `Tip`.
 */
export function HoverPanel({
  name,
  className,
  trigger,
  buttonProps,
  onPress,
  open,
  onOpenChange,
  hold = false,
  children,
}: {
  /** The panel's accessible name. */
  name: string;
  className?: string;
  /** The button's content. */
  trigger: ReactNode;
  buttonProps?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "onClick" | "type">;
  onPress?: () => void;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Something in it isn't saved: stay open when the pointer leaves. */
  hold?: boolean;
  children: ReactNode;
}) {
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const pointer = useRef("");
  /** Opened on purpose, or the keyboard is in use: the pointer leaving doesn't close it. */
  const pinned = useRef(false);
  /** Set to move the focus into the panel once it's there. */
  const enter = useRef(false);
  /** Set while the focus goes back to the button on closing, which mustn't open it again. */
  const returning = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [place, setPlace] = useState<{ left: number; top: number } | null>(null);
  const change = useRef(onOpenChange);
  change.current = onOpenChange;
  const holding = useRef(hold);
  holding.current = hold;

  const cancel = useCallback(() => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
  }, []);
  useEffect(() => cancel, [cancel]);

  const focusInside = () => panel.current?.contains(document.activeElement) ?? false;
  const typing = () => focusInside() && (document.activeElement?.matches('input[type="text"]') ?? false);
  const hoverSoon = (on: boolean) => {
    cancel();
    timer.current = setTimeout(
      () => {
        if (on) change.current(true);
        else if (!pinned.current && !holding.current && !typing()) change.current(false);
      },
      on ? OPEN_AFTER_MS : CLOSE_AFTER_MS,
    );
  };
  const openAndEnter = () => {
    cancel();
    pinned.current = true;
    if (open) panel.current?.focus();
    else {
      enter.current = true;
      onOpenChange(true);
    }
  };

  useLayoutEffect(() => {
    if (!open) {
      pinned.current = false;
      setPlace(null);
      return;
    }
    panel.current?.showPopover();
    const update = () => {
      if (button.current && panel.current) setPlace(placeBeside(button.current.getBoundingClientRect(), panel.current.getBoundingClientRect()));
    };
    update();
    // Follow the button and the space there is, rather than close: a phone's keyboard opens
    // for the panel's own text boxes.
    const seen = window.visualViewport;
    seen?.addEventListener("resize", update);
    seen?.addEventListener("scroll", update);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    const ro = new ResizeObserver(update);
    if (panel.current) ro.observe(panel.current);
    if (button.current) ro.observe(button.current);
    return () => {
      seen?.removeEventListener("resize", update);
      seen?.removeEventListener("scroll", update);
      window.removeEventListener("resize", update);
      window.removeEventListener("scroll", update, true);
      ro.disconnect();
    };
  }, [open]);

  // A hidden element can't take the focus, so this waits for the panel's place.
  useEffect(() => {
    if (!place || !enter.current) return;
    enter.current = false;
    panel.current?.focus();
  }, [place]);

  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) change.current(false);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // The panel closes, not whatever the Escape would otherwise do (clear the selection).
      e.preventDefault();
      e.stopPropagation();
      cancel();
      if (focusInside()) {
        returning.current = true;
        button.current?.focus();
        returning.current = false;
      }
      change.current(false);
    };
    document.addEventListener("pointerdown", away, true);
    document.addEventListener("keydown", key, true);
    return () => {
      document.removeEventListener("pointerdown", away, true);
      document.removeEventListener("keydown", key, true);
    };
  }, [open, cancel]);

  const hover = {
    onPointerEnter: (e: ReactPointerEvent) => e.pointerType === "mouse" && hoverSoon(true),
    onPointerLeave: (e: ReactPointerEvent) => e.pointerType === "mouse" && hoverSoon(false),
  };
  return (
    <div
      ref={root}
      className="hover-panel-root"
      onKeyDown={(e) => {
        if (e.key === "Tab") pinned.current = true;
      }}
      onBlur={(e) => {
        // Tabbed out of it. Without a new target the focus went nowhere: `away` decides.
        if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget)) {
          cancel();
          onOpenChange(false);
        }
      }}
    >
      <button
        {...buttonProps}
        {...hover}
        ref={button}
        type="button"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        onPointerDown={(e) => {
          pointer.current = e.pointerType;
        }}
        onFocus={(e) => {
          if (returning.current || !e.target.matches(":focus-visible")) return;
          pinned.current = true;
          onOpenChange(true);
        }}
        onContextMenu={(e) => {
          // Shift keeps the browser's own menu within reach, as everywhere in the app.
          if (e.shiftKey) return;
          e.preventDefault();
          e.stopPropagation();
          openAndEnter();
        }}
        onClick={() => {
          const touch = pointer.current === "touch" || pointer.current === "pen";
          pointer.current = "";
          if (onPress && !touch) onPress();
          else if (open && (touch || pinned.current)) onOpenChange(false);
          else if (touch) openAndEnter();
          else {
            cancel();
            pinned.current = true;
            onOpenChange(true);
          }
        }}
      >
        {trigger}
      </button>
      {open && (
        <div
          {...hover}
          ref={panel}
          id={id}
          role="dialog"
          aria-label={name}
          tabIndex={-1}
          popover="manual"
          className={className ? `tip-bubble hover-panel ${className}` : "tip-bubble hover-panel"}
          style={place ? { left: place.left, top: place.top } : { visibility: "hidden" }}
        >
          {children}
        </div>
      )}
    </div>
  );
}
