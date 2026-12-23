import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { ConnectionStats } from "../api/generated/ConnectionStats";
import type { DhtDetail } from "../api/generated/DhtDetail";
import { PortCheck } from "./StatusBar";
import {
  BannedTip,
  ConnectionsTip,
  connectionTone,
  DhtTip,
  dhtTone,
  LibraryTip,
} from "./StatusTips";

function connStats(extra: Partial<ConnectionStats> = {}): ConnectionStats {
  return {
    max: 500,
    slots: 14,
    halfOpen: 2,
    maxHalfOpen: 64,
    connectRate: 30,
    space: 12,
    spaceSlots: 14,
    spaceMax: 0,
    seeds: 8,
    leechers: 4,
    incoming: 5,
    outgoing: 7,
    utpPeers: 9,
    webrtcPeers: 0,
    tcpPeers: 3,
    encrypted: 10,
    utp: true,
    webrtc: true,
    encryption: "enabled",
    proxyPeers: false,
    forceProxy: false,
    ...extra,
  };
}

function dhtDetail(extra: Partial<DhtDetail> = {}): DhtDetail {
  return {
    readOnly: false,
    ipv4: [{ interface: null, nodes: 240, good: 210, buckets: 14, port: 6881, externalIp: "203.0.113.7" }],
    ipv6: [{ interface: null, nodes: 64, good: 50, buckets: 6, port: 6881, externalIp: "2001:db8::1" }],
    activeLookups: 3,
    pendingQueries: 9,
    storedInfoHashes: 42,
    storedPeers: 180,
    queriesSent: 1200,
    responsesReceived: 1120,
    timeouts: 18,
    queriesReceived: 540,
    errorsReceived: 2,
    rateLimited: 0,
    ...extra,
  };
}

describe("PortCheck", () => {
  test("has a button for each public service", () => {
    const html = renderToStaticMarkup(<PortCheck checking={null} note={null} onCheck={() => {}} />);
    expect(html).toContain(">portcheck.transmissionbt.com</button>");
    expect(html).toContain(">ifconfig.co</button>");
    expect(html).not.toContain("aria-disabled");
  });

  test("says which service it's asking, and can't be pressed again meanwhile", () => {
    const html = renderToStaticMarkup(<PortCheck checking="ifconfig" note="an old answer" onCheck={() => {}} />);
    expect(html).toContain("Checking with ifconfig.co…");
    expect(html).not.toContain("an old answer");
    expect(html.match(/aria-disabled="true"/g)).toHaveLength(2);
  });

  test("shows the answer", () => {
    const html = renderToStaticMarkup(<PortCheck checking={null} note="ifconfig.co: IPv4 open" onCheck={() => {}} />);
    expect(html).toContain("ifconfig.co: IPv4 open");
  });
});

describe("status bar tones", () => {
  test("connectionTone warns at instance or space limit", () => {
    expect(connectionTone(connStats())).toBe("default");
    // Slots still connecting count toward the limit, not just open connections.
    expect(connectionTone(connStats({ slots: 500 }))).toBe("warn");
    expect(connectionTone(connStats({ space: 12, spaceSlots: 20, spaceMax: 20 }))).toBe("warn");
    expect(connectionTone(connStats({ space: 12, spaceSlots: 14, spaceMax: 20 }))).toBe("default");
    expect(connectionTone(null)).toBe("default");
  });

  test("dhtTone is muted when off or still bootstrapping", () => {
    expect(dhtTone(null, null)).toBe("muted");
    expect(dhtTone(4, dhtDetail({ ipv4: [{ interface: null, nodes: 4, good: 3, buckets: 1, port: 6881, externalIp: null }], ipv6: [] }))).toBe("muted");
    expect(dhtTone(304, dhtDetail())).toBe("default");
  });
});

