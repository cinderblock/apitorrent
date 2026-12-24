// The languages the UI ships in. To add one: list it here, run `bun run i18n:extract`, and
// translate the new `src/locales/<tag>.po`.

export interface Language {
  /** A BCP 47 tag, and the name of the language's catalog. */
  tag: string;
  /** The language's name in itself, for a picker. */
  name: string;
  /** Written from right to left. */
  rtl?: true;
}

/** The language the source code is written in. */
export const SOURCE_LOCALE = "en";

/* oxlint-disable lingui/no-unlocalized-strings -- each language's name in itself */
export const LANGUAGES: readonly Language[] = [
  { tag: SOURCE_LOCALE, name: "English" },
  { tag: "de", name: "Deutsch" },
  { tag: "es", name: "Español" },
  { tag: "fr", name: "Français" },
  { tag: "pt-BR", name: "Português (Brasil)" },
  { tag: "ru", name: "Русский" },
  { tag: "ar", name: "العربية", rtl: true },
  { tag: "zh-Hans", name: "简体中文" },
];
/* oxlint-enable lingui/no-unlocalized-strings */

export function languageName(tag: string): string {
  return LANGUAGES.find((l) => l.tag === tag)?.name ?? tag;
}

/**
 * Accented, lengthened English, for testing in development builds: plain English on screen
 * is a string nobody marked for translation, and cut-off text is a layout that's too tight.
 */
export const PSEUDO_LOCALE = "en-XA";
