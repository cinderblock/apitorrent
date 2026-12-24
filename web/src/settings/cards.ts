// The cards of Settings → Network that something else on the page leads to.

export type CardId = "card-interfaces" | "card-web" | "card-ports" | "card-trackers" | "card-connections" | "card-proxy" | "card-i2p";

/** Scroll to a card and put the focus there. */
export function showCard(id: CardId): void {
  const card = document.getElementById(id);
  if (!card) return;
  const still = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  card.scrollIntoView({ behavior: still ? "auto" : "smooth", block: "start" });
  card.focus({ preventScroll: true });
}
