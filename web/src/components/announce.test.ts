import { describe, expect, test } from "bun:test";

import type { TorrentAnnounce } from "../api/generated/TorrentAnnounce";
import { announceMessage } from "./announce";

const time = (ms: number) => `t${ms}`;

function torrent(over: Partial<TorrentAnnounce> = {}): TorrentAnnounce {
  return { id: "a", announcing: 0, waiting: [], ...over };
}

describe("announceMessage", () => {
  test("says how many trackers hear from one torrent", () => {
    expect(announceMessage({ torrents: [torrent({ announcing: 2 })], failed: [] }, time)).toEqual({
      text: "Announcing to 2 trackers.",
      waits: false,
    });
  });

  test("names the tracker that asks for more time, and when the next announce goes", () => {
    const r = announceMessage({ torrents: [torrent({ waiting: [{ tracker: "tracker.example", at: 5 }] })], failed: [] }, time);
    expect(r).toEqual({
      text: "tracker.example asks for more time between announces, so the next one goes at t5.",
      waits: true,
    });
  });

  test("sums up a selection", () => {
    const r = announceMessage(
      {
        torrents: [
          torrent({ announcing: 1, waiting: [{ tracker: "a.example", at: 5 }] }),
          torrent({ id: "b", waiting: [{ tracker: "b.example", at: 9 }] }),
        ],
        failed: [],
      },
      time,
    );
    expect(r?.text).toBe("Announcing for 2 torrents. 2 trackers ask for more time between announces, so the next ones go between t5 and t9.");
  });

  test("leaves torrents that couldn't announce to the failure list", () => {
    expect(announceMessage({ torrents: [], failed: [{ id: "a", code: "invalid_request", message: "paused" }] }, time)).toBeNull();
  });
});
