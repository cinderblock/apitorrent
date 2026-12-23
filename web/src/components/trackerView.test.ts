import { describe, expect, test } from "bun:test";

import type { TrackerInfo } from "../api/generated/TrackerInfo";
import { parseTrackerUrl, summarizeTrackers, trackerState } from "./trackerView";

function tracker(over: Partial<TrackerInfo> = {}): TrackerInfo {
  return {
    url: "https://tracker.example.org/announce/secret",
    tier: 0,
    peers: null,
    seeders: null,
    leechers: null,
    error: null,
    warning: null,
    notes: [],
    nextAnnounceAt: null,
    unused: false,
    ...over,
  };
}

describe("parseTrackerUrl", () => {
  test("extracts scheme, host, port, and path", () => {
    const parsed = parseTrackerUrl("udp://tracker.opentrackr.org:1337/announce?pass=1");
    expect(parsed.scheme).toBe("udp");
    expect(parsed.host).toBe("tracker.opentrackr.org");
    expect(parsed.port).toBe("1337");
    expect(parsed.authority).toBe("tracker.opentrackr.org:1337");
    expect(parsed.pathAndQuery).toBe("/announce?pass=1");
  });

  test("omits default HTTP/HTTPS port", () => {
    const parsed = parseTrackerUrl("https://tracker.example.org/announce/abc123");
    expect(parsed.scheme).toBe("https");
    expect(parsed.host).toBe("tracker.example.org");
    expect(parsed.port).toBeNull();
    expect(parsed.authority).toBe("tracker.example.org");
    expect(parsed.pathAndQuery).toBe("/announce/abc123");
  });

  test("falls back cleanly for malformed URLs", () => {
    const parsed = parseTrackerUrl("not-a-url");
    expect(parsed.scheme).toBe("");
    expect(parsed.host).toBe("not-a-url");
    expect(parsed.authority).toBe("not-a-url");
    expect(parsed.raw).toBe("not-a-url");
  });
});

describe("trackerState and summarizeTrackers", () => {
  test("classifies working, error, and pending trackers", () => {
    expect(trackerState(tracker({ peers: 5 }))).toBe("working");
    expect(trackerState(tracker({ error: "not allowed", peers: 5 }))).toBe("error");
    expect(trackerState(tracker())).toBe("pending");
    expect(trackerState(tracker({ unused: true, error: "left from before" }))).toBe("unused");
  });

  test("a WebSocket tracker works once it has counted the swarm, and may not be used at all", () => {
    const counted = tracker({ url: "wss://t.example", seeders: 3, leechers: 1 });
    const unused = tracker({ url: "wss://t.example", unused: true });
    expect([counted, unused].map(trackerState)).toEqual(["working", "unused"]);
    expect(summarizeTrackers([counted, unused])).toMatchObject({ total: 2, working: 1, errors: 0, pending: 0 });
  });

  test("summarises counts, distinct tiers, and best swarm figures", () => {
    const summary = summarizeTrackers([
      tracker({ tier: 0, url: "https://a.example/announce", peers: 10, seeders: 8, leechers: 2 }),
      tracker({ tier: 0, url: "https://b.example/announce", error: "timed out" }),
      tracker({ tier: 1, url: "udp://c.example:6969/announce", peers: 20, seeders: 15, leechers: 7 }),
      tracker({ tier: 2, url: "https://d.example/announce" }),
    ]);
    expect(summary).toEqual({
      total: 4,
      tiers: 3,
      working: 2,
      errors: 1,
      pending: 1,
      bestSeeds: 15,
      bestLeechers: 7,
      bestPeers: 20,
    });
  });
});
