// The "Make a pack" form, without its looks: what the server suggests, what was changed about
// it, what's wrong with it, and the request it becomes.

import { t } from "@lingui/core/macro";

import type { CreatePackRequest } from "../api/generated/CreatePackRequest";
import type { PackOrigin } from "../api/generated/PackOrigin";
import type { PackPreview } from "../api/generated/PackPreview";
import type { PackTorrent } from "../api/generated/PackTorrent";
import { isPathWithinRoots } from "./addTorrentModel";
import { draftProblem, NEW_TORRENT, optionsRequest, type OptionsDraft } from "./createTorrentModel";
import { tiersToText } from "./trackerTiers";

export interface PackDraft {
  name: string;
  savePath: string;
  /** The ids of the torrents that go in. */
  picked: ReadonlySet<string>;
  extras: boolean;
  /** Which of the torrents' origins the pack is for; `null`: not chosen yet. */
  origin: number | null;
  options: OptionsDraft;
  seed: boolean;
}

/** Whether a torrent's name says it is one episode, so the rest of its season can be found. The server reads it for real. */
export function looksLikeEpisode(name: string): boolean {
  return (
    /(^|[^a-z0-9])(s\d{1,3}[ ._-]?e\d{1,4}|\d{1,2}x\d{2,3}(?![a-z0-9]))/i.test(name) ||
    /^\[[^\]]+\].+?[ _]-[ _]+\d{1,4}(v\d)?([ _.[(]|$)/i.test(name)
  );
}

function fromOrigin(options: OptionsDraft, origin: PackOrigin): OptionsDraft {
  return { ...options, trackers: tiersToText(origin.trackers), private: origin.private, source: origin.source ?? "" };
}

export function newPackDraft(p: PackPreview): PackDraft {
  const { path: _path, seed, ...options } = NEW_TORRENT;
  const only = p.origins.length === 1 ? p.origins[0]! : null;
  const base: OptionsDraft = { ...options, format: p.format };
  return {
    name: p.name,
    savePath: p.savePath,
    picked: new Set(p.torrents.filter((x) => x.picked).map((x) => x.id)),
    extras: false,
    origin: only ? 0 : null,
    options: only ? fromOrigin(base, only) : base,
    seed,
  };
}

export function chooseOrigin(d: PackDraft, p: PackPreview, index: number): PackDraft {
  const origin = p.origins[index];
  return origin ? { ...d, origin: index, options: fromOrigin(d.options, origin) } : d;
}

export function togglePicked(d: PackDraft, id: string): PackDraft {
  const picked = new Set(d.picked);
  if (!picked.delete(id)) picked.add(id);
  return { ...d, picked };
}

function hostOf(url: string): string {
  try {
    return new URL(url).hostname || url;
  } catch {
    return url;
  }
}

/** Where an origin's torrents come from, such as "tracker.example, private". */
export function originLabel(o: PackOrigin): string {
  const hosts = [...new Set(o.trackers.flat().map(hostOf))];
  const parts = [hosts.length > 0 ? hosts.join(", ") : t`No tracker`];
  if (o.private) parts.push(t`private`);
  if (o.source) parts.push(t`source ${{ source: o.source }}`);
  return parts.join(" · ");
}

export function pickedTorrents(d: PackDraft, p: PackPreview): PackTorrent[] {
  return p.torrents.filter((x) => d.picked.has(x.id));
}

const two = (n: number) => String(n).padStart(2, "0");

/** "S01E05", "S01E05–E06", or "05"; "" for what isn't an episode. */
export function episodeLabel(x: PackTorrent): string {
  if (x.episodes.length === 0) return "";
  const first = x.episodes[0]!;
  const last = x.episodes.at(-1)!;
  if (x.season === null) return first === last ? two(first) : `${two(first)}–${two(last)}`;
  // oxlint-disable-next-line lingui/no-unlocalized-strings -- how releases write it everywhere
  return `S${two(x.season)}E${two(first)}${first === last ? "" : `–E${two(last)}`}`;
}

/** Numbers in a row as one: 3, 7, 8, 9 → "E03, E07–E09". */
function ranges(numbers: readonly number[], prefix: string): string {
  const out: string[] = [];
  for (let i = 0; i < numbers.length; i++) {
    const from = numbers[i]!;
    while (numbers[i + 1] === numbers[i]! + 1) i++;
    const to = numbers[i]!;
    out.push(from === to ? `${prefix}${two(from)}` : `${prefix}${two(from)}–${prefix}${two(to)}`);
  }
  return out.join(", ");
}

/**
 * The episodes that aren't among `torrents` though a later one is, by season: `null` when none
 * are, or when some aren't episodes. Nobody but a TV guide knows whether later ones exist.
 */
export function missingEpisodes(torrents: readonly PackTorrent[]): string | null {
  if (torrents.length === 0 || torrents.some((x) => x.episodes.length === 0)) return null;
  const seasons = new Map<number | null, Set<number>>();
  for (const x of torrents) {
    const have = seasons.get(x.season) ?? new Set<number>();
    for (const e of x.episodes) have.add(e);
    seasons.set(x.season, have);
  }
  const out: string[] = [];
  for (const [season, have] of seasons) {
    const all = [...have].sort((a, b) => a - b);
    const missing: number[] = [];
    // Numbers that don't start over each season say nothing about the ones before.
    for (let e = season === null ? all[0]! : 1; e < all.at(-1)!; e++) if (!have.has(e)) missing.push(e);
    // oxlint-disable-next-line lingui/no-unlocalized-strings -- how releases write it everywhere
    if (missing.length > 0) out.push(season === null ? ranges(missing, "") : `S${two(season)}: ${ranges(missing, "E")}`);
  }
  return out.length > 0 ? out.join("; ") : null;
}

/** What keeps the form from being sent, in words; `null` when nothing does. */
export function packProblem(d: PackDraft, storageRoots: readonly string[]): string | null {
  if (d.picked.size < 2) return t`Pick at least two torrents.`;
  if (d.name.trim() === "") return t`Give the pack a name.`;
  if (d.savePath.trim() === "") return t`Choose the folder to put it in.`;
  if (!isPathWithinRoots(d.savePath, storageRoots)) return t`The folder must be inside one of the space's storage folders: ${{ roots: storageRoots.join(", ") }}`;
  if (d.origin === null) return t`The torrents have different trackers or settings. Choose the pack's tracker.`;
  return draftProblem(d.options);
}

export function toPackRequest(p: PackPreview, d: PackDraft, copy: boolean): CreatePackRequest {
  return {
    // In the order shown.
    torrents: pickedTorrents(d, p).map((x) => x.id),
    name: d.name.trim(),
    savePath: d.savePath.trim(),
    ...optionsRequest(d.options),
    extras: d.extras,
    copy,
    seed: d.seed,
  };
}
