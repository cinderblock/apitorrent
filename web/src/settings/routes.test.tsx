import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import type { NetworkOverview } from "../api/generated/NetworkOverview";
import type { NetworkRoutes } from "../api/generated/NetworkRoutes";
import type { RoutePath } from "../api/generated/RoutePath";
import type { RouteStop } from "../api/generated/RouteStop";
import { hopKind, picture, problems, settingsOf, trafficAt, wayWords, webAddresses } from "./routes";
import { RoutesView } from "./RoutesCard";

const PROXY: RouteStop = { kind: "proxy", forI2p: false, protocol: "socks5", host: "nl.example", port: 1080, here: false, reached: true };
const WG: RouteStop = { kind: "interface", name: "wg0", state: "up", addresses: ["10.2.0.2", "fd00::2"], backup: false };
const ETH: RouteStop = { kind: "interface", name: "eth0", state: "up", addresses: ["10.1.1.5"], backup: false };
const ROUTER: RouteStop = { kind: "router", host: "192.168.1.9", port: 7656, here: false };
const NET: RouteStop = { kind: "internet" };

const path = (traffic: RoutePath["traffic"], stops: number[], more: Partial<RoutePath> = {}): RoutePath => ({ traffic, stops, bound: true, problem: null, ...more });

/** All of it over a VPN and a proxy, and a router at home that can't be reached that way. */
const ROUTES: NetworkRoutes = {
  stops: [PROXY, WG, NET, ROUTER, ETH, { kind: "browser" }, { kind: "interface", name: null, state: "up", addresses: [], backup: false }],
  paths: [
    path("peers", [0, 1, 2]),
    path("trackers", [0, 1, 2]),
    path("links", [0, 1, 2]),
    path("incoming", [1, 2]),
    path("i2p", [0, 1, 3], { problem: { at: 2, why: "unreachable", detail: "it timed out" } }),
    path("web", [4, 5], { bound: false }),
    path("updates", [6, 2], { bound: false }),
  ],
  off: [],
};
const OVERVIEW: NetworkOverview = {
  interfaces: [
    { name: "eth0", up: true, addresses: ["10.1.1.5", "fe80::1"] },
    { name: "wg0", up: true, addresses: ["10.2.0.2"] },
  ],
  server: [],
  spaces: [],
  web: { https: true, port: 8742, thisMachineOnly: false, interfaces: null, started: [], listening: ["127.0.0.1:8742", "10.1.1.5:8742"], problems: [], trial: null },
  routes: ROUTES,
};
const PAGE = { hostname: "seedbox.example", host: "seedbox.example", origin: "https://seedbox.example", protocol: "https:", pathname: "/settings/network" };
const show = (overview: NetworkOverview, unsaved = false) => renderToStaticMarkup(<RoutesView overview={overview} i2p={["a.b32.i2p"]} unsaved={unsaved} page={PAGE} />);

