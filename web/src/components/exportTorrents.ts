// Saving the `.torrent` files of torrents that are here: one as it is, several in a zip. In a
// browser it is a download; the desktop app asks where with the system's dialog.

import { plural } from "@lingui/core/macro";

import { api, torrentFilePath, torrentsZipPath } from "../api/client";
import type { TorrentSummary } from "../api/generated/TorrentSummary";
import { desktop, isDesktop } from "../desktop/bridge";

/** A magnet link that is still waiting for its metadata has no `.torrent` file yet. */
export function hasTorrentFile(t: Pick<TorrentSummary, "state" | "size">): boolean {
  return t.state !== "metadata" && t.size > 0;
}

/** What to tell someone afterwards, or `null`. */
export async function exportTorrents(torrents: readonly TorrentSummary[]): Promise<string | null> {
  const ready = torrents.filter(hasTorrentFile);
  const ids = ready.map((t) => t.id);
  if (ids.length === 0) return null;
  const one = torrents.length === 1 ? ready[0]! : null;
  const name = one ? `${one.name}.torrent` : "torrents.zip";
  if (isDesktop()) {
    const saved = await (one ? desktop.saveTorrent(torrentFilePath(one.id), name) : desktop.saveTorrents(torrentsZipPath(), name, ids));
    if (!saved) return null;
  } else {
    download(await (one ? api.torrentFile(one.id) : api.torrentsZip(ids)), name);
  }
  const waiting = torrents.length - ready.length;
  return waiting === 0
    ? null
    : plural(waiting, {
        one: "Left out # magnet link that is still waiting for its metadata.",
        other: "Left out # magnet links that are still waiting for their metadata.",
      });
}

function download(file: Blob, name: string) {
  const url = URL.createObjectURL(file);
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  // Some browsers start reading it only after the click has returned.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
