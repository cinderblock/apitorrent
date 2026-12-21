import { describe, expect, test } from "bun:test";

import type { FamilyReachability } from "../api/generated/FamilyReachability";
import type { PortReachability } from "../api/generated/PortReachability";
import type { Reachability } from "../api/generated/Reachability";
import { ago, checkSummary, portForwardDetail, reachSections, reachSummary } from "./reachability";

const NOW = 1_800_000_000_000;

function port(state: PortReachability["state"], extra: Partial<PortReachability> = {}): PortReachability {
  return { port: 40000, state, incoming: 0, lastIncoming: null, waitingSince: NOW, check: null, ...extra };
}

function family(extra: Partial<FamilyReachability> = {}): FamilyReachability {
  return {
    externalIp: null,
    fromDht: null,
    fromPeers: null,
    fromTracker: null,
    fromRouter: null,
    doubleNat: false,
    tcp: null,
    utp: null,
    dht: null,
    ...extra,
  };
}

function reach(ipv4: Partial<FamilyReachability>, ipv6: Partial<FamilyReachability> = {}): Reachability {
  return { ipv4: family(ipv4), ipv6: family(ipv6) };
}

describe("reachSummary", () => {
  test("open on any family wins", () => {
    expect(reachSummary(reach({ tcp: port("probablyClosed") }, { tcp: port("open") }))).toEqual({
      text: "open",
      short: "open",
      tone: "ok",
    });
  });

  test("probably closed, then not confirmed", () => {
    expect(reachSummary(reach({ tcp: port("probablyClosed") }))?.tone).toBe("warn");
    expect(reachSummary(reach({ tcp: port("probablyClosed") }))?.short).toBe("closed?");
    expect(reachSummary(reach({ tcp: port("waiting") }))?.short).toBe("unconfirmed");
    expect(reachSummary(reach({ tcp: port("waiting") }))?.text).toBe("not confirmed yet");
  });

  test("only TCP decides", () => {
    expect(reachSummary(reach({ tcp: port("waiting"), utp: port("open"), dht: port("open") }))?.tone).toBe(
      "muted",
    );
  });

  test("a failed port check says closed, unless another family is open", () => {
    expect(reachSummary(reach({ tcp: port("closed") }))).toEqual({ text: "closed", short: "closed", tone: "warn" });
    expect(reachSummary(reach({ tcp: port("closed") }, { tcp: port("open") }))?.text).toBe("open");
  });

  test("nothing to say without a listener", () => {
    expect(reachSummary(reach({}))).toBeNull();
  });
});

