// Numbers and dates the way the language on screen writes them.

import { i18n } from "@lingui/core";

let chosen: string | null = null;

/** Set once, before the app loads (see start.ts). */
export function setFormatLocale(locale: string): void {
  chosen = locale;
}

/** For `Intl` and the `toLocale…` functions. Don't leave it out: they'd follow the browser. */
export function formatLocale(): string {
  return chosen ?? i18n.locale;
}

const formats = new Map<string, Intl.NumberFormat>();

/** A count as it's read (`1,200`), or `value` with exactly `digits` decimals, ungrouped (`1023`). */
export function formatNumber(value: number, digits?: number): string {
  const key = `${formatLocale()} ${digits}`;
  let f = formats.get(key);
  if (!f) {
    f = new Intl.NumberFormat(formatLocale(), { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: digits === undefined });
    formats.set(key, f);
  }
  return f.format(value);
}

/** A percentage, given in percent. */
export function formatPercentage(percent: number, digits = 0): string {
  const key = `${formatLocale()} % ${digits}`;
  let f = formats.get(key);
  if (!f) {
    f = new Intl.NumberFormat(formatLocale(), { style: "percent", minimumFractionDigits: digits, maximumFractionDigits: digits });
    formats.set(key, f);
  }
  return f.format(percent / 100);
}
