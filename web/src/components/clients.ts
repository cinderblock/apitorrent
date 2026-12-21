// The clients torrents can be imported from, as the UI names them. What differs between them
// on the server is in `apitorrent_core::clients`.

import { plural, t } from "@lingui/core/macro";

import type { ClientKind } from "../api/generated/ClientKind";
import { listAnd, listOr } from "../i18n/list";

export interface ClientInfo {
  kind: ClientKind;
  name: string;
  /** Where it usually keeps its config directory. */
  usualPlace: string;
  /** Its web interface, for a client whose torrents are stopped through it: what it is called, and where it usually is. */
  web?: { name: string; address: string };
  /** It isn't asked to stop torrents: they start here once it is closed. */
  closeFirst?: true;
}

/** In the order to offer them. */
export const CLIENTS: readonly ClientInfo[] = [
  { kind: "deluge", name: "Deluge", usualPlace: listOr(["~/.config/deluge", "%APPDATA%\\deluge"]) },
  {
    kind: "qbittorrent",
    name: "qBittorrent",
    usualPlace: listOr(["~/.config/qBittorrent", "%APPDATA%\\qBittorrent"]),
    web: { name: t({ message: "Web UI", context: "qBittorrent's, inside a sentence" }), address: "http://localhost:8080" },
  },
  {
    kind: "transmission",
    name: "Transmission",
    usualPlace: listOr(["~/.config/transmission-daemon", "~/.config/transmission", "%LOCALAPPDATA%\\transmission"]),
    web: { name: t`remote access`, address: "http://localhost:9091" },
  },
  {
    kind: "rtorrent",
    name: "rTorrent",
    usualPlace: t`its session folder, or the one with .rtorrent.rc`,
    web: { name: t`remote control`, address: "scgi://localhost:5000" },
  },
  { kind: "utorrent", name: "µTorrent", usualPlace: t`${{ path: "%APPDATA%\\uTorrent" }}, or the folder with resume.dat`, closeFirst: true },
  { kind: "bittorrent", name: "BitTorrent", usualPlace: t`${{ path: "%APPDATA%\\BitTorrent" }}, or the folder with resume.dat`, closeFirst: true },
  {
    kind: "biglybt",
    name: "BiglyBT",
    usualPlace: listOr(["~/.biglybt", "%APPDATA%\\BiglyBT"]),
    web: { name: t`Web Remote plugin`, address: "http://localhost:9091" },
  },
  {
    kind: "vuze",
    name: "Vuze",
    usualPlace: listOr(["~/.azureus", "%APPDATA%\\Azureus"]),
    web: { name: t`Web Remote plugin`, address: "http://localhost:9091" },
  },
];

export function clientInfo(kind: ClientKind): ClientInfo {
  const c = CLIENTS.find((c) => c.kind === kind);
  if (!c) throw new Error(`unknown client ${kind}`);
  return c;
}

export function clientName(kind: ClientKind): string {
  return clientInfo(kind).name;
}

/** What starting torrents here does first, for the clients that still have them: "pauses 2 in Deluge first", "needs µTorrent closed first". */
export function startsAfter(waiting: readonly ClientKind[]): string {
  const closed = waiting.filter((k) => clientInfo(k).closeFirst);
  const asked = waiting.filter((k) => !clientInfo(k).closeFirst);
  const from = clientNames(asked);
  const toClose = clientNames(closed);
  const { length: count } = asked;
  if (asked.length === 0) return closed.length > 0 ? t`needs ${toClose} closed first` : "";
  if (closed.length > 0) return t`pauses ${count} in ${from} first, and needs ${toClose} closed first`;
  return waiting.length === 1 ? t`pauses it in ${from} first` : t`pauses ${count} in ${from} first`;
}

/** "Deluge", "Deluge and Transmission", "Deluge, Transmission, and rTorrent": each client once, for torrents from several. */
export function clientNames(kinds: Iterable<ClientKind>): string {
  return listAnd([...new Set(kinds)].map(clientName));
}

/** What is said of torrents taken over that were stopped in the other client. */
export function leftStopped(n: number): string {
  return plural(
    { count: n },
    { one: "# was already stopped there and stays paused here.", other: "# were already stopped there and stay paused here." },
  );
}