describe("the picture of the connections", () => {
  test("puts boxes in columns, without overlaps", () => {
    const p = picture(ROUTES);
    expect(p.columns).toEqual(["traffic", "through", "interface", "end"]);
    for (const a of p.nodes) {
      for (const b of p.nodes) if (a.id !== b.id && a.column === b.column) expect(Math.abs(a.row - b.row)).toBeGreaterThanOrEqual(1);
    }
    expect(Math.max(...p.nodes.map((n) => n.row))).toBeLessThanOrEqual(p.rows - 1);
    // Without a proxy or a router here, that column isn't there.
    expect(picture({ stops: [WG, NET], paths: [path("peers", [0, 1])], off: [] }).columns).toEqual(["traffic", "interface", "end"]);
  });

  test("has more rows when there are more stops than kinds of traffic", () => {
    const stops: RouteStop[] = [NET, ...["a", "b", "c"].map((name): RouteStop => ({ ...ETH, name }))];
    const p = picture({ stops, paths: [1, 2, 3].map((s) => path("peers", [s, 0])), off: [] });
    expect(p.rows).toBe(3);
    expect(p.nodes.filter((n) => n.column === 1).map((n) => n.row)).toEqual([0, 1, 2]);
  });

  test("draws a shared way once, and where it breaks", () => {
    const { lines } = picture(ROUTES);
    const through = lines.filter((l) => l.from === "s:0" && l.to === "s:1");
    expect(through).toHaveLength(1);
    expect(through[0]!.traffic).toEqual(["peers", "trackers", "links", "i2p"]);
    expect(lines.find((l) => l.to === "s:3")!.kind).toBe("broken");
    expect(lines.find((l) => l.from === "t:web")!.kind).toBe("any");
    // The router's own way out isn't ours, and a page opened on the server doesn't leave it.
    const here: NetworkRoutes = {
      stops: [{ ...ROUTER, here: true }, { kind: "i2p" }, { kind: "browser" }],
      paths: [path("i2p", [0, 1], { bound: false }), path("web", [2], { bound: false })],
      off: [],
    };
    const [i2p, web] = [here.paths[0]!, here.paths[1]!];
    expect([hopKind(here, i2p, 0), hopKind(here, i2p, 1), hopKind(here, web, 0)]).toEqual(["inside", "router", "inside"]);
  });

  test("says what is wrong once, and what helps", () => {
    const [only, ...rest] = problems(ROUTES);
    expect(rest).toEqual([]);
    expect(only!.traffic).toBe("I2P torrents");
    expect(only!.text).toContain("192.168.1.9:7656 can't be used: it timed out.");
    expect(only!.text).toContain("another way for the connection to the router");
    const down: NetworkRoutes = {
      ...ROUTES,
      stops: ROUTES.stops.map((s) => (s === WG ? { ...WG, state: "off" } : s)),
      paths: ROUTES.paths.map((p) => (p.stops.includes(1) ? { ...p, problem: { at: p.stops.indexOf(1), why: "interfaceDown", detail: null } } : p)),
    };
    expect(problems(down)).toEqual([{ traffic: "Peers, Trackers, Links and Usenet, Incoming peers, and I2P torrents", text: "wg0 is down. Traffic waits until it is up again.", at: "s:1" }]);
  });

  test("knows what passes a box, and where its settings are", () => {
    expect(trafficAt(ROUTES, "s:1")).toEqual(["peers", "trackers", "links", "incoming", "i2p"]);
    expect(settingsOf("s:1", ROUTES, ["wg0"])).toEqual({ card: "card-interfaces" });
    // Not chosen for torrents, so it is the proxy's own, or the router's.
    expect(settingsOf("s:1", ROUTES, [])).toEqual({ card: "card-proxy" });
    const router = { ...ROUTES, paths: ROUTES.paths.filter((p) => p.traffic === "i2p") };
    expect(settingsOf("s:1", router, [])).toEqual({ card: "card-i2p" });
    expect(settingsOf("s:4", ROUTES, [])).toEqual({ card: "card-web" });
    expect(settingsOf("t:requests", ROUTES, [])).toEqual({ page: "/plugins" });
    expect(settingsOf("s:2", ROUTES, [])).toBeNull();
  });

  test("opens addresses the browser can get to, and copies the others", () => {
    expect(webAddresses(OVERVIEW, "seedbox.example").map((a) => a.href)).toEqual([undefined, "https://10.1.1.5:8742/"]);
    expect(webAddresses(OVERVIEW, "localhost").map((a) => a.href)).toEqual(["https://127.0.0.1:8742/", "https://10.1.1.5:8742/"]);
    const all = { ...OVERVIEW, web: { ...OVERVIEW.web!, listening: ["0.0.0.0:80"] } };
    expect(webAddresses(all, "x").map((a) => a.text)).toEqual(["10.1.1.5:80", "10.2.0.2:80"]);
    const html = show(OVERVIEW);
    expect(html).toContain('aria-label="Copy nl.example:1080"');
    expect(html).toContain('href="https://seedbox.example/"');
  });

  test("is told to those who don't see it", () => {
    expect(wayWords(ROUTES, "peers")).toBe("Peers: Proxy → wg0 → Internet");
    expect(wayWords(ROUTES, "i2p")).toBe("I2P torrents: Proxy → wg0 → I2P router (Can't connect)");
    const off: NetworkRoutes = { ...ROUTES, paths: ROUTES.paths.filter((p) => p.traffic !== "incoming"), off: [{ traffic: "incoming", why: "forceProxy" }] };
    expect(wayWords(off, "incoming")).toContain("force proxy is on");
    expect(show({ ...OVERVIEW, routes: off })).toContain("force proxy is on");
  });

  test("shows a space of its own, and that it is what was saved", () => {
    expect(show(OVERVIEW)).not.toContain("Whose connections");
    expect(show({ ...OVERVIEW, spaces: [{ space: "family", networks: [], routes: ROUTES }] })).toContain("family");
    expect(show(OVERVIEW)).not.toContain("saved settings");
    expect(show(OVERVIEW, true)).toContain("saved settings");
  });
});
