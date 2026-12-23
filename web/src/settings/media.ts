// Sharing films, music, and pictures: which torrents, and how the media server for TVs is
// doing, in words. No React here.

import { plural, t } from "@lingui/core/macro";

import type { MediaSettings } from "../api/generated/MediaSettings";
import type { MediaShare } from "../api/generated/MediaShare";
import type { TvStatus } from "../api/generated/TvStatus";

export const TV_PORT = 8743;

/** What a space shares. */
export type Shares = "nothing" | "labels" | "everything";

export function sharesOf(shared: readonly MediaShare[], space: number): { shares: Shares; labels: string[] } {
  const here = shared.filter((s) => s.space === space);
  if (here.some((s) => s.label === null)) return { shares: "everything", labels: [] };
  const labels = here.flatMap((s) => (s.label === null ? [] : [s.label]));
  return { shares: labels.length > 0 ? "labels" : "nothing", labels };
}

/** `shared` with what `space` shares replaced. It keeps its place, so that putting a change
    back leaves nothing to save. */
export function withShares(shared: readonly MediaShare[], space: number, now: "everything" | readonly string[]): MediaShare[] {
  const mine: MediaShare[] = now === "everything" ? [{ space, label: null }] : now.map((label) => ({ space, label }));
  const at = shared.findIndex((s) => s.space === space);
  if (at < 0) return [...shared, ...mine];
  return [...shared.slice(0, at), ...mine, ...shared.slice(at).filter((s) => s.space !== space)];
}

/** What has to be fixed before the setting can be saved, as the daemon would say. */
export function mediaProblem({ tvs }: MediaSettings): string | null {
  if (tvs.enabled && tvs.interface.trim() === "") return t`Choose the network your TVs are on, under Shared media.`;
  return null;
}

/** The setting as it is sent. No port typed is the usual one. */
export function trimMedia(m: MediaSettings): MediaSettings {
  return { ...m, tvs: { ...m.tvs, interface: m.tvs.interface.trim(), name: m.tvs.name.trim(), port: m.tvs.port || TV_PORT } };
}

export type Line = { text: string; problem: boolean };

/** How the media server for TVs is doing; empty when it is off. `on`: its interface. */
export function tvLines(s: TvStatus, on: string): Line[] {
  switch (s.state) {
    case "off":
      return [];
    case "noNetwork":
      return [{ text: t`${on} was not found, is down, or has no IPv4 address. TVs can find this server again once ${on} is up and has an IPv4 address.`, problem: true }];
    case "failed":
      return [{ text: t`TVs can't find this server: ${{ why: s.problem ?? "" }}. apitorrent keeps trying.`, problem: true }];
    case "on": {
      const lines: Line[] = [{ text: t`TVs can find this server now. Its address is ${{ address: s.address ?? "" }}.`, problem: false }];
      if (s.playing > 0) lines.push({ text: plural(s.playing, { one: "# device is playing.", other: "# devices are playing." }), problem: false });
      if (s.public) {
        lines.push({
          text: t`This is a public internet address. Only devices on that network can connect, but in a data center those can be other people's servers.`,
          problem: true,
        });
      }
      return lines;
    }
  }
}
