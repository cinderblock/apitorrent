import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";

import {
  computeTooltipPlacement,
  OPEN_DELAY_MS,
  sharedTooltips,
  type TooltipPlacement,
  type TooltipSide,
} from "./tooltipModel";
import "./tooltip.css";

export interface TooltipProps {
  /** Primary tooltip text. When empty/null/undefined, children render with no tooltip. */
  label: ReactNode;
  /** Optional secondary description line shown in muted text below the label. */
  detail?: ReactNode;
  /** Optional keyboard shortcut keycap displayed beside the label. */
  shortcut?: string;
  /** Preferred side relative to the trigger (flips automatically if clipped). */
  side?: TooltipSide;
  /** Suppresses the tooltip (for example while a trigger's menu is open or an input is focused). */
  disabled?: boolean;
  /** Extra class on the trigger wrapper (e.g. responsive visibility or flex sizing). */
  className?: string;
  children: ReactNode;
}

/**
 * What a control is or does, on hover and keyboard focus: for a control with an action of its
 * own, such as an icon button. It names its own control (`aria-label`); touch has no tooltip,
 * so nothing may be only here. The bubble is a popover in the top layer, like `Tip`'s, which
 * is for an explanation that needs its own button.
 *
 * Moving along a toolbar shows the next one at once. A click, Escape, or scrolling closes it,
 * and it opens over disabled buttons too.
 */
export function Tooltip({
  label,
  detail,
  shortcut,
  side = "bottom",
  disabled = false,
  className,
  children,
}: TooltipProps) {
  const id = useId();
  const anchorRef = useRef<HTMLSpanElement>(null);
  const bubbleRef = useRef<HTMLSpanElement>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [open, setOpen] = useState(false);
  const [instant, setInstant] = useState(false);
  const [place, setPlace] = useState<TooltipPlacement | null>(null);

  const hasContent = label !== null && label !== undefined && label !== "";

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const hide = useCallback(
    (cool = false) => {
      clearTimer();
      setOpen(false);
      setPlace(null);
      sharedTooltips.deactivate(id, { cool });
    },
    [clearTimer, id],
  );

  const showNow = useCallback(
    (isInstant: boolean) => {
      clearTimer();
      sharedTooltips.activate(id, () => {
        clearTimer();
        setOpen(false);
        setPlace(null);
      });
      setInstant(isInstant);
      setOpen(true);
    },
    [clearTimer, id],
  );

  const scheduleOpen = useCallback(() => {
    if (disabled || !hasContent) return;
    clearTimer();
    if (sharedTooltips.isWarm()) {
      showNow(true);
      return;
    }
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      showNow(false);
    }, OPEN_DELAY_MS);
  }, [clearTimer, disabled, hasContent, showNow]);

  // Close immediately whenever suppressed or content disappears.
  useEffect(() => {
    if (disabled || !hasContent) {
      hide(true);
    }
  }, [disabled, hasContent, hide]);

  // Clean up timer and coordinator registration on unmount.
  useEffect(() => {
    return () => {
      clearTimer();
      sharedTooltips.deactivate(id, { cool: true });
    };
  }, [clearTimer, id]);

  // Measure and clamp bubble coordinates before paint.
  useLayoutEffect(() => {
    if (!open) {
      setPlace(null);
      return;
    }
    bubbleRef.current?.showPopover?.();
    const update = () => {
      const a = anchorRef.current?.getBoundingClientRect();
      const b = bubbleRef.current?.getBoundingClientRect();
      if (!a || !b) return;
      setPlace(
        computeTooltipPlacement(
          a,
          { width: b.width, height: b.height },
          { width: window.innerWidth, height: window.innerHeight },
          side,
        ),
      );
    };
    update();
    if (typeof ResizeObserver === "undefined" || !bubbleRef.current) return;
    const ro = new ResizeObserver(update);
    ro.observe(bubbleRef.current);
    return () => ro.disconnect();
  }, [open, side, label, detail, shortcut]);

  // Dismiss immediately on Escape, pointerdown, scroll, resize, or window blur.
  useEffect(() => {
    if (!open) return;
    const onPointerDown = () => hide(true);
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") hide(true);
    };
    const onDismiss = () => hide(true);
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("scroll", onDismiss, true);
    window.addEventListener("resize", onDismiss);
    window.addEventListener("blur", onDismiss);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("scroll", onDismiss, true);
      window.removeEventListener("resize", onDismiss);
      window.removeEventListener("blur", onDismiss);
    };
  }, [open, hide]);

  const wrapperClass = className ? `tooltip-anchor ${className}` : "tooltip-anchor";
  const bubbleClass = [
    "tooltip-bubble",
    `tooltip-${place?.side ?? side}`,
    instant ? "tooltip-instant" : "",
    detail ? "tooltip-rich" : "",
  ]
    .filter(Boolean)
    .join(" ");

  const bubble = open && hasContent && (
    <span
      ref={bubbleRef}
      id={id}
      role="tooltip"
      popover="manual"
      className={bubbleClass}
      style={place ? { left: place.left, top: place.top } : { left: 0, top: 0, visibility: "hidden" }}
    >
      <span className="tooltip-arrow" aria-hidden="true" style={place ? { left: place.arrowLeft } : undefined} />
      <span className="tooltip-row">
        <span className="tooltip-label">{label}</span>
        {shortcut && <kbd className="tooltip-shortcut">{shortcut}</kbd>}
      </span>
      {detail && <span className="tooltip-detail">{detail}</span>}
    </span>
  );

  return (
    <span
      ref={anchorRef}
      className={wrapperClass}
      onPointerEnter={(e) => {
        if (e.pointerType === "touch") return;
        scheduleOpen();
      }}
      onPointerLeave={(e) => {
        if (e.pointerType === "touch") return;
        hide(false);
      }}
      onPointerDown={() => hide(true)}
      onFocus={(e) => {
        if (disabled || !hasContent) return;
        const target = e.target as HTMLElement;
        if (target.matches?.(":focus-visible")) {
          showNow(false);
        }
      }}
      onBlur={() => hide(false)}
    >
      {children}
      {bubble}
    </span>
  );
}
