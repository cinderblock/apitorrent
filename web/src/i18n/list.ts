// Lists in a sentence, joined the way the UI's language does it.

import { i18n } from "@lingui/core";

/** "A", "A and B", "A, B, and C". */
export function listAnd(items: readonly string[]): string {
  return new Intl.ListFormat(i18n.locale, { type: "conjunction" }).format(items);
}

/** "A", "A or B", "A, B, or C". */
export function listOr(items: readonly string[]): string {
  return new Intl.ListFormat(i18n.locale, { type: "disjunction" }).format(items);
}

/** `text` with its first letter a capital, for a phrase that starts a sentence. */
export function capitalized(text: string): string {
  const [first = "", ...rest] = text;
  return first.toLocaleUpperCase(i18n.locale) + rest.join("");
}
