// Loads the language to show, before the first render. English is in the main bundle, as the
// fallback; every other catalog is its own chunk, fetched only when it's used.

import { i18n, type Messages } from "@lingui/core";

import { messages as english } from "../locales/en.po";
import { desktop, isDesktop } from "../desktop/bridge";
import { LANGUAGES, PSEUDO_LOCALE, SOURCE_LOCALE } from "./languages";
import { isolateTerms, isolateValues, isRtlLanguage, setRtl } from "./direction";
import { setFormatLocale } from "./format";
import { chooseFormat, chooseLocale, storedLocale } from "./locale";

const catalogs = import.meta.glob<{ messages: Messages }>([
  "../locales/*.po",
  "!../locales/en.po",
  "!../locales/en-XA.po",
]);
if (import.meta.env.DEV) {
  catalogs[`../locales/${PSEUDO_LOCALE}.po`] = () => import("../locales/en-XA.po");
}

async function load(locale: string): Promise<Messages> {
  if (locale === SOURCE_LOCALE) return english;
  const catalog = catalogs[`../locales/${locale}.po`];
  if (!catalog) throw new Error(`no catalog for ${locale}`);
  const { messages } = await catalog();
  return isRtlLanguage(locale) ? isolateTerms(messages) : messages;
}

export async function startI18n(): Promise<void> {
  const available = LANGUAGES.map((l) => l.tag);
  if (import.meta.env.DEV) available.push(PSEUDO_LOCALE);
  let locale = chooseLocale(storedLocale(), navigator.languages, available);
  let messages: Messages;
  try {
    messages = await load(locale);
  } catch (e) {
    // English beats a blank page, but say why it's English.
    console.error(`Could not load the ${locale} translation`, e);
    locale = SOURCE_LOCALE;
    messages = english;
  }
  const format = chooseFormat(locale, navigator.languages);
  i18n.loadAndActivate({ locale, locales: [format, locale], messages });
  setFormatLocale(format);
  isolateValues(i18n);
  setRtl(isRtlLanguage(locale));
  if (isDesktop()) {
    try {
      await desktop.setLanguage(locale);
    } catch (e) {
      console.error("Could not set the app's language", e);
    }
  }
  document.documentElement.lang = locale;
  document.documentElement.dir = isRtlLanguage(locale) ? "rtl" : "ltr";
}
