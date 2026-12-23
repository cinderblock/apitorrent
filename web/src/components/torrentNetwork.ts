// The networks a torrent is on, in words.

import { t } from "@lingui/core/macro";

import type { TorrentNetwork } from "../api/generated/TorrentNetwork";

export const TORRENT_NETWORKS: readonly { value: TorrentNetwork; label: string; description: string }[] = [
  { value: "internet", label: t`Internet`, description: t`Trackers and peers on I2P aren't used.` },
  {
    value: "i2p",
    label: t`I2P only`,
    description: t`Peers and trackers see an I2P address instead of your IP address. No Internet trackers, peers, DHT, local peer discovery, or web seeds are used. While I2P isn't available, the torrent waits. It never switches to the Internet.`,
  },
  { value: "both", label: t`Internet and I2P`, description: t`Can find more peers, but doesn't hide your IP address.` },
];

/** The warning that goes with being on both networks. */
export const BOTH_WARNING = t`I2P doesn't hide your IP address when you use both networks. Peers and trackers on the Internet see it, and anyone on both networks can link it to the I2P address that these torrents use.`;

/** The warning that goes with taking one that is only on I2P to the Internet. */
export const LEAVING_I2P_WARNING = t`Anyone who saw this torrent on I2P, and sees it on the Internet, could link your IP address to the I2P address it used. Other torrents set to “I2P only” use that address too.`;

export function networkLabel(network: TorrentNetwork): string {
  return TORRENT_NETWORKS.find((n) => n.value === network)?.label ?? network;
}

/** Why a tracker isn't used, for a torrent on these networks. */
export function unusedTracker(network: TorrentNetwork): string {
  return network === "i2p" ? t`This torrent is only on I2P` : t`This tracker is on I2P, and the torrent isn't`;
}
