// Which language to show. The choice is per device, like the theme: it has to apply before
// anyone signs in.

import { SOURCE_LOCALE } from "./languages";

export const LOCALE_KEY = "apitorrent.locale";

/** `wanted` as one of `available`, dropping subtags until one matches (`de-AT` finds `de`). */
function lookup(wanted: string, available: readonly string[]): string | undefined {
  const parts = wanted.toLowerCase().split("-");
  for (; parts.length > 0; parts.pop()) {
    const tag = parts.join("-");
    const found = available.find((a) => a.toLowerCase() === tag);
    if (found) return found;
  }
  return undefined;
}

/** The stored choice if there is one, else the browser's first language we have, else English. */
export function chooseLocale(
  stored: string | null,
  preferred: readonly string[],
  available: readonly string[],
): string {
  for (const wanted of stored === null ? preferred : [stored, ...preferred]) {
    const found = lookup(wanted, available);
    if (found) return found;
  }
  return SOURCE_LOCALE;
}

export function storedLocale(): string | null {
  try {
    return localStorage.getItem(LOCALE_KEY);
  } catch {
    return null; // Storage blocked: follow the browser.
  }
}
