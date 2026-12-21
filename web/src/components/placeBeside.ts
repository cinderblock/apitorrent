/** Gap between a button and its bubble, and the margin kept from the window's edges. */
const GAP = 6;
const MARGIN = 8;

/**
 * Where a bubble goes, in window coordinates: below its button, or above it when there's no
 * room; never past the window's edges, or under a phone's keyboard.
 */
export function placeBeside(button: DOMRect, bubble: DOMRect): { left: number; top: number } {
  const left = Math.min(Math.max(MARGIN, button.left + button.width / 2 - bubble.width / 2), window.innerWidth - bubble.width - MARGIN);
  // The keyboard covers the window without resizing it; the visual viewport is what's left.
  const seen = window.visualViewport ?? { offsetTop: 0, height: window.innerHeight };
  const first = seen.offsetTop + MARGIN;
  const last = seen.offsetTop + seen.height - MARGIN - bubble.height;
  const below = button.bottom + GAP;
  const above = button.top - GAP - bubble.height;
  const top = below > last && above >= first ? above : below;
  return { left: Math.max(MARGIN, left), top: Math.max(first, Math.min(top, last)) };
}
