// The clients torrents can be imported from, as the UI names them. What differs between them
// on the server is in `apitorrent_core::clients`.

import type { ClientKind } from "../api/generated/ClientKind";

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
  { kind: "deluge", name: "Deluge", usualPlace: "~/.config/deluge or %APPDATA%\\deluge" },
  {
    kind: "qbittorrent",
    name: "qBittorrent",
    usualPlace: "~/.config/qBittorrent or %APPDATA%\\qBittorrent",
    web: { name: "Web UI", address: "http://localhost:8080" },
  },
  {
    kind: "transmission",
    name: "Transmission",
    usualPlace: "~/.config/transmission-daemon, ~/.config/transmission, or %LOCALAPPDATA%\\transmission",
    web: { name: "remote access", address: "http://localhost:9091" },
  },
  {
    kind: "rtorrent",
    name: "rTorrent",
    usualPlace: "its session folder, or the one with .rtorrent.rc",
    web: { name: "remote control", address: "scgi://localhost:5000" },
  },
  { kind: "utorrent", name: "µTorrent", usualPlace: "%APPDATA%\\uTorrent, or the folder with resume.dat", closeFirst: true },
  { kind: "bittorrent", name: "BitTorrent", usualPlace: "%APPDATA%\\BitTorrent, or the folder with resume.dat", closeFirst: true },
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
  const parts: string[] = [];
  if (asked.length > 0) parts.push(`pauses ${waiting.length === 1 ? "it" : asked.length} in ${clientNames(asked)} first`);
  if (closed.length > 0) parts.push(`needs ${clientNames(closed)} closed first`);
  return parts.join(", and ");
}

/** "Deluge", "Deluge and Transmission", "Deluge, Transmission, and rTorrent": each client once, for torrents from several. */
export function clientNames(kinds: Iterable<ClientKind>): string {
  const names = [...new Set(kinds)].map(clientName);
  if (names.length <= 2) return names.join(" and ");
  return `${names.slice(0, -1).join(", ")}, and ${names[names.length - 1]}`;
}
