import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { FamilyReachability } from "../api/generated/FamilyReachability";
import type { NetworkChoice } from "../api/generated/NetworkChoice";
import type { NetworkInterface } from "../api/generated/NetworkInterface";
import type { NetworkSettings } from "../api/generated/NetworkSettings";
import type { NetworkStatus } from "../api/generated/NetworkStatus";
import { NetworkFields } from "./NetworkCard";
import { interfaceLines, networkProblem, networkShort, networkSummary, newChoice, offered, stateWords, trimNetworks } from "./networks";

const NO_FAMILY: FamilyReachability = {
  externalIp: null,
  fromDht: null,
  fromPeers: null,
  fromTracker: null,
  fromRouter: null,
  doubleNat: false,
  tcp: null,
  utp: null,
  dht: null,
};
const UP: NetworkStatus = {
  interface: "wg0",
  state: "up",
  backup: false,
  inUse: true,
  ipv4: "10.2.0.2",
  ipv6: null,
  dns: ["10.2.0.1"],
  problem: null,
  peerPort: 51000,
  portForward: null,
  reachability: { ipv4: NO_FAMILY, ipv6: NO_FAMILY },
};
const WG1: NetworkStatus = { ...UP, interface: "wg1", ipv4: "10.3.0.2" };
const BACKUP: NetworkStatus = { ...UP, interface: "eth0", backup: true, inUse: false, ipv4: "192.168.1.5" };
const down = (s: NetworkStatus, state: NetworkStatus["state"] = "off"): NetworkStatus => ({ ...s, state, ipv4: null, dns: [] });

const WG0_THERE: NetworkInterface = { name: "wg0", up: true, addresses: ["10.2.0.2"] };
const ETH0_THERE: NetworkInterface = { name: "eth0", up: true, addresses: ["192.168.1.5", "2001:db8::5"] };
const VETH: NetworkInterface = { name: "veth12", up: true, addresses: [] };

const set = (...interfaces: NetworkChoice[]): NetworkSettings => ({ interfaces, privateOnAll: false });

describe("the interfaces in words", () => {
  test("one: says why torrents are stopped, and that they come back", () => {
    expect(networkShort([down(UP, "missing")])).toBe("Stopped: wg0 not found");
    expect(networkShort([down(UP, "off")])).toBe("Stopped: wg0 is down");
    expect(networkShort([down(UP, "noAddress")])).toBe("Stopped: wg0 has no IP address");
    for (const state of ["missing", "off", "noAddress"] as const) {
      const s = networkSummary([down(UP, state)]);
      expect(s?.problem).toBe(true);
      expect(s?.text).toStartWith("Torrents are stopped because ");
      expect(s?.text).toContain("They resume by themselves when it ");
    }
    expect(networkShort([{ ...UP, problem: "address in use" }])).toBe("wg0 can't open the peer port");
  });

  test("several: stopped only when none can be used", () => {
    expect(networkShort([])).toBeNull();
    expect(networkSummary([])).toBeNull();
    expect(networkShort([UP, WG1, BACKUP])).toBeNull();
    expect(networkSummary([UP, WG1, BACKUP])).toEqual({ text: "Torrent traffic uses wg0 and wg1.", problem: false });
    expect(networkShort([down(UP), WG1])).toBe("wg0 is down");
    expect(networkSummary([down(UP), WG1])?.text).toBe("Torrent traffic uses wg1.");
    expect(networkShort([down(UP), down(WG1, "missing")])).toBe("Stopped: no network interface can be used");
    expect(networkSummary([down(UP), down(WG1)])?.text).toContain("none of these interfaces can be used now");
  });

  test("on a backup", () => {
    const used = { ...BACKUP, inUse: true };
    expect(networkShort([down(UP), used])).toBe("On the backup, eth0");
    expect(networkSummary([down(UP), used])).toEqual({ text: "No main interface can be used, so torrents are using the backup, eth0.", problem: true });
    expect(interfaceLines(BACKUP).text[0]).toStartWith("On standby");
    // The main one is back, and the backup is about to go.
    expect(networkSummary([UP, used])).toEqual({ text: "Torrent traffic uses wg0 and eth0.", problem: false });
  });

  test("up: the port, the family that isn't used, and who looks names up", () => {
    expect(interfaceLines(UP)).toEqual({
      text: ["Peer port 51000.", "wg0 has no IPv6 address, so torrents use only IPv4 on it.", "DNS lookups on wg0 go to 10.2.0.1."],
      problem: null,
    });
    expect(interfaceLines({ ...UP, dns: [] }).problem).toContain("No DNS server can be used through wg0");
    expect(interfaceLines({ ...UP, problem: "address in use" }).problem).toContain("can't be opened on it: address in use.");
    expect(interfaceLines(down(UP))).toEqual({ text: [], problem: null });
  });

  test("beside the name: what the server says of one that isn't saved yet", () => {
    const known = [WG0_THERE, VETH, { ...ETH0_THERE, up: false }];
    expect(stateWords("wg0", undefined, known)).toEqual({ text: "10.2.0.2", problem: false });
    expect(stateWords("veth12", undefined, known)?.text).toBe("No IP address");
    expect(stateWords("eth0", undefined, known)?.text).toBe("Down");
    expect(stateWords("tun0", undefined, known)?.text).toBe("Not found");
    expect(stateWords("wg0", down(UP, "missing"), known)?.text).toBe("Not found");
    expect(stateWords("wg0", undefined, [])).toBeNull();
  });
});