describe("reachSections", () => {
  test("groups active families with aligned protocol rows and explicit not-listening entries", () => {
    const sections = reachSections(
      reach(
        {
          externalIp: "95.217.224.52",
          tcp: port("open", { port: 34715, lastIncoming: NOW - 3 * 60_000 }),
          utp: port("waiting", { port: 34715, waitingSince: null }),
          dht: port("open", { port: 34715, lastIncoming: NOW - 20_000 }),
        },
        {
          externalIp: "2a01:4f9:4b:4806::1",
          dht: port("open", { port: 34715, lastIncoming: NOW - 4 * 60_000 }),
        },
      ),
      NOW,
    );
    expect(sections).toEqual([
      {
        label: "IPv4",
        address: "95.217.224.52",
        doubleNatWarning: null,
        rows: [
          { protocol: "TCP", port: 34715, status: "open", tone: "ok", notes: ["last incoming 3 min ago"] },
          { protocol: "uTP", port: 34715, status: "waiting", tone: "muted", notes: ["waiting for tracker or DHT announce"] },
          { protocol: "DHT", port: 34715, status: "open", tone: "ok", notes: ["last incoming just now"] },
        ],
      },
      {
        label: "IPv6",
        address: "2a01:4f9:4b:4806::1",
        doubleNatWarning: null,
        rows: [
          { protocol: "TCP", port: null, status: "not listening", tone: "muted", notes: [] },
          { protocol: "uTP", port: null, status: "not listening", tone: "muted", notes: [] },
          { protocol: "DHT", port: 34715, status: "open", tone: "ok", notes: ["last incoming 4 min ago"] },
        ],
      },
    ]);
  });

  test("omits an empty family and protocols neither family listens on", () => {
    const sections = reachSections(
      reach({ externalIp: "203.0.113.7", tcp: port("waiting", { waitingSince: NOW }) }),
      NOW,
    );
    expect(sections).toHaveLength(1);
    expect(sections[0]?.label).toBe("IPv4");
    expect(sections[0]?.rows).toEqual([
      { protocol: "TCP", port: 40000, status: "waiting", tone: "muted", notes: ["no incoming yet"] },
    ]);
  });

  test("formats port check results for open and closed states", () => {
    const at = NOW - 2 * 60_000;
    const [closedSection] = reachSections(
      reach({ tcp: port("closed", { check: { service: "ifconfig", open: false, at } }) }),
      NOW,
    );
    expect(closedSection?.rows[0]).toEqual({
      protocol: "TCP",
      port: 40000,
      status: "closed",
      tone: "warn",
      notes: ["ifconfig.co couldn't connect (2 min ago)", "no incoming since"],
    });

    const [openSection] = reachSections(
      reach(
        {},
        {
          tcp: port("open", {
            lastIncoming: NOW - 60 * 60_000,
            check: { service: "transmission", open: true, at },
          }),
        },
      ),
      NOW,
    );
    expect(openSection?.rows[0]).toEqual({
      protocol: "TCP",
      port: 40000,
      status: "open",
      tone: "ok",
      notes: ["last incoming 1 h ago", "portcheck.transmissionbt.com got through (2 min ago)"],
    });
  });

  test("warns when a NAT sits in front of the router", () => {
    const [withPublic] = reachSections(
      reach({ externalIp: "203.0.113.7", fromRouter: "100.70.1.2", doubleNat: true }),
      NOW,
    );
    expect(withPublic?.doubleNatWarning).toContain("Router reports 100.70.1.2, not 203.0.113.7");
    const [withoutPublic] = reachSections(reach({ fromRouter: "100.70.1.2", doubleNat: true }), NOW);
    expect(withoutPublic?.doubleNatWarning).toContain("100.70.1.2, which isn't a public address");
  });
});

describe("portForwardDetail", () => {
  test("labels UPnP, NAT-PMP, and failure reasons", () => {
    expect(portForwardDetail({ method: "upnp", externalIp: null, error: null })).toEqual({
      status: "UPnP",
      tone: "ok",
      note: null,
    });
    expect(portForwardDetail({ method: "natPmp", externalIp: null, error: null })).toEqual({
      status: "NAT-PMP",
      tone: "ok",
      note: null,
    });
    expect(portForwardDetail({ method: null, externalIp: null, error: "no gateway" })).toEqual({
      status: "not forwarded",
      tone: "muted",
      note: "no gateway",
    });
  });
});

test("checkSummary names each family it asked over", () => {
  expect(
    checkSummary("transmission", {
      interfaces: [{ interface: null, ipv4: { open: true, error: null }, ipv6: { open: null, error: "connection refused" } }],
    }),
  ).toBe("portcheck.transmissionbt.com: IPv4 open, IPv6 not checked (connection refused)");
  const closed = { interface: "wg0", ipv4: { open: false, error: null }, ipv6: null };
  expect(checkSummary("ifconfig", { interfaces: [closed] })).toBe("ifconfig.co: IPv4 closed");
  const open = { ...closed, interface: "wg1", ipv4: { open: true, error: null } };
  expect(checkSummary("ifconfig", { interfaces: [closed, open] })).toBe("ifconfig.co: wg0: IPv4 closed; wg1: IPv4 open");
});

test("ago", () => {
  expect(ago(NOW - 10_000, NOW)).toBe("just now");
  expect(ago(NOW - 59 * 60_000, NOW)).toBe("59 min ago");
  expect(ago(NOW - 5 * 3_600_000, NOW)).toBe("5 h ago");
  expect(ago(NOW - 72 * 3_600_000, NOW)).toBe("3 days ago");
});