describe("ConnectionsTip", () => {
  test("shows instance breakdown and collapses single-space counts", () => {
    const html = renderToStaticMarkup(<ConnectionsTip connections={12} detail={connStats({ space: 12, spaceMax: 0 })} banned={0} />);
    expect(html).toContain("Connected");
    expect(html).toContain("Total");
    expect(html).toContain("14 / 500");
    expect(html).not.toContain("this space");
    expect(html).toContain("2 (max 64)");
    expect(html).toContain("30/s");
    expect(html).toContain("8 seeds · 4 leechers");
    expect(html).toContain("5 in · 7 out");
    expect(html).toContain("9 uTP · 3 TCP<");
    const browsers = renderToStaticMarkup(<ConnectionsTip connections={12} detail={connStats({ webrtcPeers: 2 })} banned={0} />);
    expect(browsers).toContain("9 uTP · 3 TCP · 2 WebRTC");
    expect(html).toContain("10 of 12");
    expect(html).toContain("TCP + uTP · encryption preferred");
  });

  test("shows space and instance separately when space has a limit or differs", () => {
    const html = renderToStaticMarkup(
      <ConnectionsTip
        connections={42}
        detail={connStats({ slots: 60, space: 15, spaceSlots: 18, spaceMax: 20, forceProxy: true, proxyPeers: true })}
        banned={2}
      />,
    );
    expect(html).toContain("Connected, this space");
    expect(html).toContain("Connected, all spaces");
    expect(html).toContain("Total, this space");
    expect(html).toContain("18 / 20");
    expect(html).toContain("60 / 500");
    expect(html).toContain("force proxy");
    expect(html).toContain("Banned IPs");
    expect(html).toContain("incoming connections and uTP are disabled");
  });
});

describe("DhtTip", () => {
  test("renders IPv4/IPv6 table, lookups, query health, and peer store", () => {
    const html = renderToStaticMarkup(<DhtTip nodes={304} detail={dhtDetail()} offReason={null} />);
    expect(html).toContain("IPv4");
    expect(html).toContain("210 / 240");
    expect(html).toContain("IPv6");
    expect(html).toContain("50 / 64");
    expect(html).toContain("3 active · 9 in flight");
    expect(html).toContain("1200 sent · 1120 ok · 18 timed out");
    expect(html).toContain("540 · 2 errors");
    expect(html).toContain("180 peers · 42 swarms");
    expect(html).toContain("203.0.113.7");
    expect(html).toContain("2001:db8::1");
  });

  test("names the network interface when there are several", () => {
    const table = { nodes: 240, good: 210, buckets: 14, port: 6881 };
    const eth0 = { ...table, interface: "eth0", externalIp: "203.0.113.7" };
    const eth1 = { ...table, interface: "eth1", good: 99, externalIp: "198.51.100.2" };
    const both = renderToStaticMarkup(<DhtTip nodes={480} detail={dhtDetail({ ipv4: [eth0, eth1], ipv6: [] })} offReason={null} />);
    expect(both).toContain("eth0 IPv4");
    expect(both).toContain("eth1 IPv4");
    expect(both).toContain("99 / 240");
    expect(both).toContain("Public eth1 IPv4");
    const one = renderToStaticMarkup(<DhtTip nodes={240} detail={dhtDetail({ ipv4: [eth0], ipv6: [] })} offReason={null} />);
    expect(one).not.toContain("eth0");
  });

  test("explains why DHT is off", () => {
    const forced = renderToStaticMarkup(<DhtTip nodes={null} detail={null} offReason="forceProxy" />);
    expect(forced).toContain("force proxy");
    const disabled = renderToStaticMarkup(<DhtTip nodes={null} detail={null} offReason="disabled" />);
    expect(disabled).toContain("discovery settings");
    const offline = renderToStaticMarkup(<DhtTip nodes={null} detail={null} offReason="offline" />);
    expect(offline).toContain("no network");
    expect(offline).toContain("paused");
  });
});

describe("BannedTip, LibraryTip", () => {
  test("renders banned and library hovers", () => {
    const ban = renderToStaticMarkup(<BannedTip banned={1} />);
    expect(ban).toContain("1 IP address is currently banned");

    const lib = renderToStaticMarkup(<LibraryTip bytes={2 * 1024 ** 3} />);
    expect(lib).toContain("2.00 GiB supplied from local files");
  });
});
