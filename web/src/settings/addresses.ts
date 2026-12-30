// The addresses another computer reaches an apitorrent server at, each with when to use it and what
// films come over. No React here.

import { t } from "@lingui/core/macro";

import type { MediaAddress } from "../api/generated/MediaAddress";
import type { MediaServer } from "../api/generated/MediaServer";

/** As many as a server or `apitorrent-dlnad` takes. */
export const MOST_ADDRESSES = 8;

export const address = (url: string): MediaAddress => ({ url, priority: null, transport: null });

/** Those that are filled in. */
export function filledIn(all: readonly MediaAddress[]): MediaAddress[] {
  return all.map((a) => ({ ...a, url: a.url.trim() })).filter((a) => a.url !== "");
}

/** The addresses of a server; null if it is from before 0.6.8 and can't change them this way. */
export function addressesOf(s: MediaServer): MediaAddress[] | null {
  return (s.addresses as MediaAddress[] | undefined) ?? null;
}

function parsed(url: string): URL | null {
  try {
    const u = new URL(url);
    return u.protocol === "https:" && u.username === "" && u.password === "" && u.search === "" && u.hash === "" ? u : null;
  } catch {
    return null;
  }
}

/** What would be refused, said while it can still be changed. Empty fields are no problem yet. */
export function addressProblem(all: readonly MediaAddress[]): string | null {
  const some = filledIn(all);
  const seen: { href: string; transport: MediaAddress["transport"] }[] = [];
  for (const { url, transport } of some) {
    const u = parsed(url);
    if (!u) return t`${{ address: url }} isn't a valid server address. Start with https://, and leave out any user name, password, ?, or #.`;
    const href = u.href.replace(/\/$/, "");
    // Once for TCP and once for UDP is fine: they can have different priorities.
    if (seen.some((s) => s.href === href && (s.transport === null || transport === null || s.transport === transport))) {
      return t`${{ address: url }} is listed more than once. You can list an address twice only if one entry uses TCP and the other uses UDP.`;
    }
    seen.push({ href, transport });
  }
  if (some.length > MOST_ADDRESSES) return t`Enter at most ${MOST_ADDRESSES} addresses.`;
  return null;
}

/** What is set for an address, such as "priority 1, UDP only"; empty for nothing. */
export function addressNotes({ priority, transport }: MediaAddress): string[] {
  const notes = [];
  if (priority !== null) notes.push(t`priority ${priority}`);
  if (transport === "tcp") notes.push(t`TCP only`);
  if (transport === "udp") notes.push(t`UDP only`);
  return notes;
}
