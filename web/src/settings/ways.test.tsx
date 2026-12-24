import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import type { I2pSettings } from "../api/generated/I2pSettings";
import type { RouterWay } from "../api/generated/RouterWay";
import { i2pProblem, routerWayFor } from "./i2p";
import { ProxyWayFields, RouterWayFields } from "./WayFields";
import { newRouterProxy, proxyWayFor, proxyWayProblem, routerWayProblem } from "./ways";

const INTERFACES = [
  { name: "eth0", up: true, addresses: ["10.1.1.5"] },
  { name: "wg0", up: true, addresses: ["10.2.0.2"] },
  { name: "tun9", up: false, addresses: [] },
];
const own = (name: string | null, proxy?: string): RouterWay => ({ via: "own", interface: name, proxy: proxy === undefined ? null : { ...newRouterProxy(), host: proxy } });

describe("the ways to the proxy and the I2P router", () => {
  test("are checked like the server does", () => {
    for (const way of [{ via: "asTorrents" }, { via: "direct" }] as const) {
      expect(proxyWayProblem(way)).toBeNull();
      expect(routerWayProblem(way)).toBeNull();
    }
    expect(proxyWayProblem({ via: "own", interface: " " })).toContain("Choose a network interface");
    expect(proxyWayProblem({ via: "own", interface: "wg0" })).toBeNull();
    expect(routerWayProblem(own(null))).toContain("or both");
    expect(routerWayProblem(own(" "))).toContain("Choose a network interface");
    expect(routerWayProblem(own(null, " "))).toContain("host");
    expect(routerWayProblem(own("wg0"))).toBeNull();
    expect(routerWayProblem(own(null, "proxy.example"))).toBeNull();
  });

  test("one left unfinished where it isn't used doesn't stop the rest", () => {
    const i2p: I2pSettings = { enabled: true, host: "10.0.0.2", port: 7656, way: own(null), tunnelLength: 3, tunnelCount: 3 };
    expect(i2pProblem(i2p)).not.toBeNull();
    for (const hidden of [
      { ...i2p, enabled: false },
      { ...i2p, host: "127.0.0.1" },
    ]) {
      expect(i2pProblem(hidden)).toBeNull();
      expect(routerWayFor(hidden)).toEqual({ via: "asTorrents" });
    }
    // One that is complete is kept for when it is used again.
    expect(routerWayFor({ ...i2p, enabled: false, way: own(" wg0 ") })).toEqual(own("wg0"));
    expect(proxyWayFor({ type: "none", way: { via: "own", interface: "" } })).toEqual({ via: "asTorrents" });
    expect(proxyWayFor({ type: "none", way: { via: "own", interface: "wg0 " } })).toEqual({ via: "own", interface: "wg0" });
  });

  test("offer the interfaces that are up", () => {
    const html = renderToStaticMarkup(<ProxyWayFields value={{ via: "own", interface: "wg0" }} interfaces={INTERFACES} onChange={() => {}} />);
    expect(html).toContain("eth0");
    expect(html).not.toContain("tun9");
    expect(html).not.toContain("Any interface");
    expect(html).toMatch(/aria-pressed="true"[^>]*><strong>wg0/);
    // Its fields are only there for "Its own".
    expect(renderToStaticMarkup(<ProxyWayFields value={{ via: "direct" }} interfaces={INTERFACES} onChange={() => {}} />)).not.toContain("eth0");
  });

  test("the router may have a proxy of its own", () => {
    const html = (way: RouterWay) => renderToStaticMarkup(<RouterWayFields value={way} interfaces={INTERFACES} onChange={() => {}} />);
    expect(html(own(null))).toMatch(/aria-pressed="true"[^>]*><strong>Any interface/);
    expect(html(own(null))).not.toContain("s-i2p-proxy-host");
    expect(html(own("wg0", "proxy.example"))).toContain('value="proxy.example"');
  });
});
