import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { StatusCell } from "./StatusCell";

function text(over: Partial<TorrentSummary>): string {
  const torrent = { state: "downloading", progress: 0, error: null, waitingIn: null, ...over } as TorrentSummary;
  return renderToStaticMarkup(<StatusCell torrent={torrent} />).replace(/<[^>]+>/g, "|").replace(/\|+/g, "|");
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

  test("an error's message is on its label", () => {
    const torrent = { state: "error", progress: 0.5, error: "disk full", waitingIn: null } as TorrentSummary;
    expect(renderToStaticMarkup(<StatusCell torrent={torrent} />)).toContain('aria-label="Error: disk full"');
    // Inline, it's plain text: a card is itself a button.
    const inline = renderToStaticMarkup(<StatusCell torrent={torrent} inline />);
    expect(inline).toContain(">Error: disk full<");
    expect(inline).not.toContain("<button");
  });
});
