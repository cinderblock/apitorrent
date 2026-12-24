// The picture of which way each kind of traffic goes: where its boxes and lines are, and what
// they say. The daemon works out the ways themselves. No React here.

import { t } from "@lingui/core/macro";

import { forwardArrow } from "../i18n/direction";
import type { NetworkOverview } from "../api/generated/NetworkOverview";
import type { NetworkRoutes } from "../api/generated/NetworkRoutes";
import type { NetworkState } from "../api/generated/NetworkState";
import type { RoutePath } from "../api/generated/RoutePath";
import type { RouteStop } from "../api/generated/RouteStop";
import type { Settings } from "../api/generated/Settings";
import type { Traffic } from "../api/generated/Traffic";
import { listAnd } from "../i18n/list";
import type { CardId } from "./cards";

const TRAFFIC: readonly Traffic[] = ["peers", "trackers", "links", "requests", "incoming", "i2p", "web", "updates"];

/** What a line says about the connections it stands for. */
export type LineKind =
  /** Kept to a network interface from the settings. */
  | "kept"
  /** Not kept to one. */
  | "any"
  | "broken"
  /** Between an I2P router and I2P: not apitorrent's to choose. */
  | "router"
  /** It never leaves the server. */
  | "inside";

export type NodeId = `t:${Traffic}` | `s:${number}`;

/** A box. Columns and rows count from 0; rows can be in between. */
export type RouteNode = { id: NodeId; column: number; row: number };

export type RouteLine = {
  from: NodeId;
  to: NodeId;
  kind: LineKind;
  /** What goes over it. */
  traffic: Traffic[];
  /** How far from the middle of each box it starts and ends, in rows. */
  leaves: number;
  arrives: number;
};

export type Picture = { nodes: RouteNode[]; lines: RouteLine[]; columns: ColumnKind[]; rows: number };

type ColumnKind = "traffic" | "through" | "interface" | "end";

export function columnTitle(kind: ColumnKind): string {
  switch (kind) {
    case "traffic":
      return t`In apitorrent`;
    case "through":
      return t`Goes through`;
    case "interface":
      return t`Network interface`;
    case "end":
      return t`Reaches`;
  }
}

function columnOf(stop: RouteStop): ColumnKind {
  switch (stop.kind) {
    case "proxy":
      return "through";
    case "router":
      return stop.here ? "through" : "end";
    case "interface":
      return "interface";
    default:
      return "end";
  }
}

/** The line that leads to stop `at` of a path. */
export function hopKind(routes: NetworkRoutes, path: RoutePath, at: number): LineKind {
  if (path.problem && at >= path.problem.at) return "broken";
  const before = at > 0 ? routes.stops[path.stops[at - 1]!] : undefined;
  if (before?.kind === "router") return "router";
  if (!path.stops.some((s) => routes.stops[s]?.kind === "interface")) return "inside";
  return path.bound ? "kept" : "any";
}

/** Rows for boxes that would like to be at `wanted`, in that order, at least one apart. */
function spread(wanted: readonly number[], rows: number): number[] {
  const at: number[] = [];
  for (const w of wanted) at.push(Math.max(w, (at.at(-1) ?? -1) + 1));
  let limit = Math.max(rows - 1, wanted.length - 1);
  for (let i = at.length - 1; i >= 0; i--) {
    at[i] = Math.min(at[i]!, limit);
    limit = at[i]! - 1;
  }
  return at;
}

const mean = (n: readonly number[]) => n.reduce((a, b) => a + b, 0) / n.length;

/** Lines that share a side of a box leave it this far apart at most, and fill this much of it. */
const APART = 0.17;
const SIDE = 0.5;

