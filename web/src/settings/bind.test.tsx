import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { BindSettings } from "../api/generated/BindSettings";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { NetworkStatus } from "../api/generated/NetworkStatus";
import { BindFields } from "./BindCard";
import { UNNAMED, bindLines, bindProblem, offered, stoppedShort } from "./bind";

const UP: NetworkStatus = { interface: "wg0", state: "up", ipv4: "10.2.0.2", ipv6: null, dns: ["10.2.0.1"], problem: null };
const WG0: NetworkInterface = { name: "wg0", up: true, addresses: ["10.2.0.2"] };
const ETH0: NetworkInterface = { name: "eth0", up: true, addresses: ["192.168.1.5", "2001:db8::5"] };
const VETH: NetworkInterface = { name: "veth12", up: true, addresses: [] };

describe("the interface in words", () => {
  test("says why torrents are stopped, and that they come back", () => {
    const down = (state: NetworkStatus["state"]) => ({ ...UP, state, ipv4: null, dns: [] });
    expect(stoppedShort(down("missing"))).toBe("Stopped: wg0 not found");
    expect(stoppedShort(down("off"))).toBe("Stopped: wg0 is down");
    expect(stoppedShort(down("noAddress"))).toBe("Stopped: wg0 has no IP address");
    expect(stoppedShort(UP)).toBeNull();
    for (const state of ["missing", "off", "noAddress"] as const) {
      const { text, problem } = bindLines(down(state));
      expect(text).toEqual([]);
      expect(problem).toStartWith("Torrents are stopped because ");
      expect(problem).toContain("They resume by themselves when it ");
    }
  });

  test("up: the addresses used, the family that isn't, and who looks names up", () => {
    expect(bindLines(UP)).toEqual({
      text: ["Torrent traffic uses wg0 (10.2.0.2).", "wg0 has no IPv6 address, so torrents use IPv4 only.", "DNS lookups go through wg0 too, to 10.2.0.1."],
      problem: null,
    });
    expect(bindLines({ ...UP, dns: [] }).problem).toContain("No DNS server can be used through wg0");
    const stuck = { ...UP, problem: "address in use" };
    expect(bindLines(stuck).problem).toContain("can't be opened on it: address in use.");
    expect(stoppedShort(stuck)).toBe("Can't open the peer port on wg0");
  });

  test("an unfinished name or a DNS server given by name can't be saved", () => {
    const bind = (name: string, ...dns: string[]): BindSettings => ({ interface: name, dns });
    expect(bindProblem(bind(""))).toBeNull();
    expect(bindProblem(bind("wg0", "10.2.0.1", "fd00::1"))).toBeNull();
    expect(bindProblem(bind(UNNAMED))).toContain("Type the network interface's name");
    for (const bad of ["dns.example", "10.2.0", "10.2.0.256", "fd00::1::2"]) {
      expect(bindProblem(bind("wg0", bad))).toContain(`"${bad}" is not an IP address`);
    }
  });

  test("offers what can be used, and what is set whatever its state", () => {
    const off = { ...WG0, up: false, addresses: [] };
    expect(offered([ETH0, off, VETH], "").map((i) => i.name)).toEqual(["eth0"]);
    expect(offered([ETH0, off, VETH], "wg0").map((i) => i.name)).toEqual(["eth0", "wg0"]);
  });
});

describe("the card", () => {
  const render = (value: BindSettings, savedName: string, interfaces: NetworkInterface[], status: NetworkStatus | null) =>
    renderToStaticMarkup(<BindFields value={value} savedName={savedName} onChange={() => {}} interfaces={interfaces} status={status} />);
  const picked = (html: string) => html.match(/s-choice picked.*?s-choice-label">(.*?)</)?.[1];

  test("unbound: only the choice", () => {
    const html = render({ interface: "", dns: [] }, "", [ETH0, WG0], null);
    expect(picked(html)).toBe("Any interface");
    expect(html).toContain("192.168.1.5, 2001:db8::5");
    expect(html).not.toContain("s-bind-dns");
    expect(html).not.toContain("s-bind-name");
  });

  test("bound: the DNS servers, the state, and what isn't covered", () => {
    const html = render({ interface: "wg0", dns: ["10.2.0.1"] }, "wg0", [ETH0, WG0], UP);
    expect(picked(html)).toBe("wg0");
    expect(html).toContain('value="10.2.0.1"');
    expect(html).toContain("Torrent traffic uses wg0 (10.2.0.2).");
    expect(html).toContain("update checks");
  });

  test("an interface that is gone keeps its card, and its state says torrents are stopped", () => {
    const missing = { ...UP, state: "missing" as const, ipv4: null, dns: [] };
    const html = render({ interface: "wg0", dns: [] }, "wg0", [ETH0], missing);
    expect(picked(html)).toBe("wg0");
    expect(html).toContain("Not found now");
    expect(html).toContain("Torrents are stopped");
    expect(html).not.toContain("s-bind-name");
  });

  test("another interface is typed by name", () => {
    const empty = render({ interface: UNNAMED, dns: [] }, "", [ETH0], null);
    expect(picked(empty)).toBe("Another interface");
    expect(empty).toMatch(/id="s-bind-name"[^>]*value=""/);
    const typed = render({ interface: "tun0", dns: [] }, "", [ETH0], null);
    expect(picked(typed)).toBe("Another interface");
    expect(typed).toContain('value="tun0"');
  });
});
