// Which language to show. The choice is per device, like the theme: it has to apply before
// anyone signs in.

import { SOURCE_LOCALE } from "./languages";

export const LOCALE_KEY = "apitorrent.locale";

/**
 * `wanted` as one of `available`: the same tag, else one in the same language that doesn't name
 * another script or region. `de-AT` finds `de`, `zh-CN` finds `zh-Hans`, and `pt` finds `pt-BR`;
 * `zh-TW` and `pt-PT` find neither.
 */
function lookup(wanted: string, available: readonly string[]): string | undefined {
  const same = available.find((a) => a.toLowerCase() === wanted.toLowerCase());
  if (same) return same;
  let full: Intl.Locale;
  try {
    full = new Intl.Locale(wanted).maximize();
  } catch {
    return undefined; // Not a language tag.
  }
  return available.find((a) => {
    const { language, script, region } = new Intl.Locale(a);
    return language === full.language && (!script || script === full.script) && (!region || region === full.region);
  });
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

/**
 * Whose numbers and dates to write in the UI's language: the browser's variant of it (`en-GB`
 * for English, `de-AT` for German), else the language's own.
 */
export function chooseFormat(locale: string, preferred: readonly string[]): string {
  return preferred.find((p) => lookup(p, [locale]) !== undefined) ?? locale;
}

/** Show another language on this device (`null`: the browser's). Reloads the page. */
export function setLocale(tag: string | null): void {
  try {
    if (tag === null) localStorage.removeItem(LOCALE_KEY);
    else localStorage.setItem(LOCALE_KEY, tag);
  } catch {
    return; // Storage blocked: there is nowhere to keep a choice.
  }
  location.reload();
}

export function storedLocale(): string | null {
  try {
    return localStorage.getItem(LOCALE_KEY);
  } catch {
    return null; // Storage blocked: follow the browser.
  }
}
