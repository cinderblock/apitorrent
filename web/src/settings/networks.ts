// The network interfaces torrent traffic may use: what's wrong with the setting, and what
// their state means, in words. No React here.

import { t } from "@lingui/core/macro";

import type { NetworkChoice } from "../api/generated/NetworkChoice";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { NetworkSettings } from "../api/generated/NetworkSettings";
import type { NetworkStatus } from "../api/generated/NetworkStatus";
import { reachSummary } from "../components/reachability";
import { listAnd } from "../i18n/list";

/** An interface to add. Without a name it can't be saved, so a list never passes for "any
    interface" (no list) by accident. */
export function newChoice(name = ""): NetworkChoice {
  return { interface: name, backup: false, dns: [], peerPort: 0 };
}

const IPV4 = /^(25[0-5]|2[0-4]\d|1?\d?\d)(\.(25[0-5]|2[0-4]\d|1?\d?\d)){3}$/;

function isAddress(text: string): boolean {
  return IPV4.test(text) || (text.includes(":") && URL.canParse(`http://[${text}]/`));
}

/** What has to be fixed before the setting can be saved, as the daemon would say. */
export function networkProblem(s: NetworkSettings): string | null {
  const names = new Set<string>();
  for (const c of s.interfaces) {
    const name = c.interface.trim();
    if (name === "") return t`Choose a network interface or type its name, or remove the empty one.`;
    if (names.has(name)) return t`${name} is in the list of network interfaces twice.`;
    names.add(name);
    const bad = c.dns.find((d) => !isAddress(d));
    if (bad !== undefined) return t`Enter DNS servers as IP addresses. "${bad}" is not an IP address.`;
  }
  return null;
}

/** The setting as it is sent. */
export function trimNetworks(s: NetworkSettings): NetworkSettings {
  return { ...s, interfaces: s.interfaces.map((c) => ({ ...c, interface: c.interface.trim() })) };
}

/** The interfaces to offer for the list: those with an address that aren't in it yet. */
export function offered(all: readonly NetworkInterface[], listed: readonly NetworkChoice[]): NetworkInterface[] {
  return all.filter((i) => i.up && i.addresses.length > 0 && !listed.some((c) => c.interface === i.name));
}

const works = (s: NetworkStatus) => s.state === "up" && s.problem === null;

/** What's wrong with one interface, in a few words. */
function wrong(s: NetworkStatus): string {
  const name = s.interface;
  switch (s.state) {
    case "missing":
      return t`${name} not found`;
    case "off":
      return t`${name} is down`;
    case "noAddress":
      return t`${name} has no IP address`;
    case "up":
      return t`${name} can't open the peer port`;
  }
}

/** For the status bar: that torrents are stopped, or run on less than was asked for; null
    when all is well. */
export function networkShort(all: readonly NetworkStatus[]): string | null {
  const used = all.filter((s) => s.inUse);
  const broken = used.filter((s) => !works(s));
  if (all.length === 0 || (broken.length === 0 && used.every((s) => !s.backup))) return null;
  if (!all.some((s) => s.inUse && s.state === "up")) {
    if (all.length > 1) return t`Stopped: no network interface can be used`;
    return t`Stopped: ${{ why: wrong(all[0]!) }}`;
  }
  const backup = used.find((s) => s.backup && works(s));
  if (backup) return t`On the backup, ${{ name: backup.interface }}`;
  return listAnd(broken.map(wrong));
}

/** How the whole list is doing, in a sentence; null when there is nothing to say. */
export function networkSummary(all: readonly NetworkStatus[]): { text: string; problem: boolean } | null {
  if (all.length === 0) return null;
  const up = all.filter((s) => s.inUse && s.state === "up");
  if (up.length === 0) {
    const text =
      all.length > 1
        ? t`Torrents are stopped because none of these interfaces can be used now. They resume by themselves when one is available again.`
        : stoppedSentence(all[0]!);
    return { text, problem: true };
  }
  const names = listAnd(up.map((s) => s.interface));
  if (up.every((s) => s.backup)) return { text: t`No main interface can be used, so torrents are using the backup, ${names}.`, problem: true };
  return { text: t`Torrent traffic uses ${names}.`, problem: false };
}

function stoppedSentence(s: NetworkStatus): string {
  const name = s.interface;
  switch (s.state) {
    case "missing":
      return t`Torrents are stopped because this server has no network interface named ${name} now. They resume by themselves when it is available.`;
    case "off":
      return t`Torrents are stopped because ${name} is down. They resume by themselves when it is up again.`;
    default:
      return t`Torrents are stopped because ${name} has no IP address. They resume by themselves when it has one again.`;
  }
}

/** One interface beside its name: its addresses, or why it can't be used. `known`: what the
    server says there is, for one that isn't saved yet. */
export function stateWords(name: string, status: NetworkStatus | undefined, known: readonly NetworkInterface[]): { text: string; problem: boolean } | null {
  if (status) {
    switch (status.state) {
      case "missing":
        return { text: t`Not found`, problem: true };
      case "off":
        return { text: t({ message: "Down", context: "network interface isn't up" }), problem: true };
      case "noAddress":
        return { text: t`No IP address`, problem: true };
      case "up":
        return { text: [status.ipv4, status.ipv6].filter((a) => a !== null).join(", "), problem: false };
    }
  }
  const found = known.find((i) => i.name === name);
  if (!found) return name === "" || known.length === 0 ? null : { text: t`Not found`, problem: true };
  if (!found.up) return { text: t({ message: "Down", context: "network interface isn't up" }), problem: true };
  if (found.addresses.length === 0) return { text: t`No IP address`, problem: true };
  return { text: found.addresses.join(", "), problem: false };
}

/** What else there is to say about an interface that is up. */
export function interfaceLines(s: NetworkStatus): { text: string[]; problem: string | null } {
  if (s.state !== "up") return { text: [], problem: null };
  const name = s.interface;
  if (!s.inUse) return { text: [t`On standby: torrents use it only while no main interface can be used.`], problem: null };
  const text: string[] = [];
  let problem: string | null = null;
  if (s.problem !== null) {
    const why = s.problem;
    problem = t`${name} is up, but the peer port can't be opened on it: ${why}. apitorrent keeps trying.`;
  } else {
    const peerPort = s.peerPort;
    const reach = reachSummary(s.reachability);
    text.push(reach ? t`Peer port ${peerPort}: ${{ state: reach.text }}.` : t`Peer port ${peerPort}.`);
  }
  if (s.ipv6 === null) text.push(t`${name} has no IPv6 address, so torrents use only IPv4 on it.`);
  if (s.ipv4 === null) text.push(t`${name} has no IPv4 address, so torrents use only IPv6 on it.`);
  if (s.dns.length > 0) {
    const servers = s.dns.join(", ");
    text.push(t`DNS lookups on ${name} go to ${servers}.`);
  } else {
    problem ??= t`No DNS server can be used through ${name}, so trackers can't be found by name. Enter a DNS server's IP address in this interface's settings.`;
  }
  return { text, problem };
}