export function picture(routes: NetworkRoutes): Picture {
  const shown = TRAFFIC.filter((k) => routes.paths.some((p) => p.traffic === k) || routes.off.some((o) => o.traffic === k));
  const rowOf = new Map(shown.map((k, i) => [k, i]));
  const columns = (["traffic", "through", "interface", "end"] as const).filter((c) => c === "traffic" || routes.stops.some((s) => columnOf(s) === c));
  const nodes: RouteNode[] = shown.map((k, row) => ({ id: `t:${k}`, column: 0, row }));
  let rows = shown.length;
  for (const [column, kind] of columns.entries()) {
    if (kind === "traffic") continue;
    const here = routes.stops
      .map((stop, i) => ({ stop, i }))
      .filter(({ stop }) => columnOf(stop) === kind)
      .map(({ i }) => {
        const users = new Set(routes.paths.filter((p) => p.stops.includes(i)).map((p) => rowOf.get(p.traffic)!));
        return { i, row: users.size > 0 ? mean([...users]) : 0 };
      })
      .sort((a, b) => a.row - b.row || a.i - b.i);
    spread(here.map((h) => h.row), shown.length).forEach((row, n) => nodes.push({ id: `s:${here[n]!.i}`, column, row }));
    rows = Math.max(rows, here.length);
  }

  const lines = new Map<string, RouteLine>();
  for (const path of routes.paths) {
    let from: NodeId = `t:${path.traffic}`;
    path.stops.forEach((stop, at) => {
      const to: NodeId = `s:${stop}`;
      const kind = hopKind(routes, path, at);
      const key = `${from}>${to}>${kind}`;
      const line = lines.get(key) ?? { from, to, kind, traffic: [], leaves: 0, arrives: 0 };
      if (!line.traffic.includes(path.traffic)) line.traffic.push(path.traffic);
      lines.set(key, line);
      from = to;
    });
  }
  const all = [...lines.values()];
  const row = new Map(nodes.map((n) => [n.id, n.row]));
  for (const n of nodes) {
    // In the order of what is at the other end, so that they don't cross.
    const side = (mine: "from" | "to", other: "from" | "to", set: (l: RouteLine, by: number) => void) => {
      const here = all.filter((l) => l[mine] === n.id).sort((a, b) => row.get(a[other])! - row.get(b[other])!);
      const step = Math.min(APART, SIDE / here.length);
      here.forEach((l, i) => set(l, (i - (here.length - 1) / 2) * step));
    };
    side("from", "to", (l, by) => (l.leaves = by));
    side("to", "from", (l, by) => (l.arrives = by));
  }
  return { nodes, lines: all, columns, rows };
}

/** The kinds of traffic that pass a box. */
export function trafficAt(routes: NetworkRoutes, id: NodeId): Traffic[] {
  if (id.startsWith("t:")) return [id.slice(2) as Traffic];
  const stop = Number(id.slice(2));
  return TRAFFIC.filter((k) => routes.paths.some((p) => p.traffic === k && p.stops.includes(stop)));
}

/** Whether something can't get to a box, or past it. */
export function stopsAt(routes: NetworkRoutes, id: NodeId): boolean {
  return routes.paths.some((p) => p.problem && id === `s:${p.stops[p.problem.at]}`);
}

// Words

export function trafficTitle(k: Traffic): string {
  switch (k) {
    case "peers":
      return t({ message: "Peers", context: "kind of traffic" });
    case "trackers":
      return t({ message: "Trackers", context: "kind of traffic" });
    case "links":
      return t`Links and Usenet`;
    case "requests":
      return t`Feeds and plugins`;
    case "incoming":
      return t`Incoming peers`;
    case "i2p":
      return t`I2P torrents`;
    case "web":
      return t`Web UI`;
    case "updates":
      return t`Update checks`;
  }
}

/** What else is in it, under the title. */
export function trafficMore(k: Traffic): string | null {
  switch (k) {
    case "peers":
      return t`and web seeds`;
    case "requests":
      return t`plus the blocklist`;
    case "incoming":
      return t`and the DHT`;
    case "web":
      return t`and the API`;
    default:
      return null;
  }
}

