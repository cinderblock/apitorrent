import { describe, expect, test } from "bun:test";

import { renderToStaticMarkup } from "../../test/render";
import type { AddPeerOutcome } from "../api/generated/AddPeerOutcome";
import { AddedPeers, AddPeers } from "./AddPeers";
import { describeOutcome, isPeer, MAX_PEERS, PEER_EXAMPLE, peersProblem, readPeers } from "./addPeersModel";

const noop = () => {};

describe("peers added by hand", () => {
  test("reads addresses as the server does", () => {
    const good = ["203.0.113.5:6881", "[2001:db8::1]:51413", "[::1]:1", "[fe80::1%3]:6881", "[::ffff:203.0.113.5]:6881", "10.0.0.1:65535"];
    good.push(`${"a".repeat(52)}.b32.i2p`);
    expect(good.filter((g) => !isPeer(g))).toEqual([]);
    const bad = [
      "203.0.113.5",
      "2001:db8::1:6881",
      "[2001:db8::1]",
      "example.com:6881",
      "203.0.113.5:0",
      "203.0.113.5:65536",
      "203.0.113.256:6881",
      "203.0.113.05:6881",
      "203.0.113:6881",
      "0.0.0.0:6881",
      "255.255.255.255:6881",
      "224.0.0.1:6881",
      "[::]:6881",
      "[ff02::1]:6881",
      "[203.0.113.5]:6881",
      "[2001:db8:::1]:6881",
      "203.0.113.5:6881 x",
      `${"a".repeat(51)}.b32.i2p`,
      `${"a".repeat(52)}.b32.i2p:6881`,
      "tracker.i2p",
    ];
    expect(bad.filter(isPeer)).toEqual([]);
  });

  test("one per line, each once, and bad lines are named by their number", () => {
    expect(readPeers(PEER_EXAMPLE).peers).toHaveLength(2);
    expect(readPeers(" 203.0.113.5:6881 \r\n\r\n203.0.113.5:6881\n")).toEqual({ peers: ["203.0.113.5:6881"], bad: [] });
    const one = readPeers("203.0.113.5:6881\n\nnonsense");
    expect(one.bad).toEqual([{ line: 3, text: "nonsense" }]);
    expect(peersProblem(one)).toBe("Line 3: “nonsense” isn't an IP address and port, or an I2P address ending in .b32.i2p.");
    expect(peersProblem(readPeers("a\nb\nc"))).toBe("Line 1: “a” isn't an IP address and port, or an I2P address ending in .b32.i2p. 2 more lines are also invalid.");
    expect(peersProblem(readPeers("203.0.113.5:6881"))).toBeNull();
    const many = Array.from({ length: MAX_PEERS + 1 }, (_, i) => `203.0.113.5:${i + 1}`).join("\n");
    expect(peersProblem(readPeers(many))).toBe("You can add up to 1,000 peers at a time.");
  });

  test("says what became of each one", () => {
    const outcome = (o: AddPeerOutcome, detail: string | null = null) => describeOutcome({ address: "203.0.113.5:6881", outcome: o, detail });
    expect(outcome("connected").tone).toBe("ok");
    expect(outcome("failed", "connection refused").text).toContain("connection refused");
    expect(outcome("banned").text).toContain("banned");
    expect(outcome("blocklisted").text).toContain("blocklist");
    expect(outcome("noSlot").text).toContain("limit");
    expect(outcome("otherNetwork").text).toContain("network");
    const html = renderToStaticMarkup(<AddedPeers peers={[{ address: "[2001:db8::1]:6881", outcome: "notRunning", detail: null }]} />);
    expect(html).toContain("[2001:db8::1]:6881");
    expect(html).toContain("until the torrent starts");
  });

  test("a private torrent says why it takes none", () => {
    const open = renderToStaticMarkup(<AddPeers id="a" isPrivate={false} refetch={noop} />);
    expect(open).toContain("Add peers");
    const closed = renderToStaticMarkup(<AddPeers id="a" isPrivate refetch={noop} />);
    expect(closed).not.toContain("<button");
    expect(closed).toContain("only from its trackers");
  });
});
