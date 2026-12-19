import { defineConfig } from "@lingui/cli";
import { formatter } from "@lingui/format-po";

import { LANGUAGES, PSEUDO_LOCALE, SOURCE_LOCALE } from "./src/i18n/languages";

export default defineConfig({
  sourceLocale: SOURCE_LOCALE,
  locales: [...LANGUAGES.map((l) => l.tag), PSEUDO_LOCALE],
  // Accented English, made from the source messages when the catalog is compiled.
  pseudoLocale: [{ locale: PSEUDO_LOCALE, prepend: "[", append: "]", extend: 0.3 }],
  fallbackLocales: { default: SOURCE_LOCALE },
  catalogs: [{ path: "<rootDir>/src/locales/{locale}", include: ["src"], exclude: ["**/*.test.*"] }],
  // File names help translators; line numbers would change the catalogs on every edit.
  format: formatter({ lineNumbers: false }),
});
