// What bringing a found client over in one click does: which space it goes into, what comes,
// what stays behind and why, and what has to happen first. Apart from the cards that show it
// (FoundClients), so it can be tested.

import { t as tr } from "@lingui/core/macro";

import type { ClientInstall } from "../api/generated/ClientInstall";
import type { ImportPreview } from "../api/generated/ImportPreview";
import type { ImportPreviewTorrent } from "../api/generated/ImportPreviewTorrent";
import type { ImportSkip } from "../api/generated/ImportSkip";
import type { SpaceContext } from "../api/generated/SpaceContext";
import { carried, importable, within } from "./clientImport";
import { clientInfo, clientName } from "./clients";
import type { NewSpaceSeed } from "./importDialog";

/** The space a client's torrents go into. */
export type Place =
  /** `slug` is null for the page's space, where spaces couldn't be loaded. */
  { kind: "existing"; slug: string | null; name: string } | { kind: "new"; slug: string; name: string };

/** What the choice of a space depends on. */
export interface Where {
  found: readonly ClientInstall[];
  ctx: SpaceContext | null;
  /** From the space editor: the new space it has so far. */
  seed: NewSpaceSeed | null;
}

/** Looks at what a client has, as the space (or a new one) would import it. */
export type Look = (slug: string | null, newSpace: boolean) => Promise<ImportPreview>;

/** At most 40 characters, as a slug may have. */
function numbered(slug: string, n: number): string {
  if (n === 1) return slug;
  const end = `-${n}`;
  return `${slug.slice(0, 40 - end.length).replace(/-+$/, "")}${end}`;
}

/**
 * What a space of its own is called: after the installation, or after the client where another
 * client's installation has the same name (both in one user's home folder, say).
 */
export function ownSpace(f: ClientInstall, found: readonly ClientInstall[]): { slug: string; name: string } {
  const shared = found.some((o) => o.client !== f.client && (o.torrents ?? 0) > 0 && o.suggestedSlug === f.suggestedSlug);
  return shared ? { slug: f.client, name: clientName(f.client) } : { slug: f.suggestedSlug, name: f.name };
}

/**
 * The space for `f`'s torrents, and what they are there. The page's own space when it has
 * some of them already, or when it is empty and no other client has torrents; else a space
 * of their own, as each installation gets. An empty space with the name theirs would get is
 * used: an earlier try may have made it.
 */
export async function placeFor(f: ClientInstall, { found, ctx, seed }: Where, look: Look): Promise<{ place: Place; preview: ImportPreview }> {
  const spaces = ctx?.spaces ?? [];
  const own = ownSpace(f, found);
  const taken = (slug: string) => spaces.find((s) => s.slug === slug);
  const fresh = async (slug: string, name: string) => ({ place: { kind: "new" as const, slug, name }, preview: await look(null, true) });
  if (seed) {
    let n = 1;
    while (seed.slug === "" && taken(numbered(own.slug, n))) n++;
    return fresh(seed.slug || numbered(own.slug, n), seed.name.trim() || own.name);
  }
  const here = async () => ({
    place: { kind: "existing" as const, slug: ctx?.current.slug ?? null, name: ctx?.current.name ?? "" },
    preview: await look(ctx?.current.slug ?? null, false),
  });
  const only = found.filter((o) => (o.torrents ?? 0) > 0).length === 1;
  if (!ctx?.serverAdmin || f.importedHere > 0 || (only && ctx.current.stats.torrents === 0)) return here();
  for (let n = 1; ; n++) {
    const slug = numbered(own.slug, n);
    const space = taken(slug);
    if (!space) return fresh(slug, n === 1 ? own.name : `${own.name} ${n}`);
    const preview = await look(slug, false);
    if (space.stats.torrents === 0 || preview.torrents.some((t) => t.present)) {
      return { place: { kind: "existing", slug, name: space.name }, preview };
    }
  }
}

/** What has to happen before the torrents can start here. */
export type Needs =
  | "nothing"
  /** The login of the client's web interface. */
  | "login"
  /** The client closed. */
  | "close"
  /** It runs and couldn't be asked: its message says why. */
  | "reach";

export interface Outlook {
  come: ImportPreviewTorrent[];
  /** Torrents that can't come over this way, and why. */
  left: ImportSkip[];
  /** Some are left because their files weren't found. */
  filesMissing: boolean;
  /** Already in the space. */
  here: number;
  /** Of those that come: running there, so they run here. */
  running: number;
  /** Stopped there, so they stay stopped. */
  stopped: number;
  /** How many of those that come are private, and their trackers' hosts. */
  private: number;
  privateHosts: string[];
  /** Some of its torrents are in a space other than the one it would go into. */
  elsewhere: boolean;
  needs: Needs;
}

/** `roots`: the storage roots a new space will have, when they were chosen already. */
export function outlook(f: ClientInstall, preview: ImportPreview, roots: string[] = []): Outlook {
  const come: ImportPreviewTorrent[] = [];
  const left: ImportSkip[] = [];
  let here = 0;
  let filesMissing = false;
  for (const t of preview.torrents) {
    if (t.present) here++;
    else if (!importable(t)) left.push({ name: t.name, reason: t.problem ?? "" });
    else if (!within(t.savePath, roots)) left.push({ name: t.name, reason: tr`${{ folder: t.savePath }} is outside the storage roots chosen for the new space` });
    else if (t.filesProblem !== null) {
      left.push({ name: t.name, reason: t.filesProblem });
      filesMissing = true;
    } else come.push(t);
  }
  const c = carried(come, null);
  return {
    come,
    left,
    filesMissing,
    here,
    running: c.running,
    stopped: come.length - c.running,
    private: come.filter((t) => t.private).length,
    privateHosts: c.privateHosts.map(([host]) => host),
    elsewhere: here === 0 && f.importedElsewhere > 0,
    needs: needs(f, preview, come),
  };
}

function needs(f: ClientInstall, { reach }: ImportPreview, come: readonly ImportPreviewTorrent[]): Needs {
  if (reach.state !== "needsLogin" && reach.state !== "unreachable") return "nothing";
  // A client that has to be closed may be running any torrent on its list.
  if (clientInfo(f.client).closeFirst) return come.some((t) => !t.leftover) ? "close" : "nothing";
  if (!come.some((t) => !t.paused)) return "nothing";
  return reach.state === "needsLogin" ? "login" : "reach";
}

/** Torrents with the same reason, together: the most first. */
export function byReason(left: readonly ImportSkip[]): { reason: string; names: string[] }[] {
  const groups = new Map<string, string[]>();
  for (const s of left) {
    const names = groups.get(s.reason);
    if (names) names.push(s.name);
    else groups.set(s.reason, [s.name]);
  }
  return [...groups].map(([reason, names]) => ({ reason, names })).sort((a, b) => b.names.length - a.names.length);
}