export function trafficAbout(k: Traffic): string {
  switch (k) {
    case "peers":
      return t`Connections that apitorrent makes to peers, and downloads from web seeds.`;
    case "trackers":
      return t`Announces to trackers, and the peers they answer with.`;
    case "links":
      return t`Files downloaded from links and Usenet, and torrents added by a link to a .torrent file.`;
    case "requests":
      return t`Feeds, what plugins fetch and email, the blocklist, and the country database. Services on your own network are reached directly.`;
    case "incoming":
      return t`Peers that connect to you, the DHT, and local peer discovery.`;
    case "i2p":
      return t`Everything that torrents on I2P send and receive.`;
    case "web":
      return t`This page, other browsers, apps, and programs that use the API.`;
    case "updates":
      return t`Checks for a new version of apitorrent. They never carry anything about your torrents.`;
  }
}

/** Why a kind of traffic goes nowhere; null when it goes somewhere. */
export function offWords(routes: NetworkRoutes, k: Traffic): string | null {
  switch (routes.off.find((o) => o.traffic === k)?.why) {
    case "forceProxy":
      return t`Off, because force proxy is on and a proxy can't carry it.`;
    case "turnedOff":
      return t`Turned off in the settings below.`;
    default:
      return null;
  }
}

export function stopTitle(s: RouteStop): string {
  switch (s.kind) {
    case "proxy":
      return s.forI2p ? t`Proxy for I2P` : t`Proxy`;
    case "interface":
      return s.name ?? t`Any interface`;
    case "router":
      return t`I2P router`;
    case "internet":
      return t`Internet`;
    case "i2p":
      return t`I2P network`;
    case "browser":
      return t`Browsers`;
  }
}

function stateWords(state: NetworkState): string | null {
  switch (state) {
    case "missing":
      return t`Not found`;
    case "off":
      return t({ message: "Down", context: "network interface isn't up" });
    case "noAddress":
      return t`No IP address`;
    case "up":
      return null;
  }
}

/** What's wrong with a stop itself, in a word or two. */
export function stopProblem(s: RouteStop): string | null {
  if (s.kind === "interface") return stateWords(s.state);
  if (s.kind === "proxy" && s.reached === false) return t`Can't connect`;
  return null;
}

export function stopAbout(s: RouteStop): string {
  switch (s.kind) {
    case "proxy":
      return s.forI2p ? t`A proxy only for the connection to the I2P router.` : t`The proxy from the settings below. It passes connections on to where they are going.`;
    case "interface":
      if (s.name === null) return t`The server's operating system picks the interface, as it does for any other program.`;
      return s.backup ? t`A network interface chosen as a backup.` : t`A network interface of this server.`;
    case "router":
      return s.here ? t`The I2P router on this server. How it connects to I2P is set in the router, not in apitorrent.` : t`The I2P router on another computer. How it connects to I2P is set there. The connection to it isn't encrypted.`;
    case "internet":
      return t`Peers, trackers, and websites.`;
    case "i2p":
      return t`Peers and trackers on I2P. They see an I2P address instead of your IP address.`;
    case "browser":
      return t`Whoever opens the web UI, and programs that use the API.`;
  }
}

export function kindWords(kind: LineKind): string {
  switch (kind) {
    case "kept":
      return t`Only over interfaces you chose`;
    case "any":
      return t`Over any interface`;
    case "broken":
      return t`Can't connect`;
    case "router":
      return t`Set in the I2P router`;
    case "inside":
      return t`Stays on this server`;
  }
}

/** A host and port, as they are typed. */
export function hostPort(host: string, port: number): string {
  return host.includes(":") && !host.startsWith("[") ? `[${host}]:${port}` : `${host}:${port}`;
}

/** Whether a host is an address on a home or office network. */
function isPrivate(host: string): boolean {
  const h = host.replace(/^\[|\]$/g, "").toLowerCase();
  return /^(10\.|192\.168\.|169\.254\.|172\.(1[6-9]|2\d|3[01])\.)[\d.]+$/.test(h) || /^f[cde][0-9a-f]{2}:/.test(h) || /\.(local|lan|home|internal|home\.arpa)$/.test(h);
}

