import type { FamilyReachability } from "../api/generated/FamilyReachability";
import type { PortCheckResponse } from "../api/generated/PortCheckResponse";
import type { PortCheckService } from "../api/generated/PortCheckService";
import type { PortForwardStatus } from "../api/generated/PortForwardStatus";
import type { PortReachability } from "../api/generated/PortReachability";
import type { Reachability } from "../api/generated/Reachability";

export type ReachTone = "ok" | "warn" | "muted";
export type ReachProtocol = "TCP" | "uTP" | "DHT";

export interface ReachPortRow {
  protocol: ReachProtocol;
  port: number | null;
  status: string;
  tone: ReachTone;
  notes: string[];
}

export interface ReachFamilySection {
  label: "IPv4" | "IPv6";
  address: string | null;
  doubleNatWarning: string | null;
  rows: ReachPortRow[];
}

export interface PortForwardView {
  status: string;
  tone: ReachTone;
  note: string | null;
}

/** The public services that connect back to the peer port, by the host the user knows. */
export const PORT_CHECKERS: { service: PortCheckService; host: string }[] = [
  { service: "transmission", host: "portcheck.transmissionbt.com" },
  { service: "ifconfig", host: "ifconfig.co" },
];

export function checkerHost(service: PortCheckService): string {
  return PORT_CHECKERS.find((c) => c.service === service)?.host ?? service;
}

/**
 * One phrase for the peer port as a whole: open when TCP has seen an incoming connection
 * (or a port check got through) on any family, closed when a port check couldn't connect,
 * probably closed when one has waited long enough without, else not yet known. Null when
 * it listens on no family (nothing to say).
 */
export function reachSummary(r: Reachability): { text: string; tone: ReachTone } | null {
  const tcp = [r.ipv4.tcp, r.ipv6.tcp].filter((p): p is PortReachability => p !== null);
  if (tcp.length === 0) return null;
  if (tcp.some((p) => p.state === "open")) return { text: "open", tone: "ok" };
  if (tcp.some((p) => p.state === "closed")) return { text: "closed", tone: "warn" };
  if (tcp.some((p) => p.state === "probablyClosed")) return { text: "probably closed", tone: "warn" };
  return { text: "not confirmed yet", tone: "muted" };
}

/** What a port check found, one phrase per family it asked over: "IPv4 open, IPv6: <why>". */
export function checkSummary(service: PortCheckService, r: PortCheckResponse): string {
  const parts = (
    [
      ["IPv4", r.ipv4],
      ["IPv6", r.ipv6],
    ] as const
  ).flatMap(([label, a]) => {
    if (!a) return [];
    if (a.open === true) return [`${label} open`];
    if (a.open === false) return [`${label} closed`];
    return [`${label} not checked (${a.error ?? "no answer"})`];
  });
  return `${checkerHost(service)}: ${parts.join(", ")}`;
}

/** "just now", "4 min ago", "2 h ago", "3 days ago". */
export function ago(ms: number, now: number): string {
  const minutes = Math.floor(Math.max(0, now - ms) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.floor(hours / 24)} days ago`;
}

const PROTOCOLS: readonly { protocol: ReachProtocol; key: "tcp" | "utp" | "dht" }[] = [
  { protocol: "TCP", key: "tcp" },
  { protocol: "uTP", key: "utp" },
  { protocol: "DHT", key: "dht" },
];

function portRow(protocol: ReachProtocol, p: PortReachability | null, now: number): ReachPortRow {
  if (!p) {
    return { protocol, port: null, status: "not listening", tone: "muted", notes: [] };
  }
  const checkNote =
    p.check && `${checkerHost(p.check.service)} ${p.check.open ? "got through" : "couldn't connect"} (${ago(p.check.at, now)})`;
  switch (p.state) {
    case "open": {
      const notes = [
        p.lastIncoming === null ? null : `last incoming ${ago(p.lastIncoming, now)}`,
        p.check?.open ? checkNote : null,
      ].filter((s): s is string => s !== null);
      return { protocol, port: p.port, status: "open", tone: "ok", notes };
    }
    case "closed":
      return {
        protocol,
        port: p.port,
        status: "closed",
        tone: "warn",
        notes: [checkNote, "no incoming since"].filter((s): s is string => s !== null),
      };
    case "probablyClosed":
      return {
        protocol,
        port: p.port,
        status: "probably closed",
        tone: "warn",
        notes: ["no incoming for 30+ min after announce"],
      };
    case "waiting":
      return {
        protocol,
        port: p.port,
        status: "waiting",
        tone: "muted",
        notes: [p.waitingSince === null ? "waiting for tracker or DHT announce" : "no incoming yet"],
      };
  }
}

function doubleNatMessage(f: FamilyReachability): string | null {
  if (!f.doubleNat || !f.fromRouter) return null;
  return f.externalIp
    ? `Router reports ${f.fromRouter}, not ${f.externalIp}: another NAT (often the internet provider's) sits in front, so a router port forward can't open the port.`
    : `Router reports ${f.fromRouter}, which isn't a public address: another NAT (often the internet provider's) sits in front, so a router port forward can't open the port.`;
}

function hasFamilyInfo(f: FamilyReachability): boolean {
  return f.externalIp !== null || (f.doubleNat && f.fromRouter !== null) || f.tcp !== null || f.utp !== null || f.dht !== null;
}

/**
 * Structured sections for the peer-port tooltip, IPv4 first. Any protocol active on either
 * family gets a row in each active family, so a family that isn't listening on TCP/uTP shows
 * that explicitly instead of silently omitting the row.
 */
export function reachSections(r: Reachability, now: number): ReachFamilySection[] {
  const activeProtocols = PROTOCOLS.filter(({ key }) => r.ipv4[key] !== null || r.ipv6[key] !== null);
  const families: readonly ["IPv4" | "IPv6", FamilyReachability][] = [
    ["IPv4", r.ipv4],
    ["IPv6", r.ipv6],
  ];
  return families
    .filter(([, f]) => hasFamilyInfo(f))
    .map(([label, f]) => ({
      label,
      address: f.externalIp,
      doubleNatWarning: doubleNatMessage(f),
      rows: activeProtocols.map(({ protocol, key }) => portRow(protocol, f[key], now)),
    }));
}

export function portForwardDetail(pf: PortForwardStatus): PortForwardView {
  if (pf.method === "upnp") return { status: "UPnP", tone: "ok", note: null };
  if (pf.method === "natPmp") return { status: "NAT-PMP", tone: "ok", note: null };
  return { status: "not forwarded", tone: "muted", note: pf.error };
}
