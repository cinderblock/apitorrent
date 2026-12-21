// Peers' countries in the peer list, and the credit their database asks for.

import { i18n } from "@lingui/core";
import { Trans } from "@lingui/react/macro";

import type { CountriesFrom } from "../api/generated/CountriesFrom";
import { isDesktop } from "../desktop/bridge";

let names: Intl.DisplayNames | null = null;

/** A country's name in the UI's language, or its code when the browser doesn't know it. */
export function countryName(code: string): string {
  try {
    names ??= new Intl.DisplayNames(i18n.locale, { type: "region" });
    return names.of(code) ?? code;
  } catch {
    // Not a code at all: a file of one's own can hold anything.
    return code;
  }
}

/** Where the countries come from, as the licence asks wherever they show. */
export function CountriesCredit({ from }: { from: CountriesFrom }) {
  // The desktop app opens a plain link in the default browser.
  const newTab = isDesktop() ? {} : { target: "_blank" };
  if (from === "dbIp") {
    return (
      <a href="https://db-ip.com" rel="noreferrer" {...newTab}>
        <Trans>IP Geolocation by DB-IP</Trans>
      </a>
    );
  }
  if (from === "maxMind") {
    return (
      <a href="https://www.maxmind.com" rel="noreferrer" {...newTab}>
        <Trans>Includes GeoLite data created by MaxMind</Trans>
      </a>
    );
  }
  return null;
}
