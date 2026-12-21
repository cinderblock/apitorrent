import { describe, expect, test } from "bun:test";

import type { ClientInstall } from "../api/generated/ClientInstall";
import type { ClientReach } from "../api/generated/ClientReach";
import type { ImportPreview } from "../api/generated/ImportPreview";
import type { ImportPreviewTorrent } from "../api/generated/ImportPreviewTorrent";
import type { SpaceContext } from "../api/generated/SpaceContext";
import type { SpaceView } from "../api/generated/SpaceView";
import { byReason, outlook, placeFor, type Look } from "./oneClick";

const install = (over: Partial<ClientInstall> = {}): ClientInstall => ({
  client: "deluge",
  configDir: "/home/me/.config/deluge",
  name: "deluge",
  suggestedSlug: "deluge",
  running: true,
  units: [],
  controlPort: null,
  torrents: 2,
  problem: null,
  importedHere: 0,
  importedElsewhere: 0,
  ...over,
});

let n = 0;
const torrent = (over: Partial<ImportPreviewTorrent> = {}) =>
  ({
    id: String(n++),
    name: "iso",
    label: null,
    tags: [],
    trackers: [],
    savePath: "/srv/torrents",
    size: 1,
    progress: 1,
    paused: false,
    leftover: false,
    present: false,
    problem: null,
    filesProblem: null,
    private: false,
    limits: { downloadRate: 0, uploadRate: 0, maxConnections: null, uploadSlots: null },
    seedLimits: null,
    notCarried: [],
    ...over,
  }) as ImportPreviewTorrent;

const preview = (torrents: ImportPreviewTorrent[], reach: ClientReach = { state: "ready" }) => ({ torrents, reach, downloadLocation: null }) as unknown as ImportPreview;

const space = (slug: string, torrents: number) => ({ slug, name: slug.toUpperCase(), stats: { torrents } }) as SpaceView;
const context = (spaces: SpaceView[], serverAdmin = true): SpaceContext => ({ current: spaces[0]!, spaces, serverAdmin });

/** Looks that find `present` already in the spaces named. */
const looking = (...present: string[]): Look => async (slug) => preview([torrent({ present: present.includes(slug ?? "") })]);

describe("the space a found client goes into", () => {
  const place = async (f: ClientInstall, found: ClientInstall[], ctx: SpaceContext | null, look = looking()) => (await placeFor(f, { found, ctx, seed: null }, look)).place;

  test("the only client goes into the page's space while that is empty", async () => {
    const f = install();
    // Another client with no torrents doesn't count.
    const found = [f, install({ client: "transmission", torrents: 0 })];
    expect(await place(f, found, context([space("default", 0)]))).toMatchObject({ kind: "existing", slug: "default" });
  });

  test("it gets a space of its own when the page's has torrents, or other clients do", async () => {
    const f = install();
    const own = { kind: "new", slug: "deluge", name: "deluge" } as const;
    expect(await place(f, [f], context([space("default", 5)]))).toEqual(own);
    const other = install({ client: "transmission", name: "tv", suggestedSlug: "tv" });
    expect(await place(f, [f, other], context([space("default", 0)]))).toEqual(own);
  });

  test("two clients with one name get spaces named after the client", async () => {
    const f = install({ name: "me", suggestedSlug: "me" });
    const found = [f, install({ client: "transmission", name: "me", suggestedSlug: "me" })];
    expect(await place(f, found, context([space("default", 0)]))).toEqual({ kind: "new", slug: "deluge", name: "Deluge" });
    expect(await place(found[1]!, found, context([space("default", 0), space("deluge", 3)]))).toEqual({ kind: "new", slug: "transmission", name: "Transmission" });
  });

  test("the rest of a part of it follows that part", async () => {
    const here = install({ importedHere: 1 });
    expect(await place(here, [here], context([space("default", 5)]))).toMatchObject({ slug: "default" });
    const f = install({ importedElsewhere: 1 });
    expect(await place(f, [f], context([space("default", 5), space("deluge", 1)]), looking("deluge"))).toMatchObject({ kind: "existing", slug: "deluge" });
  });

  test("a space with that name is used when empty, and left alone when it holds something else", async () => {
    const f = install();
    const made = context([space("default", 5), space("deluge", 0)]);
    expect(await place(f, [f], made)).toMatchObject({ kind: "existing", slug: "deluge" });
    const other = context([space("default", 5), space("deluge", 9)]);
    expect(await place(f, [f], other)).toEqual({ kind: "new", slug: "deluge-2", name: "deluge 2" });
    const long = install({ suggestedSlug: "a".repeat(40) });
    const full = context([space("default", 5), space("a".repeat(40), 9)]);
    expect(await place(long, [long], full)).toMatchObject({ slug: `${"a".repeat(38)}-2` });
  });

  test("someone who can't make spaces gets the page's", async () => {
    const f = install();
    expect(await place(f, [f, install({ client: "transmission" })], context([space("tv", 5)], false))).toMatchObject({ slug: "tv" });
    expect(await place(f, [f], null)).toMatchObject({ kind: "existing", slug: null });
  });

  test("from the space editor, the new space, named after the client until it has a name", async () => {
    const f = install();
    const ctx = context([space("default", 0), space("deluge", 3)]);
    const seed = { name: "", slug: "", description: "", settings: {} as never };
    expect((await placeFor(f, { found: [f], ctx, seed }, looking())).place).toEqual({ kind: "new", slug: "deluge-2", name: "deluge" });
    expect((await placeFor(f, { found: [f], ctx, seed: { ...seed, name: "TV", slug: "tv" } }, looking())).place).toEqual({ kind: "new", slug: "tv", name: "TV" });
  });
});

