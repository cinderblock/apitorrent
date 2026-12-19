import { describe, expect, test } from "bun:test";

import { CLIENTS, clientNames, startsAfter } from "./clients";

describe("the clients", () => {
  test("are named once each", () => {
    expect(clientNames(["deluge", "deluge"])).toBe("Deluge");
    expect(clientNames(["deluge", "utorrent", "rtorrent"])).toBe("Deluge, µTorrent, and rTorrent");
    expect(new Set(CLIENTS.map((c) => c.name)).size).toBe(CLIENTS.length);
  });

  test("are paused first, or have to be closed", () => {
    expect(startsAfter(["deluge"])).toBe("pauses it in Deluge first");
    expect(startsAfter(["deluge", "qbittorrent"])).toBe("pauses 2 in Deluge and qBittorrent first");
    expect(startsAfter(["utorrent", "utorrent"])).toBe("needs µTorrent closed first");
    expect(startsAfter(["deluge", "bittorrent"])).toBe("pauses 1 in Deluge first, and needs BitTorrent closed first");
  });
});
