// What the language choice offers, in Settings and on the pages before sign-in.

import { t } from "@lingui/core/macro";

import { LANGUAGES, languageName } from "./languages";
import { chooseLocale, setLocale, storedLocale } from "./locale";

/** No choice of one's own: the browser's language. */
const BROWSER = "browser";

export interface LanguageChoice {
  value: string;
  /** Each language's name in itself, for whoever can't read the one on screen. */
  label: string;
  description?: string;
}

export function languageChoices(): LanguageChoice[] {
  const browsers = chooseLocale(null, navigator.languages, LANGUAGES.map((l) => l.tag));
  return [
    { value: BROWSER, label: t`Automatic`, description: languageName(browsers) },
    ...LANGUAGES.map((l) => ({ value: l.tag, label: l.name })),
  ];
}

export function chosenLanguage(): string {
  return storedLocale() ?? BROWSER;
}

/** Reloads the page. */
export function chooseLanguage(value: string): void {
  setLocale(value === BROWSER ? null : value);
}