describe("the setting", () => {
  test("an unnamed, repeated, or half-typed one can't be saved", () => {
    expect(networkProblem(set())).toBeNull();
    expect(networkProblem(set({ ...newChoice("wg0"), dns: ["10.2.0.1", "fd00::1"] }, newChoice("eth0")))).toBeNull();
    expect(networkProblem(set(newChoice("wg0"), newChoice(" ")))).toContain("Choose a network interface");
    expect(networkProblem(set(newChoice("wg0"), newChoice("wg0 ")))).toContain("wg0 is in the list");
    for (const bad of ["dns.example", "10.2.0", "10.2.0.256", "fd00::1::2"]) {
      expect(networkProblem(set({ ...newChoice("wg0"), dns: [bad] }))).toContain(`"${bad}" is not an IP address`);
    }
    expect(trimNetworks(set(newChoice(" wg0 "))).interfaces[0]?.interface).toBe("wg0");
  });

  test("offers what can be used and isn't in the list yet", () => {
    const off = { ...WG0_THERE, up: false };
    expect(offered([ETH0_THERE, off, VETH], []).map((i) => i.name)).toEqual(["eth0"]);
    expect(offered([ETH0_THERE, WG0_THERE], [newChoice("wg0")]).map((i) => i.name)).toEqual(["eth0"]);
  });
});

describe("the card", () => {
  const render = (value: NetworkSettings, interfaces: NetworkInterface[], statuses: NetworkStatus[], initialOpen: number[] = []) =>
    renderToStaticMarkup(<NetworkFields value={value} onChange={() => {}} interfaces={interfaces} statuses={statuses} initialOpen={initialOpen} />);
  const picked = (html: string) => html.match(/s-choice picked.*?s-choice-label">(.*?)</)?.[1];

  test("any interface: only the choice", () => {
    const html = render(set(), [ETH0_THERE, WG0_THERE], []);
    expect(picked(html)).toBe("Any interface");
    expect(html).not.toContain("s-net");
    expect(html).not.toContain('role="switch"');
  });

  test("one: its state, and its DNS servers and port when open", () => {
    const html = render(set({ ...newChoice("wg0"), dns: ["10.2.0.1"], peerPort: 51000 }), [ETH0_THERE, WG0_THERE], [UP], [0]);
    expect(picked(html)).toBe("Only these interfaces");
    expect(html).toContain('value="10.2.0.1"');
    expect(html).toContain('value="51000"');
    expect(html).toContain("Torrent traffic uses wg0.");
    // With one there is no order, and private torrents have no choice.
    expect(html).not.toContain("Move wg0 up");
    expect(html).not.toContain("Private torrents");
  });

  test("several: the role of each, the order, and the private torrents' switch", () => {
    const html = render(set(newChoice("wg0"), { ...newChoice("eth0"), backup: true }), [ETH0_THERE], [down(UP, "missing"), { ...BACKUP, inUse: true }]);
    expect(html).toContain("Not found");
    expect(html).toContain("so torrents are using the backup, eth0.");
    expect(html).toMatch(/aria-label="Move wg0 up" disabled/);
    expect(html).toMatch(/aria-label="Move eth0 down" disabled/);
    expect(html.match(/aria-checked="true"[^>]*>(\w+)</g)?.map((m) => m.replace(/.*>(\w+)<$/, "$1"))).toEqual(["Main", "Backup"]);
    expect(html).toContain("Private torrents use every main interface");
  });

  test("a new one is chosen from what there is, or typed", () => {
    const html = render(set(newChoice("wg0"), newChoice()), [ETH0_THERE, WG0_THERE], [UP]);
    expect(html).toContain("<strong dir=\"auto\">eth0</strong>");
    expect(html).not.toContain("<strong>wg0</strong>");
    expect(html).toMatch(/id="s-net-1-name"[^>]*value=""/);
    expect(html).not.toContain("+ Add interface");
  });
});