/** Why a path doesn't work and what helps, in sentences. */
function why(routes: NetworkRoutes, path: RoutePath): string {
  const problem = path.problem!;
  const stop = routes.stops[path.stops[problem.at]!]!;
  switch (problem.why) {
    case "interfaceDown": {
      const name = stopTitle(stop);
      const state = stop.kind === "interface" ? stop.state : "off";
      if (state === "missing") return t`The server has no network interface named ${name}. Traffic waits until it comes back.`;
      if (state === "noAddress") return t`${name} has no IP address. Traffic waits until it has one.`;
      return t`${name} is down. Traffic waits until it is up again.`;
    }
    case "onThisMachine": {
      const name = routes.stops.filter((s, i) => s.kind === "interface" && path.stops.includes(i)).map(stopTitle)[0] ?? "";
      return stop.kind === "proxy" && stop.forI2p
        ? t`The proxy is on this server, so it can't be reached over ${name}. Under I2P, choose "Any interface" for the connection to the router.`
        : t`The proxy is on this server, so it can't be reached over ${name}. Under Proxy, choose "Direct" for the connection to the proxy.`;
    }
    case "torrentsWait":
      return t`The network interfaces chosen for torrents are down. Traffic waits until one is up, even if the proxy can still be reached.`;
    case "unreachable": {
      if (stop.kind !== "proxy" && stop.kind !== "router") return problem.detail ?? kindWords("broken");
      const where = hostPort(stop.host, stop.port);
      const what =
        stop.kind === "proxy"
          ? problem.detail
            ? t`The proxy at ${where} can't be used: ${{ reason: problem.detail }}.`
            : t`The proxy at ${where} can't be used.`
          : problem.detail
            ? t`The I2P router at ${where} can't be used: ${{ reason: problem.detail }}.`
            : t`The I2P router at ${where} can't be used.`;
      // The usual reason: a VPN doesn't lead home.
      if (!path.bound || stop.here || !isPrivate(stop.host)) return what;
      const advice =
        stop.kind === "router" || stop.forI2p
          ? t`That address is on your own network, which usually can't be reached through a VPN. Under I2P, you can choose another way for the connection to the router.`
          : t`That address is on your own network, which usually can't be reached through a VPN. Under Proxy, you can choose another way for the connection to the proxy.`;
      return `${what} ${advice}`;
    }
  }
}

/** Everything that doesn't work: what is affected, why, and the box it is about. The same reason
    comes once. */
export function problems(routes: NetworkRoutes): { traffic: string; text: string; at: NodeId }[] {
  const by = new Map<string, { of: Traffic[]; at: NodeId }>();
  for (const p of routes.paths) {
    if (!p.problem) continue;
    const text = why(routes, p);
    const same = by.get(text) ?? { of: [], at: `s:${p.stops[p.problem.at]!}` };
    if (!same.of.includes(p.traffic)) same.of.push(p.traffic);
    by.set(text, same);
  }
  return [...by].map(([text, { of, at }]) => ({ traffic: listAnd(of.map(trafficTitle)), text, at }));
}

/** The ways of one kind of traffic, each as its stops in order. */
export function waysOf(routes: NetworkRoutes, k: Traffic): { stops: { id: NodeId; stop: RouteStop; kind: LineKind }[] }[] {
  return routes.paths.filter((p) => p.traffic === k).map((p) => ({ stops: p.stops.map((s, at) => ({ id: `s:${s}` as const, stop: routes.stops[s]!, kind: hopKind(routes, p, at) })) }));
}

/** The whole way in words, for those who don't see the picture. */
export function wayWords(routes: NetworkRoutes, k: Traffic): string {
  const off = offWords(routes, k);
  if (off) return `${trafficTitle(k)}: ${off}`;
  const ways = waysOf(routes, k).map(({ stops }) => {
    const names = stops.map((s) => stopTitle(s.stop)).join(` ${forwardArrow()} `);
    return stops.some((s) => s.kind === "broken") ? `${names} (${kindWords("broken")})` : names;
  });
  return `${trafficTitle(k)}: ${ways.join("; ")}`;
}

