import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { StatusCell } from "./StatusCell";

function text(over: Partial<TorrentSummary>): string {
  const torrent = { state: "downloading", progress: 0, error: null, waitingIn: null, ...over } as TorrentSummary;
  return renderToStaticMarkup(<StatusCell torrent={torrent} />).replace(/<[^>]+>/g, "|").replace(/\|+/g, "|");
}

function inlineText(torrent: TorrentSummary): string {
  return renderToStaticMarkup(<StatusCell torrent={torrent} inline />).replace(/<[^>]+>/g, "");
}

describe("StatusCell", () => {
  test("shows the status with how far along it is", () => {
    expect(text({ progress: 0.4521 })).toBe("|Downloading|45.2%|");
    expect(text({ state: "paused", progress: 1 })).toBe("|Paused|100%|");
  });

  test("leaves the percentage out when it adds nothing", () => {
    expect(text({ state: "seeding", progress: 1 })).toBe("|Seeding|");
    expect(text({ state: "seeding", progress: 0.9999 })).toBe("|Seeding|99.9%|");
    expect(text({ state: "metadata" })).toBe("|Fetching metadata|");
  });

  test("a forced start is an icon in the list, and words inline", () => {
    const torrent = { state: "downloading", progress: 0, error: null, waitingIn: null, forced: true } as TorrentSummary;
    const cell = renderToStaticMarkup(<StatusCell torrent={torrent} />);
    expect(cell).toContain('aria-label="Downloading (forced)"');
    expect(cell).toContain(">Downloading<");
    expect(renderToStaticMarkup(<StatusCell torrent={torrent} inline />)).toContain(">Downloading (forced)<");
    // Paused, it isn't running by force.
    expect(renderToStaticMarkup(<StatusCell torrent={{ ...torrent, state: "paused" }} />)).not.toContain("status-cell-forced");
  });

  test("a download waiting for free space says where", () => {
    const torrent = { state: "downloading", progress: 0.5, error: null, waitingIn: null, lowSpaceOn: "/srv/dl" } as TorrentSummary;
    const cell = renderToStaticMarkup(<StatusCell torrent={torrent} />);
    expect(cell).toContain('aria-label="Low space: waiting for free space on the disk of /srv/dl"');
    expect(cell).toContain("progress-elsewhere");
    expect(inlineText(torrent)).toBe("Low space: waiting for free space on the disk of /srv/dl50.0%");
  });

  test("an error's message is on its label", () => {
    const torrent = { state: "error", progress: 0.5, error: "disk full", waitingIn: null } as TorrentSummary;
    expect(renderToStaticMarkup(<StatusCell torrent={torrent} />)).toContain('aria-label="Error: disk full"');
    // Inline, it's plain text: a card is itself a button.
    expect(inlineText(torrent)).toBe("Error: disk full50.0%");
    expect(renderToStaticMarkup(<StatusCell torrent={torrent} inline />)).not.toContain("<button");
  });
});
