export const DETAIL_HEIGHT_KEY = "apitorrent.detailHeight";
export const DEFAULT_DETAIL_HEIGHT = 272;
export const MIN_DETAIL_HEIGHT = 150;
export const MAX_DETAIL_HEIGHT = 760;

export function clampDetailHeight(px: number, viewportHeight?: number): number {
  const cap = viewportHeight ? Math.max(MIN_DETAIL_HEIGHT, Math.min(MAX_DETAIL_HEIGHT, Math.round(viewportHeight * 0.72))) : MAX_DETAIL_HEIGHT;
  return Math.round(Math.min(cap, Math.max(MIN_DETAIL_HEIGHT, px)));
}

export function loadDetailHeight(): number {
  try {
    const raw = localStorage.getItem(DETAIL_HEIGHT_KEY);
    if (!raw) return DEFAULT_DETAIL_HEIGHT;
    const n = Number(raw);
    if (!Number.isFinite(n)) return DEFAULT_DETAIL_HEIGHT;
    return clampDetailHeight(n);
  } catch {
    return DEFAULT_DETAIL_HEIGHT;
  }
}

export function saveDetailHeight(px: number | null): void {
  try {
    if (px === null) localStorage.removeItem(DETAIL_HEIGHT_KEY);
    else localStorage.setItem(DETAIL_HEIGHT_KEY, String(clampDetailHeight(px)));
  } catch {
    // Storage blocked.
  }
}

/** Extract the bare IP from a peer `ip:port` or `[ipv6]:port` address string. */
export function peerIpFromAddress(address: string): string {
  const trimmed = address.trim();
  if (trimmed.startsWith("[")) {
    const end = trimmed.indexOf("]");
    if (end > 1) return trimmed.slice(1, end);
  }
  const lastColon = trimmed.lastIndexOf(":");
  if (lastColon > 0 && trimmed.indexOf(":") === lastColon) {
    return trimmed.slice(0, lastColon);
  }
  return trimmed;
}