describe("what one click does", () => {
  test("counts what comes, and says why the rest doesn't", () => {
    const o = outlook(
      install(),
      preview([
        torrent({ private: true, trackers: ["tracker.example.org"] }),
        torrent({ paused: true }),
        torrent({ present: true }),
        torrent({ name: "outside", problem: "/mnt is outside" }),
        torrent({ name: "gone", filesProblem: "its files aren't in /srv" }),
      ]),
    );
    expect([o.come.length, o.running, o.stopped, o.here]).toEqual([2, 1, 1, 1]);
    expect(o.left.map((l) => l.name)).toEqual(["outside", "gone"]);
    expect(o.filesMissing).toBe(true);
    expect([o.private, o.privateHosts]).toEqual([1, ["tracker.example.org"]]);
    expect(o.needs).toBe("nothing");
  });

  test("the storage roots typed for a new space hold", () => {
    const o = outlook(install(), preview([torrent(), torrent({ name: "other", savePath: "/mnt/b" })]), ["/srv"]);
    expect(o.come.length).toBe(1);
    expect(o.left[0]?.name).toBe("other");
  });

  test("it asks only for what it needs", () => {
    const login: ClientReach = { state: "needsLogin" };
    const shut: ClientReach = { state: "unreachable", message: "no answer" };
    const needs = (f: ClientInstall, reach: ClientReach, ...torrents: ImportPreviewTorrent[]) => outlook(f, preview(torrents, reach)).needs;
    const qb = install({ client: "qbittorrent" });
    expect(needs(qb, login, torrent())).toBe("login");
    expect(needs(qb, shut, torrent())).toBe("reach");
    expect(needs(qb, login, torrent({ paused: true }))).toBe("nothing");
    const ut = install({ client: "utorrent" });
    expect(needs(ut, shut, torrent({ paused: true }))).toBe("close");
    expect(needs(ut, shut, torrent({ paused: true, leftover: true }))).toBe("nothing");
    expect(needs(ut, { state: "notRunning" }, torrent())).toBe("nothing");
  });

  test("a client imported into some other space isn't offered again", () => {
    expect(outlook(install({ importedElsewhere: 2 }), preview([torrent()])).elsewhere).toBe(true);
    expect(outlook(install({ importedElsewhere: 2 }), preview([torrent({ present: true })])).elsewhere).toBe(false);
  });

  test("reasons are said once, the most common first", () => {
    const left = [
      { name: "a", reason: "x" },
      { name: "b", reason: "y" },
      { name: "c", reason: "y" },
    ];
    expect(byReason(left)).toEqual([
      { reason: "y", names: ["b", "c"] },
      { reason: "x", names: ["a"] },
    ]);
  });
});
