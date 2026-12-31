// The addresses another computer reaches an apitorrent server at, each with when to use it and what
// films come over. No React here.

import { t } from "@lingui/core/macro";

import type { MediaAddress } from "../api/generated/MediaAddress";
import type { MediaServer } from "../api/generated/MediaServer";

/** As many as a server or `apitorrent-dlnad` takes. */
export const MOST_ADDRESSES = 8;

/** The proxy that the computer that connects is set to use. */
export const SYSTEM_PROXY = "system";

export const address = (url: string): MediaAddress => ({ url, priority: null, transport: null, proxy: null });

/** What is chosen for a proxy. Nothing typed yet is still a choice, and doesn't mean none. */
export function proxyChoice(proxy: string | null): "none" | "system" | "custom" {
  if (proxy === null) return "none";
  return proxy.trim().toLowerCase() === SYSTEM_PROXY ? "system" : "custom";
}

/** Those that are filled in. */
export function filledIn(all: readonly MediaAddress[]): MediaAddress[] {
  return all.map((a) => ({ ...a, url: a.url.trim(), proxy: a.proxy?.trim() ?? null })).filter((a) => a.url !== "");
}

/** The addresses of a server; null if it is from before 0.6.8 and can't change them this way. */
export function addressesOf(s: MediaServer): MediaAddress[] | null {
  const all = s.addresses as MediaAddress[] | undefined;
  // One from before 0.6.9 says nothing of proxies.
  return all?.map((a) => ({ ...a, proxy: a.proxy ?? null })) ?? null;
}

function parsed(url: string): URL | null {
  try {
    const u = new URL(url);
    return u.protocol === "https:" && u.username === "" && u.password === "" && u.search === "" && u.hash === "" ? u : null;
  } catch {
    return null;
  }
}

/** What is wrong with the address of a proxy; null if nothing is. */
export function proxyProblem(proxy: string): string | null {
  let fine = proxy.trim().toLowerCase() === SYSTEM_PROXY;
  try {
    const u = new URL(proxy);
    fine ||= ["socks5h:", "socks5:", "http:"].includes(u.protocol) && u.hostname !== "" && ["", "/"].includes(u.pathname) && u.search === "" && u.hash === "";
  } catch {
    // Not an address.
  }
  return fine ? null : t`Enter a proxy address that starts with socks5h://, socks5://, or http:// (with no path, ?, or #), such as ${{ example: "socks5h://127.0.0.1:1080" }}, or "system".`;
}

/** What would be refused, said while it can still be changed. Empty fields are no problem yet. */
export function addressProblem(all: readonly MediaAddress[]): string | null {
  const some = filledIn(all);
  const seen: { href: string; transport: MediaAddress["transport"]; proxy: string | null }[] = [];
  for (const { url, transport, proxy } of some) {
    const u = parsed(url);
    if (!u) return t`${{ address: url }} isn't a valid server address. Start with https://, and leave out any user name, password, ?, or #.`;
    const href = u.href.replace(/\/$/, "");
    const wrong = proxy === null ? null : proxyProblem(proxy);
    if (wrong !== null) return wrong;
    // Once for TCP and once for UDP is fine: they can have different priorities. So is with and
    // without a proxy.
    if (seen.some((s) => s.href === href && s.proxy === proxy && (s.transport === null || transport === null || s.transport === transport))) {
      return t`${{ address: url }} is listed more than once. Repeat an address only with different proxies (or with and without one), or once for TCP and once for UDP without a proxy.`;
    }
    seen.push({ href, transport, proxy });
  }
  if (some.length > MOST_ADDRESSES) return t`Enter at most ${MOST_ADDRESSES} addresses.`;
  return null;
}

/** What is set for an address, such as "priority 1, UDP only"; empty for nothing. */
export function addressNotes({ priority, transport, proxy }: MediaAddress): string[] {
  const notes = [];
  if (priority !== null) notes.push(t`priority ${priority}`);
  if (transport === "tcp") notes.push(t`TCP only`);
  if (transport === "udp") notes.push(t`UDP only`);
  if (proxy) notes.push(proxyChoice(proxy) === "system" ? t`through the system proxy` : t`through ${{ proxy: proxy.replace(/\/$/, "") }}`);
  return notes;
}
