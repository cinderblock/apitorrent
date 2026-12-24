import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

import type { AppInfo, PluginCaller, PluginManifest, TorrentDetail, TorrentSummary } from "@apitorrent/plugin-sdk";
import { readParams } from "@apitorrent/plugin-sdk/form";
import { ApitorrentError, createTestHost, type Control } from "@apitorrent/plugin-sdk/testing";

import plugin, { QB_VERSION, WEBAPI_VERSION } from "../src/index";
import {
  preferences,
  qbHash,
  qbState,
  queuePlaces,
  rateLimits,
  serverStats,
  splitAddress,
  topFolder,
  torrentInfo,
  torrentPeers,
  torrentTrackers,
} from "../src/map";
import { cleanPath, joinPath, relativeSavePath } from "../src/paths";
import manifestJson from "../manifest.json";

const manifest = manifestJson as unknown as PluginManifest;
const DOWNLOADS = "/data/torrents";
const TOKEN = "apt_full_token";
const READ_TOKEN = "apt_read_token";
const MAGNET_HASH = "c9e15763f722f23e98a29decdfae341b98d53056";
const MAGNET = `magnet:?xt=urn:btih:${MAGNET_HASH}&dn=Show.S01E02.1080p`;
const MAGNET2 = `magnet:?xt=urn:btih:${"d".repeat(40)}&dn=Other`;
/** Not a real torrent: the test host takes any bytes, and names them by their SHA-1. */
const TORRENT = new TextEncoder().encode("d8:announce26:https://tracker.example/ann4:infod4:name12:Some.Release6:lengthi1048576eee");

const admin: PluginCaller = { userId: "u1", userName: "alice", role: "admin", mayWrite: true };
const reader: PluginCaller = { userId: "u2", userName: "bob", role: "viewer", mayWrite: false };

async function sha1(bytes: Uint8Array): Promise<string> {
  const d = await crypto.subtle.digest("SHA-1", bytes as Uint8Array<ArrayBuffer>);
  return Array.from(new Uint8Array(d), (b) => b.toString(16).padStart(2, "0")).join("");
}

/**
 * A test host that behaves like apitorrent for this plugin: added torrents show up in the
 * list (with details), and controls change them. `refuse` says why a control fails.
 */
