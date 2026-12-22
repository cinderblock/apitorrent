import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { FamilyReachability } from "../api/generated/FamilyReachability";
import type { PortReachability } from "../api/generated/PortReachability";
import type { Reachability } from "../api/generated/Reachability";
import { ReachabilityTip } from "./ReachabilityTip";

const NOW = 1_800_000_000_000;

function port(state: PortReachability["state"], extra: Partial<PortReachability> = {}): PortReachability {
  return { port: 51413, state, incoming: 1, lastIncoming: NOW - 120_000, waitingSince: NOW, check: null, ...extra };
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

describe("ReachabilityTip", () => {
  test("renders a table grouped by IPv4 and IPv6 with explicit not-listening rows", () => {
    const html = renderToStaticMarkup(
      <ReachabilityTip
        now={NOW}
        reachability={reach(
          {
            externalIp: "203.0.113.52",
            tcp: port("open"),
            utp: port("open"),
            dht: port("open"),
          },
          {
            externalIp: "2001:db8:4b:4806::1",
            dht: port("open"),
          },
        )}
        portForward={{ method: null, externalIp: null, error: "no gateway found" }}
      />,
    );
    expect(html).toContain('role="table"');
    expect(html).toContain("Protocol");
    expect(html).toContain("Port");
    expect(html).toContain("Status");
    expect(html).toContain("Detail");
    expect(html).toContain("203.0.113.52");
    expect(html).toContain('aria-label="Copy IP address"');
    expect(html).toContain("2001:db8:4b:4806::1");
    expect(html).toContain("not listening");
    expect(html).toContain("Router forward");
    expect(html).toContain("no gateway found");
  });

  test("omits table headers when there are no port rows, and shows double-NAT warnings", () => {
    const html = renderToStaticMarkup(
      <ReachabilityTip
        now={NOW}
        reachability={reach({ externalIp: "203.0.113.7", fromRouter: "100.70.1.2", doubleNat: true })}
        portForward={null}
      />,
    );
    expect(html).not.toContain('role="table"');
    expect(html).not.toContain("Protocol");
    expect(html).toContain("reach-nat-warn");
    expect(html).toContain("100.70.1.2");
    expect(html).not.toContain("Router forward");
  });
});
