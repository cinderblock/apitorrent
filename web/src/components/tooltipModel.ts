export type TooltipSide = "bottom" | "top";

export interface Rect {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export interface Size {
  width: number;
  height: number;
}

export interface TooltipPlacement {
  left: number;
  top: number;
  side: TooltipSide;
  /** X offset (px from bubble left edge) for the caret pointing at the trigger center. */
  arrowLeft: number;
}

/** Gap between the trigger edge and the tooltip bubble. */
export const TOOLTIP_GAP = 8;
/** Minimum margin kept between the tooltip bubble and viewport edges. */
export const TOOLTIP_MARGIN = 8;
/** Minimum distance from the bubble's left/right corners to the caret center. */
export const ARROW_INSET = 10;

/** Initial hover delay (ms) before opening a cold tooltip. */
export const OPEN_DELAY_MS = 300;
/** Window (ms) after closing a tooltip during which hovering another opens instantly. */
export const WARM_WINDOW_MS = 450;

function clamp(n: number, min: number, max: number): number {
  if (max < min) return min;
  return Math.min(Math.max(n, min), max);
}

/**
 * Compute fixed viewport coordinates for a tooltip bubble anchored to `anchor`,
 * keeping it inside the viewport and flipping sides if the preferred side overflows.
 */
export function computeTooltipPlacement(
  anchor: Rect,
  bubble: Size,
  viewport: Size,
  preferredSide: TooltipSide = "bottom",
): TooltipPlacement {
  const anchorCenterX = anchor.left + anchor.width / 2;
  const maxLeft = Math.max(TOOLTIP_MARGIN, viewport.width - bubble.width - TOOLTIP_MARGIN);
  const left = clamp(anchorCenterX - bubble.width / 2, TOOLTIP_MARGIN, maxLeft);

  const belowTop = anchor.bottom + TOOLTIP_GAP;
  const aboveTop = anchor.top - TOOLTIP_GAP - bubble.height;
  const fitsBelow = belowTop + bubble.height + TOOLTIP_MARGIN <= viewport.height;
  const fitsAbove = aboveTop >= TOOLTIP_MARGIN;

  let side: TooltipSide = preferredSide;
  if (preferredSide === "bottom" && !fitsBelow && fitsAbove) {
    side = "top";
  } else if (preferredSide === "top" && !fitsAbove && fitsBelow) {
    side = "bottom";
  }

  const maxTop = Math.max(TOOLTIP_MARGIN, viewport.height - bubble.height - TOOLTIP_MARGIN);
  const top = side === "bottom" ? clamp(belowTop, TOOLTIP_MARGIN, maxTop) : clamp(aboveTop, TOOLTIP_MARGIN, maxTop);

  const inset = Math.min(ARROW_INSET, bubble.width / 2);
  const arrowLeft = clamp(anchorCenterX - left, inset, Math.max(inset, bubble.width - inset));

  return { left, top, side, arrowLeft };
}

/**
 * Shared coordinator so only one tooltip is open at a time and moving across adjacent
 * controls glides smoothly without re-waiting the full hover delay.
 */
export interface TooltipCoordinator {
  isWarm: (now?: number) => boolean;
  activate: (id: string, close: () => void) => void;
  deactivate: (id: string, opts?: { cool?: boolean; now?: number }) => void;
  closeAll: (opts?: { cool?: boolean }) => void;
  activeId: () => string | null;
}

export function createTooltipCoordinator(warmWindowMs = WARM_WINDOW_MS): TooltipCoordinator {
  let currentId: string | null = null;
  let currentClose: (() => void) | null = null;
  let lastClosedAt = 0;

  return {
    isWarm(now = Date.now()) {
      return currentId !== null || (lastClosedAt > 0 && now - lastClosedAt <= warmWindowMs);
    },
    activate(id, close) {
      if (currentId !== null && currentId !== id) {
        const prevClose = currentClose;
        currentId = null;
        currentClose = null;
        prevClose?.();
      }
      currentId = id;
      currentClose = close;
    },
    deactivate(id, opts) {
      if (currentId === id) {
        currentId = null;
        currentClose = null;
        lastClosedAt = opts?.cool ? 0 : (opts?.now ?? Date.now());
      } else if (opts?.cool) {
        lastClosedAt = 0;
      }
    },
    closeAll(opts) {
      const prevClose = currentClose;
      currentId = null;
      currentClose = null;
      if (opts?.cool) lastClosedAt = 0;
      prevClose?.();
    },
    activeId() {
      return currentId;
    },
  };
}

export const sharedTooltips = createTooltipCoordinator();