function app(refuse: (c: Control, t: TorrentSummary | undefined) => string | undefined = () => undefined) {
  const details: Record<string, TorrentDetail> = {};
  const host = createTestHost<{ downloadHosts: string[]; categorySavePaths: boolean }>({
    manifest,
    torrents: [],
    // A torrent's details are there from the moment it is added, also within the request.
    details: new Proxy(details, {
      get(all, id) {
        sync();
        return Reflect.get(all, id);
      },
    }),
    app: { downloadDir: DOWNLOADS },
    stats: { totalDownloaded: 4_000, totalUploaded: 5_000, connections: 4, dhtNodes: 300, freeSpace: 1_000_000 },
    pieces: { [MAGNET_HASH]: [2, 1, 0, 3] },
    torrentFiles: { [MAGNET_HASH]: TORRENT },
    tokens: { [TOKEN]: admin, [READ_TOKEN]: reader },
    addPeers: (_, peers) => {
      if (refusePeers) throw new ApitorrentError("private_torrent", "its peers come from its tracker alone");
      const outcome = (p: string) => (p.startsWith("192.0.2.66:") ? "banned" : "connecting");
      return { peers: peers.map((address) => ({ address, outcome: outcome(address), detail: null })) };
    },
    setCertificate: (_, c) => {
      if (c?.certificate.startsWith("not")) throw new ApitorrentError("certificate_unreadable", "it can't be read");
      return null;
    },
    control: (c) => {
      const why = refuse(c, host.torrents.find((t) => t.id === c.id));
      if (why) throw new ApitorrentError("invalid_request", why);
    },
  });
  let seenAdded = 0;
  let seenControls = 0;
  let seenRemoved = 0;
  const sync = () => {
    for (const a of host.added.slice(seenAdded)) {
      const name = a.magnet ? /dn=([^&]+)/.exec(a.magnet)?.[1] ?? a.id : `Release ${a.id.slice(0, 8)}`;
      const summary: TorrentSummary = {
        id: a.id,
        name,
        infoHashV1: a.id,
        infoHashV2: null,
        state: a.paused ? "paused" : "downloading",
        progress: 0.25,
        size: 1_048_576,
        piecesHave: 16,
        piecesTotal: 64,
        downloaded: 262_144,
        uploaded: 0,
        downloadRate: a.paused ? 0 : 65_536,
        uploadRate: 0,
        peers: 4,
        seeds: 3,
        addedAt: 1_762_660_000_000,
        completedAt: null,
        importedAt: null,
        label: a.label ?? null,
        tags: [...(a.tags ?? [])].sort(),
        savePath: joinPath(DOWNLOADS, a.savePath ?? ""),
        private: true,
        error: null,
        queuePosition: 0,
        forced: false,
        group: null,
        supersededBy: null,
        supersededByUpdate: false,
        waitingIn: null,
        leftoverIn: null, root: null, unfinishedDir: null, lowSpaceOn: null, reservation: null, allSkipped: false,
        certificateProblem: null, network: "internet",
      };
      host.torrents.push(summary);
      details[a.id] = {
        summary,
        files: [{ index: 0, path: `${name}.mkv`, length: 1_048_576, priority: 4, progress: 0.25, placement: "save", sequential: false }],
        webSeeds: ["https://files.example/"],
        trackers: [["https://tracker.example/announce"]],
        comment: null,
        createdBy: null,
        creationDate: null,
        pieceLength: 16_384,
        magnet: a.magnet ?? `magnet:?xt=urn:btih:${a.id}`,
        unwantedPolicy: "hold",
        limits: { downloadRate: 0, uploadRate: 0, maxConnections: null },
        naming: "portable",
        peers: [
          { address: "192.0.2.7:51413", client: "Client 1.0", progress: 1, downloadRate: 65_536, uploadRate: 0, downloaded: 262_144, uploaded: 0, flags: "OIiUE", country: "NL" },
        ],
        countriesFrom: "geoip",
        firstLast: false,
        superSeed: false,
        trackerStatus: [{ url: "https://tracker.example/announce", tier: 0, peers: 7, seeders: 5, leechers: 2, error: null, warning: null, nextAnnounceAt: null, unused: false }],
        seedLimits: null,
        effectiveSeedLimits: { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" },
        seedingSecs: 0,
        seedLimitReached: false,
      };
    }
    seenAdded = host.added.length;
    for (const c of host.controls.slice(seenControls)) {
      const t = host.torrents.find((x) => x.id === c.id);
      if (!t) continue;
      if (c.action === "setLabel") t.label = c.label ?? null;
      if (c.action === "editTags") {
        const kept = (c.edit?.set ?? t.tags).filter((x) => !c.edit?.remove?.includes(x));
        t.tags = [...new Set([...kept, ...(c.edit?.add ?? [])])].sort();
      }
      if (c.action === "forceStart") {
        t.forced = c.on!;
        if (c.on && t.state === "paused") t.state = "downloading";
      }
      if (c.action === "setName") t.name = c.name!;
      if (c.action === "move") t.savePath = joinPath(DOWNLOADS, c.savePath!);
      if (c.action === "rename") {
        for (const f of details[t.id]!.files) {
          if (f.path === c.from) f.path = c.to!;
          else if (f.path.startsWith(`${c.from}/`)) f.path = c.to! + f.path.slice(c.from!.length);
        }
      }
      if (c.action === "setFilePriorities") {
        for (const f of c.files!) details[t.id]!.files[f.index]!.priority = f.priority;
      }
      if (c.action === "setSequential") for (const f of details[t.id]!.files) f.sequential = c.on!;
      if (c.action === "setFirstLast") details[t.id]!.firstLast = c.on!;
      if (c.action === "setSuperSeed") details[t.id]!.superSeed = c.on!;
      if (c.action === "setTrackers") details[t.id]!.trackers = c.tiers!.filter((tier) => tier.length);
      if (c.action === "pause") t.state = "paused";
      if (c.action === "resume") t.state = "downloading";
      if (c.action === "setSeedLimits") {
        const l = c.limits ? { ratio: c.limits.ratio ?? 0, seedMinutes: c.limits.seedMinutes ?? 0, idleMinutes: c.limits.idleMinutes ?? 0, action: c.limits.action ?? "pause" } : null;
        details[t.id]!.seedLimits = l;
        details[t.id]!.effectiveSeedLimits = l ?? { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" };
      }
      if (c.action === "setRateLimits") {
        details[t.id]!.limits = { ...details[t.id]!.limits, downloadRate: c.download ?? 0, uploadRate: c.upload ?? 0 };
      }
    }
    seenControls = host.controls.length;
    for (const r of host.removed.slice(seenRemoved)) {
      const i = host.torrents.findIndex((t) => t.id === r.id);
      if (i >= 0) host.torrents.splice(i, 1);
    }
    seenRemoved = host.removed.length;
  };
  return { host, details, sync };
}

interface Step {
  name: string;
  method: "GET" | "POST";
  path: string;
  form?: Record<string, string>;
  multipart?: { name: string; value?: string; filename?: string; file?: string }[];
  signedIn?: boolean;
  keepCookie?: boolean;
  expect: {
    status: number;
    body?: string;
    bodyMatches?: string;
    cookie?: string;
    object?: Record<string, string>;
    /** Fields of objects inside the answer, by their path: `/` between the keys, themselves URL-encoded. */
    at?: Record<string, Record<string, string>>;
    objectOfObjects?: Record<string, string>;
    arrayOf?: Record<string, string>;
    count?: number;
    json?: unknown;
  };
}

interface Fixture {
  client: string;
  source: string;
  multipart: { boundary: string; file: string; field: string };
  hash: "magnet" | "torrent";
  steps: Step[];
}

function expectFields(value: unknown, fields: Record<string, string>, where: string) {
  expect(value, where).toBeObject();
  for (const [k, type] of Object.entries(fields)) {
    expect(typeof (value as Record<string, unknown>)[k], `${where}: field ${k}`).toBe(type);
  }
}

const fixtures = readdirSync(join(import.meta.dir, "fixtures"))
  .filter((f) => f.endsWith(".json"))
  .map((f) => JSON.parse(readFileSync(join(import.meta.dir, "fixtures", f), "utf8")) as Fixture);

describe("pinned client conversations", () => {
  for (const fx of fixtures) {
    test(fx.client, async () => {
      const { host, sync } = app();
      await host.start(plugin);
      const torrentId = await sha1(TORRENT);
      // `$HASH` is the torrent the conversation is about: the magnet's, or the file's.
      const hash = fx.hash === "torrent" ? torrentId : MAGNET_HASH;
      const subst = (s: string) =>
        s
          .replaceAll("$TOKEN", TOKEN)
          .replaceAll("$MAGNET2", MAGNET2)
          .replaceAll("$MAGNET", MAGNET)
          .replaceAll("$HASH", hash)
          .replaceAll("$DOWNLOADS", DOWNLOADS);
      let sid: string | null = null;
      for (const step of fx.steps) {
        const headers = new Headers();
        let body: BodyInit | undefined;
        if (step.form) {
          headers.set("content-type", "application/x-www-form-urlencoded");
          body = new URLSearchParams(Object.entries(step.form).map(([k, v]) => [k, subst(v)])).toString();
        } else if (step.multipart) {
          const enc = new TextEncoder();
          const chunks: Uint8Array[] = [];
          for (const p of step.multipart) {
            const header = (p.file ? fx.multipart.file : fx.multipart.field)
              .replace("{name}", p.name)
              .replace("{filename}", subst(p.filename ?? ""))
              .replace("{length}", String(p.file ? TORRENT.length : enc.encode(subst(p.value ?? "")).length));
            chunks.push(enc.encode(`--${fx.multipart.boundary}\r\n${header}\r\n\r\n`));
            chunks.push(p.file ? TORRENT : enc.encode(subst(p.value ?? "")));
            chunks.push(enc.encode("\r\n"));
          }
          chunks.push(enc.encode(`--${fx.multipart.boundary}--\r\n`));
          headers.set("content-type", `multipart/form-data; boundary=${fx.multipart.boundary}`);
          body = new Uint8Array(await new Blob(chunks as BlobPart[]).arrayBuffer());
        }
        if (sid && step.signedIn !== false) headers.set("cookie", `SID=${sid}`);
        const r = await host.request(step.method, subst(step.path), { caller: null, headers, body });
        sync();
        const where = `${fx.client}: ${step.name}`;
        expect(r.status, where).toBe(step.expect.status);
        const raw = await r.text();
        if (step.expect.body !== undefined) expect(raw, where).toBe(step.expect.body);
        if (step.expect.bodyMatches) expect(raw, where).toMatch(new RegExp(step.expect.bodyMatches));
        const setCookie = r.headers.get("set-cookie");
        if (step.expect.cookie) {
          const m = new RegExp(`(?:^|,\\s*)${step.expect.cookie}=([^;]+)`).exec(setCookie ?? "");
          expect(m, `${where}: Set-Cookie ${setCookie}`).not.toBeNull();
          sid = m![1]!;
        } else if (setCookie?.startsWith("SID=;") && !step.keepCookie) {
          sid = null;
        }
        const e = step.expect;
        if (e.object || e.at || e.objectOfObjects || e.arrayOf || e.count !== undefined || e.json !== undefined) {
          const v = JSON.parse(raw);
          if (e.json !== undefined) expect(v, where).toEqual(e.json);
          if (e.object) expectFields(v, e.object, where);
          for (const [path, fields] of Object.entries(e.at ?? {})) {
            const inner = subst(path).split("/").reduce((o, k) => o?.[decodeURIComponent(k)], v);
            expectFields(inner, fields, `${where}: ${path}`);
          }
          if (e.objectOfObjects) for (const [k, o] of Object.entries(v)) expectFields(o, e.objectOfObjects, `${where} [${k}]`);
          if (e.arrayOf) {
            expect(Array.isArray(v), where).toBe(true);
            for (const item of v) expectFields(item, e.arrayOf, where);
          }
          if (e.count !== undefined) expect(v.length, where).toBe(e.count);
        }
      }
      await host.stop();
    });
  }
});

describe("what the conversations leave behind", () => {
  test("Sonarr's adds land in apitorrent with its label, limits and tags", async () => {
    const { host, sync } = app();
    await host.start(plugin);
    const login = await host.request("POST", "/api/v2/auth/login", {
      caller: null,
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: `username=sonarr&password=${TOKEN}`,
    });
    const sid = /SID=([^;]+)/.exec(login.headers.get("set-cookie") ?? "")![1]!;
    const call = async (path: string, form: Record<string, string>) => {
      const r = await host.request("POST", path, {
        caller: null,
        headers: { cookie: `SID=${sid}`, "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams(form).toString(),
      });
      sync();
      return r;
    };
    expect((await call("/api/v2/torrents/createCategory", { category: "tv", savePath: `${DOWNLOADS}/tv` })).status).toBe(200);
    expect(await (await call("/api/v2/torrents/add", { urls: MAGNET, category: "tv", tags: "a, b" })).text()).toBe("Ok.");
    // The category's folder, relative to the download directory; the label is the category.
    expect(host.added[0]).toMatchObject({ magnet: MAGNET, label: "tv", savePath: "tv", tags: ["a", "b"], paused: false });
    expect(host.added[0]?.topFolder).toBeUndefined();
    await call("/api/v2/torrents/setShareLimits", { hashes: MAGNET_HASH, ratioLimit: "1.5", seedingTimeLimit: "-1", inactiveSeedingTimeLimit: "30" });
    await call("/api/v2/torrents/setShareLimits", { hashes: "all", ratioLimit: "-2", seedingTimeLimit: "-2" });
    await call("/api/v2/torrents/pause", { hashes: MAGNET_HASH.toUpperCase() });
    expect(host.controls.map((c) => [c.action, c.limits])).toEqual([
      ["setSeedLimits", { ratio: 1.5, seedMinutes: 0, idleMinutes: 30, action: "pause" }],
      ["setSeedLimits", null],
      ["pause", undefined],
    ]);
    const info = await (await host.request("GET", "/api/v2/torrents/info", { caller: null, headers: { cookie: `SID=${sid}` } })).json();
    expect(info[0]).toMatchObject({
      hash: MAGNET_HASH,
      category: "tv",
      tags: "a, b",
      state: "pausedDL",
      save_path: `${DOWNLOADS}/tv`,
      content_path: `${DOWNLOADS}/tv/Show.S01E02.1080p.mkv`,
      ratio_limit: -1,
      seeding_time_limit: -1,
    });
    await host.stop();
  });

  test("an http .torrent URL is fetched only from hosts an admin allowed", async () => {
    const details: Record<string, TorrentDetail> = {};
    let fetched = 0;
    const host = createTestHost({
      manifest,
      details,
      app: { downloadDir: DOWNLOADS },
      settings: { downloadHosts: ["http://127.0.0.1:9696"] },
      fetch: () => {
        fetched++;
        return new Response(TORRENT);
      },
    });
    await host.start(plugin);
    const add = (url: string) =>
      host.request("POST", "/api/v2/torrents/add", {
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ urls: url }).toString(),
      });
    expect(await (await add("http://127.0.0.1:9696/1/download?apikey=x")).text()).toBe("Ok.");
    expect(await (await add("http://192.168.1.9:9117/dl/2")).text()).toBe("Fails.");
    expect(fetched).toBe(1);
    expect(host.added).toHaveLength(1);
    await host.stop();
  });
});

/** Have apitorrent refuse added peers, as it does for a private torrent. */
let refusePeers = false;

/** The plugin running over `app()`, with one magnet added, called as an admin. */
async function running(refuse?: Parameters<typeof app>[0]) {
  const a = app(refuse);
  await a.host.start(plugin);
  const call = async (method: "GET" | "POST", path: string, form?: Record<string, string>, caller: PluginCaller = admin) => {
    const r = await a.host.request(method, `/api/v2/${path}`, {
      caller,
      headers: form ? { "content-type": "application/x-www-form-urlencoded" } : {},
      body: form && new URLSearchParams(form).toString(),
    });
    a.sync();
    return { status: r.status, text: await r.text() };
  };
  const post = (path: string, form: Record<string, string> = {}, caller?: PluginCaller) => call("POST", path, form, caller);
  const get = async (path: string) => JSON.parse((await call("GET", path)).text);
  expect((await post("torrents/add", { urls: MAGNET, tags: "a,b" })).text).toBe("Ok.");
  a.host.controls.length = 0;
  return { ...a, call, post, get, torrent: a.host.torrents[0]!, detail: a.details[MAGNET_HASH]! };
}

/** The controls since the last time, without the torrent's id. */
function taken(host: { controls: Control[] }) {
  return host.controls.map(({ id: _, ...c }) => c);
}

describe("changes reach apitorrent", () => {
  const H = MAGNET_HASH;

  test("recheck, announce, set location, and rename", async () => {
    const { host, post, detail } = await running();
    detail.files = [
      { ...detail.files[0]!, path: "Show/S01/a.mkv" },
      { ...detail.files[0]!, index: 1, path: "Show/S01/b.mkv" },
    ];
    const done = async (path: string, form: Record<string, string>) =>
      expect([path, await post(path, form)]).toEqual([path, { status: 200, text: "Ok." }]);
    await done("torrents/recheck", { hashes: H });
    await done("torrents/reannounce", { hashes: "all" });
    await done("torrents/setLocation", { hashes: H, location: `${DOWNLOADS}/tv/new` });
    await done("torrents/setLocation", { hashes: H, location: ` ${DOWNLOADS}/ ` });
    await done("torrents/setSavePath", { id: H, path: `${DOWNLOADS}/films` });
    await done("torrents/rename", { hash: H, name: " New\nname " });
    await done("torrents/renameFile", { hash: H, oldPath: "Show/S01/a.mkv", newPath: "Show/S01//c.mkv" });
    await done("torrents/renameFolder", { hash: H, oldPath: "Show/S01/", newPath: "Show/Season 1" });
    expect(taken(host)).toEqual([
      { action: "recheck" },
      { action: "announce" },
      { action: "move", savePath: "tv/new" },
      { action: "move", savePath: "" },
      { action: "move", savePath: "films" },
      { action: "setName", name: "New name" },
      { action: "rename", from: "Show/S01/a.mkv", to: "Show/S01/c.mkv" },
      { action: "rename", from: "Show/S01", to: "Show/Season 1" },
    ]);
    await host.stop();
  });

  test("what can't be done is an error that says why, never a success", async () => {
    const { host, post, detail } = await running();
    detail.files[0]!.path = "Show/a.mkv";
    const cases: [string, Record<string, string>, number, RegExp][] = [
      ["torrents/recheck", {}, 400, /hashes/],
      ["torrents/pause", {}, 400, /hashes/],
      ["torrents/setForceStart", { hashes: H }, 400, /value/],
      ["torrents/addTags", { hashes: H }, 400, /tags/],
      ["torrents/addTags", { hashes: H, tags: "x".repeat(101) }, 409, /100 characters/],
      ["torrents/add", { urls: MAGNET2, tags: "x".repeat(101) }, 409, /100 characters/],
      ["torrents/setLocation", { hashes: H }, 400, /location/],
      ["torrents/setLocation", { hashes: H, location: " " }, 400, /empty/],
      ["torrents/setLocation", { hashes: H, location: "/somewhere/else" }, 409, /inside.*\/data\/torrents/],
      ["torrents/setLocation", { hashes: H, location: `${DOWNLOADS}/../etc` }, 409, /inside/],
      ["torrents/rename", { hash: H, name: " " }, 409, /name/],
      ["torrents/rename", { hash: "0".repeat(40), name: "x" }, 404, /Not Found/],
      ["torrents/renameFile", { hash: H, oldPath: "Show", newPath: "Other" }, 409, /No such file/],
      ["torrents/renameFile", { hash: H, oldPath: "Show/a.mkv", newPath: "/etc/x" }, 409, /Absolute/],
      ["torrents/renameFile", { hash: H, oldPath: "Show/a.mkv", newPath: "./" }, 409, /empty/],
      ["torrents/renameFolder", { hash: H, oldPath: "Show/a.mkv", newPath: "Other" }, 409, /No such folder/],
      ["transfer/setSpeedLimitsMode", { mode: "on" }, 400, /mode/],
      // Not supported, and says so.
      ["torrents/setDownloadPath", { id: H, path: `${DOWNLOADS}/x` }, 404, /Not Found/],
      ["app/setPreferences", { json: "{}" }, 404, /Not Found/],
      ["torrents/setAutoManagement", { hashes: H, enable: "true" }, 404, /Not Found/],
      ["torrents/addPeers", { hashes: H }, 400, /peers/],
      ["torrents/addPeers", { peers: "192.0.2.1:1" }, 400, /hashes/],
      ["torrents/addPeers", { hashes: H, peers: "192.0.2.1|tracker.example:1|2001:db8::1:1|192.0.2.256:1|192.0.2.1:0|[192.0.2.1]:1" }, 400, /^No valid peers were specified$/],
      ["torrents/add", { urls: MAGNET2, stopCondition: "MetadataReceived" }, 409, /Add it paused/],
      ["torrents/add", { urls: MAGNET2, stopCondition: "FilesChecked" }, 409, /after its files are checked/],
      ["torrents/add", { urls: MAGNET2, shareLimitsMode: "MatchAll" }, 409, /first limit/],
      ["torrents/setShareLimits", { hashes: H, shareLimitAction: "Explode" }, 400, /Unknown/],
      ["torrents/setShareLimits", { hashes: H, shareLimitAction: "EnableSuperSeeding" }, 409, /Super seeding/],
      ["torrents/createCategory", { category: "x", downloadPathEnabled: "true" }, 409, /unfinished files/],
      ["torrents/setSuperSeeding", { hashes: H }, 400, /value/],
      ["torrents/filePrio", { hash: H, id: "0", priority: "3" }, 400, /Priority/],
      ["torrents/filePrio", { hash: H, id: "a", priority: "1" }, 400, /integers/],
      ["torrents/filePrio", { hash: H, id: "0|9", priority: "1" }, 409, /not valid: 9/],
      ["torrents/filePrio", { hash: "0".repeat(40), id: "0", priority: "1" }, 404, /Not Found/],
      ["torrents/editTracker", { hash: H, origUrl: "https://tracker.example/announce", newUrl: "nonsense" }, 400, /invalid/],
      ["torrents/removeTrackers", { hash: H, urls: "https://nowhere.example/" }, 409, /No trackers/],
      ["transfer/setDownloadLimit", {}, 400, /limit/],
      ["transfer/setDownloadLimit", { limit: "fast" }, 400, /limit/],
      ["transfer/banPeers", { peers: "192.0.2.1" }, 400, /address with a port/],
    ];
    for (const [path, form, status, message] of cases) {
      const r = await post(path, form);
      const where = `${path} ${JSON.stringify(form)}: ${r.text}`;
      expect(r.status, where).toBe(status);
      expect(r.text, where).toMatch(message);
    }
    expect(taken(host)).toEqual([]);
    expect(host.added).toHaveLength(1);
    // As in qBittorrent, a list of hashes may name torrents that aren't there.
    expect((await post("torrents/recheck", { hashes: "0".repeat(40) })).status).toBe(200);
    await host.stop();
  });

  test("a refusal doesn't keep the other torrents from it", async () => {
    const { host, post } = await running((c) => (c.id === H && c.action !== "announce" ? "its files are already being moved" : undefined));
    await post("torrents/add", { urls: MAGNET2 });
    const r = await post("torrents/setLocation", { hashes: "all", location: `${DOWNLOADS}/tv` });
    expect(r).toEqual({ status: 409, text: "Show.S01E02.1080p: its files are already being moved" });
    expect(host.controls).toEqual([{ id: "d".repeat(40), action: "move", savePath: "tv" }]);
    await host.stop();
  });

  test("reannounce: a torrent that hasn't started announces when it does", async () => {
    const { host, post, torrent } = await running((c, t) =>
      c.action === "announce" && t?.state !== "downloading" ? "it isn't running" : undefined);
    for (const state of ["metadata", "queued", "checking", "moving"] as const) {
      torrent.state = state;
      expect((await post("torrents/reannounce", { hashes: H })).status, state).toBe(200);
    }
    torrent.state = "paused";
    expect(await post("torrents/reannounce", { hashes: H })).toEqual({ status: 409, text: "Show.S01E02.1080p: it isn't running" });
    // One that did announce is enough.
    await post("torrents/add", { urls: MAGNET2 });
    expect((await post("torrents/reannounce", { hashes: "all" })).status).toBe(200);
    await host.stop();
  });

  test("a magnet link without its metadata is skipped by recheck", async () => {
    const { host, post, torrent } = await running();
    torrent.piecesTotal = 0;
    expect((await post("torrents/recheck", { hashes: H })).status).toBe(200);
    expect(taken(host)).toEqual([]);
    await host.stop();
  });

  test("force start, and what ends it", async () => {
    const { host, post, get, torrent } = await running();
    const state = async () => {
      const [i] = await get("torrents/info");
      return [i.state, i.force_start];
    };
    await post("torrents/pause", { hashes: H });
    await post("torrents/setForceStart", { hashes: H, value: "true" });
    expect(await state()).toEqual(["forcedDL", true]);
    await post("torrents/setForceStart", { hashes: H, value: "false" });
    expect(await state()).toEqual(["downloading", false]);
    torrent.forced = true;
    await post("torrents/resume", { hashes: H });
    expect(await state()).toEqual(["downloading", false]);
    await host.stop();
  });

  test("tags are the torrents' own, and a made one stays listed until it is deleted", async () => {
    const { host, post, get, torrent } = await running();
    expect(torrent.tags).toEqual(["a", "b"]);
    await post("torrents/addTags", { hashes: H, tags: "c, a" });
    expect(torrent.tags).toEqual(["a", "b", "c"]);
    await post("torrents/removeTags", { hashes: H, tags: "a" });
    expect(torrent.tags).toEqual(["b", "c"]);
    await post("torrents/createTags", { tags: "made" });
    // One put on in apitorrent itself.
    torrent.tags = [...torrent.tags, "web"];
    expect(await get("torrents/tags")).toEqual(["a", "b", "c", "made", "web"]);
    expect((await get("sync/maindata")).tags).toEqual(["a", "b", "c", "made", "web"]);
    expect(await get("torrents/info?tag=web")).toHaveLength(1);
    await post("torrents/deleteTags", { tags: "web,made,b" });
    expect(torrent.tags).toEqual(["c"]);
    expect(await get("torrents/tags")).toEqual(["a", "c"]);
    await post("torrents/setTags", { hashes: H, tags: "x,y" });
    expect(torrent.tags).toEqual(["x", "y"]);
    await post("torrents/removeTags", { hashes: H });
    expect(torrent.tags).toEqual([]);
    await host.stop();
  });

  test("tags an older version kept move onto their torrents", async () => {
    const { host, sync } = app((c) => (c.id === "2".repeat(40) ? "not now" : undefined));
    const at = (id: string) => ({ id, tags: ["here"], name: id }) as TorrentSummary;
    host.torrents.push(at(H), at("2".repeat(40)));
    host.kv.set("tags", ["old", "empty"]);
    host.kv.set(`torrent-tags:${H}`, ["old", "older"]);
    host.kv.set(`torrent-tags:${"1".repeat(40)}`, ["gone"]);
    host.kv.set(`torrent-tags:${"2".repeat(40)}`, ["x"]);
    await host.start(plugin);
    const r = await host.request("GET", "/api/v2/torrents/tags", { caller: admin });
    sync();
    expect(r.status).toBe(200);
    expect(host.torrents[0]!.tags).toEqual(["here", "old", "older"]);
    // One that couldn't be moved stays for the next start; a removed torrent's are dropped.
    expect([...host.kv.keys()].sort()).toEqual(["tags", `torrent-tags:${"2".repeat(40)}`]);
    await host.stop();
  });

  test("an add can name the torrent", async () => {
    const { host, post } = await running();
    await post("torrents/add", { urls: MAGNET2, rename: " Mine " });
    expect(taken(host)).toEqual([{ action: "setName", name: "Mine" }]);
    await host.stop();
  });

  test("alternative speeds: anyone reads them, a server admin switches them", async () => {
    const { host, call, post, get } = await running();
    const mode = async () => (await call("GET", "transfer/speedLimitsMode")).text;
    expect(await mode()).toBe("0");
    const member: PluginCaller = { ...admin, role: "user" };
    expect((await post("transfer/toggleSpeedLimitsMode", {}, member)).status).toBe(403);
    expect((await post("transfer/setSpeedLimitsMode", { mode: "1" }, reader)).status).toBe(403);
    expect(await mode()).toBe("0");
    expect((await post("transfer/toggleSpeedLimitsMode")).status).toBe(200);
    expect(await mode()).toBe("1");
    expect((await get("sync/maindata")).server_state.use_alt_speed_limits).toBe(true);
    expect((await post("transfer/setSpeedLimitsMode", { mode: "0" })).status).toBe(200);
    expect(await mode()).toBe("0");
    await host.stop();
  });

  test("the server's speed limits and bans take a server admin", async () => {
    const { host, call, post } = await running();
    const owner: PluginCaller = { userId: "u3", userName: "carol", role: "user", mayWrite: true };
    for (const [path, form] of [
      ["transfer/setDownloadLimit", { limit: "1" }],
      ["transfer/setUploadLimit", { limit: "1" }],
      ["transfer/banPeers", { peers: "192.0.2.1:1" }],
    ] as const) {
      expect([path, (await post(path, form, owner)).status]).toEqual([path, 403]);
    }
    expect([host.speedLimits, host.bans]).toEqual([{}, []]);
    await post("transfer/setDownloadLimit", { limit: "2048" });
    await post("transfer/setUploadLimit", { limit: "-1" });
    expect(host.speedLimits).toEqual({ download: 2048, upload: 0 });
    expect((await call("GET", "transfer/downloadLimit", undefined, owner)).text).toBe("2048");
    await post("transfer/banPeers", { peers: "192.0.2.1:6881|[2001:db8::1]:51413" });
    expect(host.bans).toEqual(["192.0.2.1", "2001:db8::1"]);
    await host.stop();
  });

  test("added peers are counted as qBittorrent does", async () => {
    const { host, post } = await running();
    const add = async (hashes: string, peers: string) => {
      const r = await post("torrents/addPeers", { hashes, peers });
      expect(r.status).toBe(200);
      return JSON.parse(r.text);
    };
    expect(await add(H, "192.0.2.1:6881| [2001:db8::1]:51413 |nonsense")).toEqual({ [H]: { added: 2, failed: 1 } });
    expect(host.addedPeers.flatMap((p) => p.peers)).toEqual(["192.0.2.1:6881", "[2001:db8::1]:51413"]);
    // The first of these is banned.
    expect(await add("all", "192.0.2.66:1|192.0.2.2:1")).toEqual({ [H]: { added: 1, failed: 1 } });
    expect(await add("0".repeat(40), "192.0.2.1:1")).toEqual({});
    refusePeers = true;
    expect(await add(H, "192.0.2.1:1")).toEqual({ [H]: { added: 0, failed: 1 } });
    refusePeers = false;
    await host.stop();
  });

  test("an SSL torrent's certificate goes in, and comes back without its key", async () => {
    const { host, call, post, get } = await running();
    const read = () => get(`torrents/SSLParameters?hash=${H}`);
    const set = (certificate: string, key: string, dh: string, hash = H) =>
      post("torrents/setSSLParameters", { hash, ssl_certificate: certificate, ssl_private_key: key, ssl_dh_params: dh });
    expect(await read()).toEqual({ ssl_certificate: "", ssl_private_key: "", ssl_dh_params: "" });
    // There is no key to keep yet.
    expect((await set("cert", "", "")).status).toBe(400);
    expect(await set("cert\n", "key\n", "dh\n")).toEqual({ status: 200, text: "" });
    const stored = { ssl_certificate: "cert\n", ssl_private_key: "", ssl_dh_params: "dh\n" };
    expect(await read()).toEqual(stored);
    // What was read can be sent back, and the key stays.
    expect((await post("torrents/setSSLParameters", { hash: H, ...stored })).status).toBe(200);
    expect(host.certificates.get(H)).toEqual({ certificate: "cert\n", privateKey: "key\n", dhParams: "dh\n" });

    expect(await set("not one", "key", "dh")).toEqual({ status: 400, text: "it can't be read" });
    expect((await set("", "key", "dh")).status).toBe(400);
    expect((await set("cert", "key", "dh", "0".repeat(40))).status).toBe(404);
    expect((await post("torrents/setSSLParameters", { hash: H, ssl_certificate: "cert" })).status).toBe(400);
    expect((await call("GET", `torrents/SSLParameters?hash=${"0".repeat(40)}`)).status).toBe(404);
    expect((await call("POST", "torrents/setSSLParameters", { hash: H, ...stored }, reader)).status).toBe(403);
    await host.stop();
  });

  test("a certificate comes with the SSL torrent it is for, and no other", async () => {
    const { host } = await running();
    const given = { ssl_certificate: "cert", ssl_private_key: "key", ssl_dh_params: "" };
    const addFile = async (torrent: string) => {
      const form = new FormData();
      form.set("torrents", new File([torrent], "a.torrent"));
      for (const [k, v] of Object.entries(given)) form.set(k, v);
      const request = new Request("http://x/", { method: "POST", body: form });
      const headers = { "content-type": request.headers.get("content-type")! };
      const r = await host.request("POST", "/api/v2/torrents/add", { caller: admin, headers, body: new Uint8Array(await request.arrayBuffer()) });
      expect(await r.text()).toBe("Ok.");
      return host.added.at(-1)!.certificate;
    };
    expect(await addFile("d4:infod8:ssl-cert4:rootee")).toEqual({ certificate: "cert", privateKey: "key", dhParams: undefined });
    expect(await addFile("d4:infod4:name4:rootee")).toBeUndefined();
    await host.stop();
  });

  test("new trackers go in tiers, and those it has are left alone", async () => {
    const { host, post, detail } = await running();
    const own = "https://tracker.example/announce";
    await post("torrents/addTrackers", { hash: H, urls: `${own}\nhttps://a.example/\n\n\r\nhttps://b.example/\n` });
    expect(detail.trackers).toEqual([[own, "https://a.example/"], ["https://b.example/"]]);
    host.controls.length = 0;
    await post("torrents/addTrackers", { hash: H, urls: own });
    expect(taken(host)).toEqual([]);
    await host.stop();
  });

  test("a magnet link without its metadata has no order or files to choose yet", async () => {
    const { host, post, detail } = await running();
    detail.files = [];
    for (const [path, form] of [
      ["torrents/toggleSequentialDownload", { hashes: H }],
      ["torrents/toggleFirstLastPiecePrio", { hashes: H }],
      ["torrents/setSuperSeeding", { hashes: H, value: "true" }],
      ["torrents/filePrio", { hash: H, id: "0", priority: "0" }],
    ] as const) {
      const r = await post(path, form);
      expect([path, r.status]).toEqual([path, 409]);
      expect(r.text).toMatch(/metadata isn't here yet/);
    }
    expect(taken(host)).toEqual([]);
    await host.stop();
  });

  test("the server's own totals, and what qBittorrent sends where there is no such thing", async () => {
    const { host, get } = await running();
    const { server_state: s } = await get("sync/maindata");
    expect(s).toMatchObject({
      alltime_dl: 4_000,
      alltime_ul: 5_000,
      dl_info_data: 0,
      global_ratio: "1.25",
      dht_nodes: 300,
      total_peer_connections: 4,
      free_space_on_disk: 1_000_000,
      total_wasted_session: 0,
      read_cache_hits: "0",
    });
    const none = { sessionDownloaded: 0, sessionUploaded: 0, totalDownloaded: 0, totalUploaded: 0, connections: 0, dhtNodes: null, freeSpace: null };
    expect(serverStats(none)).toMatchObject({ global_ratio: "-", free_space_on_disk: -1 });
    await host.stop();
  });

  test("speed limits and the folder for unfinished files show up as qBittorrent's", () => {
    const alt = { on: false, differs: true, downloadRate: 10, uploadRate: 20, scheduled: true, held: false, nextChangeAt: null, timeZone: "UTC", utcOffsetMinutes: 0 };
    const info = {
      version: "1",
      downloadDir: DOWNLOADS,
      seedLimits: { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" },
      queue: { maxActiveDownloads: 0, maxActiveSeeds: 0, maxActive: 0 },
      peerPort: 1,
      speeds: { downloadRate: 100, uploadRate: 0, alt },
      unfinished: { folder: "/data/unfinished", ending: true },
      skipFiles: { enabled: true, patterns: ["*.nfo", "*.exe"] },
      topFolder: "always",
    } as unknown as AppInfo;
    expect(preferences(info)).toMatchObject({
      dl_limit: 100,
      ssl_enabled: true,
      ssl_listen_port: 1,
      up_limit: 0,
      alt_dl_limit: 10,
      alt_up_limit: 20,
      scheduler_enabled: true,
      temp_path: "/data/unfinished",
      temp_path_enabled: true,
      incomplete_files_ext: true,
      excluded_file_names: "*.nfo\n*.exe",
      excluded_file_names_enabled: true,
      torrent_content_layout: "Subfolder",
      create_subfolder_enabled: true,
    });
    expect(rateLimits(info)).toEqual({ download: 100, upload: 0 });
    expect(topFolder("NoSubfolder", undefined)).toBe("never");
    expect(topFolder("Subfolder", "false")).toBe("always");
    expect([topFolder(undefined, "true"), topFolder(undefined, "false")]).toEqual(["asIs", "never"]);
    expect([topFolder("", ""), topFolder(undefined, undefined)]).toEqual([undefined, undefined]);
    alt.on = true;
    expect(rateLimits(info)).toEqual({ download: 10, upload: 20 });
    expect(preferences({ ...info, reserveSpace: true })).toMatchObject({ preallocate_all: true });
    expect(preferences({ ...info, unfinished: { folder: "", ending: false } })).toMatchObject({ temp_path: "", temp_path_enabled: false });
  });
});

describe("sign-in", () => {
  test("only live API tokens sign in, and a read-only token can't change anything", async () => {
    const { host } = app();
    await host.start(plugin);
    const login = async (password: string) => {
      const r = await host.request("POST", "/api/v2/auth/login", {
        caller: null,
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ username: "whoever", password }).toString(),
      });
      return { text: await r.text(), sid: /SID=([^;]+)/.exec(r.headers.get("set-cookie") ?? "")?.[1] };
    };
    for (const bad of ["", "adminadmin", "apt_unknown"]) {
      expect(await login(bad)).toEqual({ text: "Fails.", sid: undefined });
    }
    const r = await login(READ_TOKEN);
    expect(r.text).toBe("Ok.");
    const as = (path: string, method: "GET" | "POST" = "GET") =>
      host.request(method, path, { caller: null, headers: { cookie: `SID=${r.sid}` } });
    expect((await as("/api/v2/torrents/info")).status).toBe(200);
    expect((await as("/api/v2/torrents/pause", "POST")).status).toBe(403);
    expect((await as("/api/v2/torrents/add", "POST")).status).toBe(403);
    // Writes need POST, as in qBittorrent.
    expect((await as("/api/v2/torrents/delete")).status).toBe(405);
    // Revoking the token ends the session.
    host.revokeToken(READ_TOKEN);
    expect((await as("/api/v2/torrents/info")).status).toBe(403);
    // A forged session id gets nowhere.
    const forged = await host.request("GET", "/api/v2/torrents/info", { caller: null, headers: { cookie: "SID=apitorrent" } });
    expect(forged.status).toBe(403);
    // Unknown endpoints are 404s, signed in or not.
    expect((await host.request("GET", "/api/v2/app/shutdown", { caller: null })).status).toBe(404);
    await host.stop();
  });

  test("a request apitorrent signed in itself needs no login", async () => {
    const { host } = app();
    await host.start(plugin);
    expect(await (await host.request("GET", "/api/v2/app/version", { caller: admin })).text()).toBe(QB_VERSION);
    expect(await (await host.request("GET", "/api/v2/app/webapiVersion", { caller: admin })).text()).toBe(WEBAPI_VERSION);
    // A client that insists on logging in still gets a cookie.
    const r = await host.request("POST", "/api/v2/auth/login", { caller: admin, body: "username=x&password=y" });
    expect(await r.text()).toBe("Ok.");
    expect(r.headers.get("set-cookie")).toStartWith("SID=");
    expect((await host.request("POST", "/api/v2/torrents/pause", { caller: reader })).status).toBe(403);
    await host.stop();
  });
});

describe("pieces", () => {
  test("multipart bodies the way .NET, Go and undici write them", async () => {
    const enc = new TextEncoder();
    const make = (b: string, sep: string) =>
      new Request("http://x/api/v2/torrents/add?q=1", {
        method: "POST",
        headers: { "content-type": `multipart/form-data; boundary="${b}"` },
        body: enc.encode(
          `preamble${sep}--${b}${sep}Content-Disposition: form-data; name="category"${sep}${sep}tv${sep}` +
            `--${b}${sep}content-disposition: form-data; filename="a \\"b\\".torrent"; name=torrents${sep}Content-Type: application/x-bittorrent${sep}${sep}` +
            `d4:infod4:name1:x${sep}--e${sep}--${b}--${sep}`,
        ),
      });
    for (const sep of ["\r\n", "\n"]) {
      const p = await readParams(make("XyZ-123", sep));
      expect(p.get("q")).toBe("1");
      expect(p.get("category")).toBe("tv");
      const [f] = p.files("torrents");
      expect(f?.filename).toBe('a "b".torrent');
      expect(new TextDecoder().decode(f?.data)).toBe(`d4:infod4:name1:x${sep}--e`);
    }
  });

  test("save paths stay inside the download directory", () => {
    expect(relativeSavePath("/data/torrents", "/data/torrents/")).toBe("");
    expect(relativeSavePath("/data/torrents/tv/", "/data/torrents")).toBe("tv");
    expect(relativeSavePath("tv/shows", "/data/torrents")).toBe("tv/shows");
    expect(relativeSavePath("C:\\Downloads\\TV", "c:\\downloads")).toBe("TV");
    expect(relativeSavePath("D:\\Other", "C:\\Downloads")).toBeNull();
    expect(relativeSavePath("/data/torrentsx/a", "/data/torrents")).toBeNull();
    expect(relativeSavePath("/data/torrents/../etc", "/data/torrents")).toBeNull();
    expect(relativeSavePath("../up", "/data/torrents")).toBeNull();
    expect(joinPath("C:\\Downloads", "tv/a.mkv")).toBe("C:\\Downloads\\tv\\a.mkv");
    expect(joinPath("/data/", "tv")).toBe("/data/tv");
  });

  test("paths inside a torrent are cleaned as qBittorrent cleans them", () => {
    expect(cleanPath("Show//Season 1/./a.mkv")).toBe("Show/Season 1/a.mkv");
    expect(cleanPath("Show/")).toBe("Show");
    expect(cleanPath("//etc/x")).toBe("/etc/x");
    expect(cleanPath("./")).toBe("");
  });

  test("completion_on is when it completed, or when it was added if that is unknown", () => {
    const t = { id: "a", name: "x", savePath: DOWNLOADS, progress: 1, size: 1, addedAt: 10_000, completedAt: 20_000 } as TorrentSummary;
    const on = (over: Partial<TorrentSummary>) => torrentInfo({ ...t, tags: [], ...over }, undefined, 30_000).completion_on;
    expect(on({})).toBe(20);
    expect(on({ completedAt: null })).toBe(10);
    expect(on({ progress: 0.5 })).toBe(-1);
  });

  /** A torrent that is still downloading, and its details. */
  const one = () => {
    const t = {
      id: "a", name: "x", savePath: DOWNLOADS, progress: 0.5, size: 10, addedAt: 10_000, completedAt: null, tags: [], queuePosition: 0,
      downloaded: 0, uploaded: 0, downloadRate: 0, uploadRate: 0,
    } as unknown as TorrentSummary;
    return { t, d: { summary: t, files: [], trackers: [], trackerStatus: [], countriesFrom: "geoip" } as unknown as TorrentDetail };
  };

  test("a torrent on I2P only has no DHT, and its peers have names there", () => {
    const { t, d } = one();
    t.network = "i2p";
    const tracker = { tier: 0, peers: null, seeders: null, leechers: null, error: null, warning: null, nextAnnounceAt: null, notes: [] };
    d.trackerStatus = [
      { ...tracker, url: "http://tracker.i2p/a", unused: false },
      { ...tracker, url: "udp://tracker.example:1", unused: true },
    ] as TorrentDetail["trackerStatus"];
    expect(torrentTrackers(t, d).map((x) => x.status)).toEqual([0, 2, 0, 1, 0]);
    const name = "a".repeat(52);
    d.peers = [{ client: "", progress: 0, downloadRate: 0, uploadRate: 0, downloaded: 0, uploaded: 0, country: null, address: `${name}.b32.i2p`, flags: "O" }];
    const peer = torrentPeers(t, d, 1).peers[`${name}.b32.i2p`];
    expect(peer).toMatchObject({ i2p_dest: `${name}.b32.i2p` });
    expect(peer).not.toHaveProperty("ip");
  });

  test("peers as qBittorrent lists them", () => {
    const { t, d } = one();
    const peer = { client: "x", progress: 0.5, downloadRate: 1, uploadRate: 2, downloaded: 3, uploaded: 4, country: null };
    d.peers = [
      { ...peer, address: "192.0.2.1:6881", flags: "OCIciUE" },
      { ...peer, address: "[2001:db8::1]:51413", flags: "", progress: 1, country: "NL" },
    ];
    const answer = torrentPeers(t, d, 7);
    expect(answer).toMatchObject({ full_update: true, rid: 7, show_flags: true });
    expect(answer.peers["192.0.2.1:6881"]).toEqual({
      client: "x",
      connection: "μTP",
      country_code: "",
      dl_speed: 1,
      downloaded: 3,
      files: "",
      flags: "d u E P",
      flags_desc: [
        "d = Interested (local) and choked (peer)",
        "u = Interested (peer) and choked (local)",
        "E = Encrypted traffic",
        "P = μTP",
      ].join("\n"),
      ip: "192.0.2.1",
      peer_id_client: "",
      port: 6881,
      progress: 0.5,
      relevance: 0,
      up_speed: 2,
      uploaded: 4,
    });
    expect(answer.peers["[2001:db8::1]:51413"]).toMatchObject({
      ip: "2001:db8::1",
      port: 51413,
      connection: "BT",
      country_code: "nl",
      flags: "K ? I",
      relevance: 1,
    });
    d.peers = [{ ...peer, address: "192.0.2.7:51413", flags: "OWE" }];
    expect(torrentPeers(t, d, 8).peers["192.0.2.7:51413"]).toMatchObject({ ip: "192.0.2.7", connection: "WebRTC" });
    expect(splitAddress("2001:db8::1")).toBeUndefined();
    expect(splitAddress("192.0.2.1")).toBeUndefined();
  });

  test("a WebSocket tracker works once it has counted the swarm, and is disabled while it isn't used", () => {
    const { t, d } = one();
    const tracker = { tier: 0, peers: null, seeders: null, leechers: null, error: null, warning: null, notes: [], nextAnnounceAt: null, unused: false };
    d.trackerStatus = [
      { ...tracker, url: "wss://a.example", seeders: 3, leechers: 1 },
      { ...tracker, url: "wss://b.example" },
      { ...tracker, url: "wss://c.example", unused: true },
    ];
    expect(torrentTrackers(t, d).slice(3).map((s) => s.status)).toEqual([2, 1, 0]);
  });

  test("places in the queue count unfinished torrents, from 1, and only while there is a queue", () => {
    const { t } = one();
    const list = [
      { ...t, id: "c", queuePosition: 9 },
      { ...t, id: "done", queuePosition: 1, progress: 1 },
      { ...t, id: "a", queuePosition: 4 },
    ];
    const queue = { maxActiveDownloads: 3, maxActiveSeeds: 0, maxActive: 0 };
    expect([...queuePlaces({ queue } as AppInfo, list)]).toEqual([["a", 1], ["c", 2]]);
    expect(queuePlaces({ queue: { ...queue, maxActiveDownloads: 0 } } as AppInfo, list).size).toBe(0);
    // No time left to count down: qBittorrent's "unlimited", which its apps leave out.
    expect(torrentInfo({ ...t, progress: 1, state: "seeding", downloadRate: 0 }, undefined, t.addedAt).eta).toBe(8_640_000);
    expect(torrentInfo(t, undefined, t.addedAt).popularity).toBe(0);
    expect(torrentInfo({ ...t, downloaded: 10, uploaded: 20 }, undefined, t.addedAt + 2_629_746_000).popularity).toBe(2);
  });

  test("states and hashes as qBittorrent reports them", () => {
    const t = (state: TorrentSummary["state"], progress: number, rates = 0) =>
      ({ state, progress, downloadRate: rates, uploadRate: rates, error: null }) as TorrentSummary;
    expect(qbState(t("downloading", 0.5, 1))).toBe("downloading");
    expect(qbState(t("downloading", 0.5))).toBe("stalledDL");
    expect(qbState(t("seeding", 1, 1))).toBe("uploading");
    expect(qbState(t("seeding", 1))).toBe("stalledUP");
    expect(qbState(t("paused", 1))).toBe("pausedUP");
    expect(qbState(t("paused", 0.2))).toBe("pausedDL");
    expect(qbState(t("metadata", 0))).toBe("metaDL");
    expect(qbState(t("queued", 0))).toBe("queuedDL");
    expect(qbState(t("checking", 1))).toBe("checkingUP");
    const forced = (state: TorrentSummary["state"], progress: number) => qbState({ ...t(state, progress, 1), forced: true });
    expect(forced("downloading", 0.5)).toBe("forcedDL");
    expect(forced("seeding", 1)).toBe("forcedUP");
    expect(forced("metadata", 0)).toBe("forcedMetaDL");
    expect(forced("checking", 0.5)).toBe("checkingDL");
    const v2 = "ab".repeat(32);
    expect(qbHash({ id: v2, infoHashV1: null, infoHashV2: v2 })).toBe(v2.slice(0, 40));
    expect(qbHash({ id: v2, infoHashV1: "CD".repeat(20), infoHashV2: v2 })).toBe("cd".repeat(20));
  });
});
