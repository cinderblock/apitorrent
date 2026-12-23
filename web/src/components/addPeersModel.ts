// Peers added to a torrent by hand: the text box's lines, and what became of each peer.

import { plural, t } from "@lingui/core/macro";

import type { AddedPeer } from "../api/generated/AddedPeer";
import { formatNumber } from "../i18n/format";

// oxlint-disable-next-line lingui/no-unlocalized-strings -- addresses
export const PEER_EXAMPLE = "203.0.113.5:6881\n[2001:db8::1]:6881";

/** The most the server takes at once. */
export const MAX_PEERS = 1000;

export type BadLine = { line: number; text: string };

const V4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/;

function isV4(ip: string): boolean {
  const m = V4.exec(ip);
  if (!m) return false;
  const parts = m.slice(1);
  if (parts.some((p) => Number(p) > 255 || (p.length > 1 && p.startsWith("0")))) return false;
  const first = Number(parts[0]);
  const nobody = ip === "0.0.0.0" || ip === "255.255.255.255" || (first >= 224 && first < 240);
  return !nobody;
}

function isV6(ip: string): boolean {
  const bare = ip.replace(/%\d+$/, "");
  if (!bare.includes(":") || !/^[0-9a-f:.]+$/i.test(bare) || !URL.canParse(`http://[${bare}]/`)) return false;
  return bare !== "::" && !/^ff/i.test(bare);
}

/** The name of a peer on I2P: it has no port. */
const I2P_NAME = /^[a-z2-7]{52}\.b32\.i2p$/i;

/** Whether this is a peer's address and port, or its name on I2P, as the server reads them. */
export function isPeer(text: string): boolean {
  if (I2P_NAME.test(text)) return true;
  const m = /^(?:\[([^\]]+)\]|([^:[\]]+)):(\d{1,5})$/.exec(text);
  if (!m) return false;
  const port = Number(m[3]);
  if (port < 1 || port > 65535) return false;
  return m[1] === undefined ? isV4(m[2] ?? "") : isV6(m[1]);
}

/** One peer per line; blank lines don't count, but keep their number. */
export function readPeers(text: string): { peers: string[]; bad: BadLine[] } {
  const peers = new Set<string>();
  const bad: BadLine[] = [];
  text.split(/\r?\n/).forEach((raw, i) => {
    const line = raw.trim();
    if (line === "") return;
    if (isPeer(line)) peers.add(line);
    else bad.push({ line: i + 1, text: line });
  });
  return { peers: [...peers], bad };
}

/** What the server would refuse about the peers, in words. */
export function peersProblem({ peers, bad }: ReturnType<typeof readPeers>): string | null {
  const first = bad[0];
  if (first) {
    const where = t`Line ${{ line: first.line }}: “${{ text: first.text }}” isn't an IP address and port, or an I2P address ending in .b32.i2p.`;
    const more = bad.length - 1;
    if (more === 0) return where;
    return `${where} ${plural({ more }, { one: "# more line is also invalid.", other: "# more lines are also invalid." })}`;
  }
  return peers.length > MAX_PEERS ? t`You can add up to ${{ max: formatNumber(MAX_PEERS) }} peers at a time.` : null;
}

/** What became of a peer, and whether something stopped it. */
export function describeOutcome(p: AddedPeer): { text: string; tone: "ok" | "wait" | "err" } {
  switch (p.outcome) {
    case "connected":
      return { text: t`Connected`, tone: "ok" };
    case "alreadyConnected":
      return { text: t`Already connected`, tone: "ok" };
    case "connecting":
      return { text: t`Still trying to connect`, tone: "wait" };
    case "failed":
      return {
        text: p.detail ? t`Couldn't connect: ${{ reason: p.detail }}. Retrying later.` : t`Couldn't connect. Retrying later.`,
        tone: "err",
      };
    case "notRunning":
      return { text: t`Waiting until the torrent starts`, tone: "wait" };
    case "noSlot":
      return { text: t`Waiting: connection limit reached`, tone: "wait" };
    case "noNetwork":
      return { text: t`Waiting: no network interface in Settings → Network can currently reach this address`, tone: "wait" };
    case "banned":
      return { text: t`Not added: this address is banned in Settings → Blocked peers`, tone: "err" };
    case "otherNetwork":
      return { text: t`Not added: the torrent isn't on this peer's network. You can change that in its details, under Network.`, tone: "err" };
    case "blocklisted":
      return { text: t`Not added: this IP address is on a blocklist`, tone: "err" };
  }
}
