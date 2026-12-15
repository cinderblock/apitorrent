import { describe, expect, test } from "bun:test";

import { clampDetailHeight, MAX_DETAIL_HEIGHT, MIN_DETAIL_HEIGHT, peerIpFromAddress } from "./detailHeight";

describe("detailHeight", () => {
  test("clamps height within bounds and viewport fraction", () => {
    expect(clampDetailHeight(50)).toBe(MIN_DETAIL_HEIGHT);
    expect(clampDetailHeight(2000)).toBe(MAX_DETAIL_HEIGHT);
    expect(clampDetailHeight(600, 600)).toBe(Math.round(600 * 0.72));
    expect(clampDetailHeight(320, 900)).toBe(320);
  });

  test("extracts bare IPv4 and IPv6 addresses from peer endpoints", () => {
    expect(peerIpFromAddress("192.0.2.15:51413")).toBe("192.0.2.15");
    expect(peerIpFromAddress("[2001:db8::1]:6881")).toBe("2001:db8::1");
    expect(peerIpFromAddress("2001:db8::1")).toBe("2001:db8::1");
  });
});