/** Where a box's settings are: a card on this page, or another page. `chosen` are the network
    interfaces chosen for torrents. */
export function settingsOf(id: NodeId, routes: NetworkRoutes, chosen: readonly string[]): { card: CardId } | { page: string } | null {
  if (id.startsWith("t:")) {
    switch (id.slice(2) as Traffic) {
      case "peers":
        return { card: "card-connections" };
      case "trackers":
        return { card: "card-trackers" };
      case "links":
        return { page: "/settings/transfers" };
      case "requests":
        return { page: "/plugins" };
      case "incoming":
        return { card: "card-ports" };
      case "i2p":
        return { card: "card-i2p" };
      case "web":
        return { card: "card-web" };
      case "updates":
        return { page: "/settings/updates" };
    }
  }
  const stop = routes.stops[Number(id.slice(2))]!;
  switch (stop.kind) {
    case "proxy":
      return { card: stop.forI2p ? "card-i2p" : "card-proxy" };
    case "router":
      return { card: "card-i2p" };
    case "interface": {
      const over = trafficAt(routes, id);
      if (over.every((k) => k === "web")) return { card: "card-web" };
      if (stop.name === null || chosen.includes(stop.name)) return { card: "card-interfaces" };
      // One that only a proxy or the router has.
      return { card: over.every((k) => k === "i2p" || k === "web") ? "card-i2p" : "card-proxy" };
    }
    default:
      return null;
  }
}

/** An address of a box. With `href`, this browser can be expected to open it. */
export type Address = { text: string; what: string; href?: string };

const isLoopback = (host: string) => host === "localhost" || host === "[::1]" || host === "::1" || /^127\./.test(host);

/** The addresses of the web UI. Those of the server itself open only for a browser on it. */
export function webAddresses({ web, interfaces }: NetworkOverview, page: string): Address[] {
  if (!web) return [];
  const found = web.listening.flatMap((text) => {
    const [, host = text, port = ""] = /^(.*):(\d+)$/.exec(text) ?? [];
    const all = host === "[::]";
    if (!all && host !== "0.0.0.0") return [text];
    // It listens on all of them. Link-local ones need more than the address to open.
    const own = interfaces.filter((i) => i.up).flatMap((i) => i.addresses);
    return own.filter((a) => (all || !a.includes(":")) && !/^(fe80:|169\.254\.)/i.test(a)).map((a) => hostPort(a, Number(port)));
  });
  return [...new Set(found)].map((text) => {
    const opens = !isLoopback(text.replace(/:\d+$/, "")) || isLoopback(page);
    return { text, what: t`address`, ...(opens && { href: `${web.https ? "https" : "http"}://${text}/` }) };
  });
}

/** The addresses of a box, the most telling first. `page` is the host this page came from. */
export function addressesOf(stop: RouteStop, overview: NetworkOverview, i2p: readonly string[], page: string): Address[] {
  const ip = t`IP address`;
  switch (stop.kind) {
    case "proxy":
      return [{ text: hostPort(stop.host, stop.port), what: t`address` }];
    case "router":
      return [{ text: hostPort(stop.host, stop.port), what: t`address` }];
    case "interface":
      return stop.addresses.map((text) => ({ text, what: ip }));
    case "internet": {
      const seen = overview.server.filter((s) => s.inUse).flatMap((s) => [s.reachability.ipv4.externalIp, s.reachability.ipv6.externalIp]);
      return [...new Set(seen.filter((a) => a !== null))].map((text) => ({ text, what: ip }));
    }
    case "i2p":
      return i2p.map((text) => ({ text, what: t`I2P address` }));
    case "browser":
      return webAddresses(overview, page);
  }
}

/** Whether the draft would change the picture, which shows what is saved. */
export function waysChanged(draft: Settings, saved: Settings): boolean {
  return (["networks", "proxy", "i2p"] as const).some((k) => JSON.stringify(draft[k]) !== JSON.stringify(saved[k]));
}
