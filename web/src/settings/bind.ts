// The network interface torrent traffic is bound to: what's wrong with the setting, and what
// its state means, in words. No React here.

import { t } from "@lingui/core/macro";

import type { BindSettings } from "../api/generated/BindSettings";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { NetworkStatus } from "../api/generated/NetworkStatus";

/** The setting while "Another interface" is picked and nothing is typed yet. It can't be
    saved, so it never passes for "any interface" (an empty name). */
export const UNNAMED = " ";

const IPV4 = /^(25[0-5]|2[0-4]\d|1?\d?\d)(\.(25[0-5]|2[0-4]\d|1?\d?\d)){3}$/;

function isAddress(text: string): boolean {
  return IPV4.test(text) || (text.includes(":") && URL.canParse(`http://[${text}]/`));
}

/** What has to be fixed before the setting can be saved, as the daemon would say. */
export function bindProblem(b: BindSettings): string | null {
  if (b.interface !== "" && b.interface.trim() === "") return t`Type the network interface's name, or pick another.`;
  const bad = b.dns.find((d) => !isAddress(d));
  if (bad !== undefined) return t`DNS servers are given by IP address, and "${bad}" isn't one.`;
  return null;
}

/** Why torrents are stopped, in a few words; null while they aren't. */
export function stoppedShort(s: NetworkStatus): string | null {
  const name = s.interface;
  switch (s.state) {
    case "up":
      return s.problem === null ? null : t`Peer port can't open on ${name}`;
    case "missing":
      return t`Stopped: no interface ${name}`;
    case "off":
      return t`Stopped: ${name} is down`;
    case "noAddress":
      return t`Stopped: ${name} has no address`;
  }
}

/** How the interface is doing, in sentences: what's wrong, if anything, and what's used. */
export function bindLines(s: NetworkStatus): { text: string[]; problem: string | null } {
  const name = s.interface;
  switch (s.state) {
    case "missing":
      return { text: [], problem: t`Torrents are stopped: this server has no network interface called ${name} now. They continue when it appears.` };
    case "off":
      return { text: [], problem: t`Torrents are stopped: ${name} is down. They continue when it is back.` };
    case "noAddress":
      return { text: [], problem: t`Torrents are stopped: ${name} has no IP address. They continue when it gets one.` };
    case "up":
      break;
  }
  const text: string[] = [];
  let problem: string | null = null;
  if (s.problem !== null) {
    const why = s.problem;
    problem = t`${name} is up, but the peer port can't be opened on it: ${why}. apitorrent keeps trying.`;
  }
  const addresses = [s.ipv4, s.ipv6].filter((a) => a !== null).join(", ");
  text.push(t`Torrent traffic uses ${name}, from ${addresses}.`);
  if (s.ipv6 === null) text.push(t`${name} has no IPv6 address, so torrents use IPv4 only.`);
  if (s.ipv4 === null) text.push(t`${name} has no IPv4 address, so torrents use IPv6 only.`);
  if (s.dns.length > 0) {
    const servers = s.dns.join(", ");
    text.push(t`Names are looked up through it, by ${servers}.`);
  } else {
    problem ??= t`There is no DNS server to ask through ${name}, so trackers can't be found by name. Enter one above.`;
  }
  return { text, problem };
}

/** The interfaces to offer: those with an address, and the one set now whatever its state. */
export function offered(all: readonly NetworkInterface[], current: string): NetworkInterface[] {
  return all.filter((i) => i.name === current || (i.up && i.addresses.length > 0));
}
