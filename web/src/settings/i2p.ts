// The I2P router that torrents on I2P use: what's wrong with the setting, and what its state
// means, in words. No React here.

import { t } from "@lingui/core/macro";

import type { I2pSettings } from "../api/generated/I2pSettings";
import type { I2pState } from "../api/generated/I2pState";
import type { I2pStatus } from "../api/generated/I2pStatus";
import type { RouterWay } from "../api/generated/RouterWay";
import type { TorrentNetwork } from "../api/generated/TorrentNetwork";
import { routerWayProblem, trimRouterWay } from "./ways";

export const MAX_TUNNEL_LENGTH = 7;
export const MAX_TUNNEL_COUNT = 16;

/** What has to be fixed before the setting can be saved, as the daemon would say. */
export function i2pProblem(s: I2pSettings): string | null {
  if (s.enabled && s.host.trim() === "") return t`Enter the I2P router's host.`;
  if (s.port === 0) return t`Enter the I2P router's port.`;
  if (s.tunnelLength < 1 || s.tunnelLength > MAX_TUNNEL_LENGTH) return t`The I2P tunnel length must be from 1 to ${{ max: MAX_TUNNEL_LENGTH }}.`;
  if (s.tunnelCount < 1 || s.tunnelCount > MAX_TUNNEL_COUNT) return t`The number of I2P tunnels in each direction must be from 1 to ${{ max: MAX_TUNNEL_COUNT }}.`;
  return usesWay(s) ? routerWayProblem(s.way) : null;
}

/** Whether the way to the router matters, and is shown: one on the server itself needs none. */
function usesWay(s: I2pSettings): boolean {
  return s.enabled && !isLocalHost(s.host);
}

/** The way to the router as it is sent. One left unfinished where nobody sees it is dropped. */
export function routerWayFor(s: I2pSettings): RouterWay {
  return !usesWay(s) && routerWayProblem(s.way) !== null ? { via: "asTorrents" } : trimRouterWay(s.way);
}

/** Whether the router is on the server's own computer, as far as its name says. */
export function isLocalHost(host: string): boolean {
  const h = host.trim().toLowerCase();
  return h === "" || h === "localhost" || h === "::1" || h === "[::1]" || /^127(\.\d{1,3}){3}$/.test(h);
}

/** The state of the address a torrent on these networks uses; null for one that isn't on I2P. */
export function i2pStateFor(network: TorrentNetwork, status: I2pStatus): I2pState | null {
  if (network === "internet") return null;
  return network === "i2p" ? status.alone : status.mixed;
}

/** One of our addresses, in a sentence; null when there is nothing to say. */
export function i2pWords(s: I2pState): { text: string; problem: boolean } | null {
  switch (s.state) {
    case "off":
    case "unused":
      return null;
    case "connecting":
      return { text: t`Connecting to I2P. This can take a few minutes.`, problem: false };
    case "up":
      return { text: t`Connected to I2P`, problem: false };
    case "problem":
      return { text: t`Can't use I2P: ${{ reason: s.detail }}. apitorrent will keep trying.`, problem: true };
  }
}

/** Why a torrent on I2P can't use it now; null when it can. */
export function i2pWait(network: TorrentNetwork, status: I2pStatus): string | null {
  const s = i2pStateFor(network, status);
  switch (s?.state) {
    case "off":
      return t`I2P is turned off in Settings → Network.`;
    case "problem":
    case "connecting":
      return i2pWords(s)?.text ?? null;
    default:
      return null;
  }
}

/** For the status bar: whichever of our addresses is doing worst; null when neither is in use. */
export function i2pOverall(s: I2pStatus): I2pState | null {
  const used = [s.alone, s.mixed].filter((a) => a.state !== "off" && a.state !== "unused");
  return used.find((a) => a.state === "problem") ?? used.find((a) => a.state === "connecting") ?? used[0] ?? null;
}
