import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { StorageVolume } from "../api/generated/StorageVolume";
import { VolumeDetail } from "./StorageStatus";
import { type StorageMode, nextMode, segmentText, volumeLabels, volumeProblem, volumeTone } from "./storage";

const GiB = 1024 ** 3;

function vol(extra: Partial<StorageVolume> = {}): StorageVolume {
  return {
    mountPoint: "/mnt/media",
    device: "/dev/sdb1",
    fileSystem: "ext4",
    total: 1000 * GiB,
    free: 400 * GiB,
    available: 350 * GiB,
    locations: ["/mnt/media/torrents"],
    torrents: 3,
    torrentsSize: 500 * GiB,
    torrentsHave: 450 * GiB,
    torrentsLeft: 50 * GiB,
    error: null,
    ...extra,
  };
}

describe("storage segments", () => {
  test("each mode says one thing", () => {
    const v = vol();
    expect(segmentText(v, "free")).toBe("350 GiB free");
    expect(segmentText(v, "used")).toBe("60% used");
    expect(segmentText(v, "freeOfTotal")).toBe("350 GiB free of 1000 GiB");
    expect(segmentText(v, "torrents")).toBe("torrents 500 GiB");
    expect(segmentText(vol({ error: "offline" }), "free")).toBe("unavailable");
  });

  test("modes cycle", () => {
    expect(nextMode("free")).toBe("used");
    expect(nextMode("torrents")).toBe("free");
  });

  test("labels are short unless two would clash", () => {
    expect(volumeLabels([vol({ mountPoint: "/" }), vol({ mountPoint: "D:\\" }), vol()])).toEqual(["/", "D:", "media"]);
    expect(volumeLabels([vol({ mountPoint: "/mnt/a/media" }), vol({ mountPoint: "/mnt/b/media/" })])).toEqual([
      "/mnt/a/media",
      "/mnt/b/media",
    ]);
  });

  test("tone: unreadable or not enough room is an error, nearly full a warning", () => {
    expect(volumeTone(vol())).toBe("ok");
    expect(volumeTone(vol({ error: "offline" }))).toBe("err");
    expect(volumeTone(vol({ torrentsLeft: 400 * GiB }))).toBe("err");
    expect(volumeProblem(vol({ torrentsLeft: 400 * GiB }))).toContain("only 350 GiB is available");
    expect(volumeTone(vol({ available: 20 * GiB, torrentsLeft: 0 }))).toBe("warn");
  });
});

describe("VolumeDetail", () => {
  test("shows every number and the folders", () => {
    const html = renderToStaticMarkup(<VolumeDetail volume={vol()} nextName="percent used" />);
    for (const s of [
      "/mnt/media",
      "/dev/sdb1 · ext4",
      "1000 GiB",
      "600 GiB (60%)",
      "400 GiB (40%)",
      "350 GiB",
      "450 GiB",
      "50.0 GiB",
      "/mnt/media/torrents",
      'aria-label="Copy folder path"',
      "Click to show percent used.",
    ]) {
      expect(html).toContain(s);
    }
  });

  test("a click highlights only the numbers the segment now shows", () => {
    const lit = (mode: StorageMode, v = vol()) =>
      [
        ...renderToStaticMarkup(<VolumeDetail volume={v} nextName="x" flash={{ mode, press: 1 }} />).matchAll(
          /class="storage-flash">([^<]*)</g,
        ),
      ].map((m) => m[1]);
    expect(lit("free")).toEqual(["350 GiB"]);
    expect(lit("free", vol({ available: 400 * GiB }))).toEqual(["400 GiB"]);
    expect(lit("used")).toEqual(["60%"]);
    expect(lit("freeOfTotal")).toEqual(["1000 GiB", "350 GiB"]);
    expect(lit("torrents")).toEqual(["500 GiB"]);
    expect(lit("torrents", vol({ torrents: 0, torrentsSize: 0 }))).toEqual(["0"]);
    expect(renderToStaticMarkup(<VolumeDetail volume={vol()} nextName="x" />)).not.toContain("storage-flash");
  });

  test("a disk that can't be read says why, without numbers", () => {
    const html = renderToStaticMarkup(<VolumeDetail volume={vol({ error: "No such device", device: null, fileSystem: null })} nextName="x" />);
    expect(html).toContain("Can&#x27;t read this disk: No such device");
    expect(html).not.toContain("Size");
  });
});
