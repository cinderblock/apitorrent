import { describe, expect, test } from "bun:test";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { buildPlugin } from "../src/build";
import { definePlugin, isNotCapable, text, TextError, textOf, type PluginManifest } from "../src/index";
import { allows, grantFromSetting, parseGrant, stringsAt } from "../src/grants";
import { withDefaults } from "../src/schema";
import { ApitorrentError, createTestHost } from "../src/testing";

describe("grants match what the host allows", () => {
  // The same cases as apitorrent_plugin_api::network's tests.
  const g = (s: string) => {
    const r = parseGrant(s);
    if (!r) throw new Error(`bad grant ${s}`);
    return r;
  };
  test("plain names: HTTPS on 443 only", () => {
    const grant = g("example.com");
    expect(allows(grant, "https://example.com/feed.xml")).toBe(true);
    expect(allows(grant, "https://EXAMPLE.com:443/")).toBe(true);
    expect(allows(grant, "http://example.com/")).toBe(false);
    expect(allows(grant, "https://example.com:8443/")).toBe(false);
    expect(allows(grant, "https://www.example.com/")).toBe(false);
    expect(allows(grant, "https://example.com.evil.net/")).toBe(false);
    expect(allows(grant, "file:///etc/passwd")).toBe(false);
  });
  test("wildcards are subdomains only", () => {
    const grant = g("*.ubuntu.com");
    expect(allows(grant, "https://releases.ubuntu.com/")).toBe(true);
    expect(allows(grant, "https://a.b.ubuntu.com/")).toBe(true);
    expect(allows(grant, "https://ubuntu.com/")).toBe(false);
    expect(allows(grant, "https://notubuntu.com/")).toBe(false);
    expect(parseGrant("*.com")).toBeNull();
    expect(parseGrant("a.*.com")).toBeNull();
  });
  test("ports, schemes and addresses", () => {
    const grant = g("http://127.0.0.1:8080");
    expect(allows(grant, "http://127.0.0.1:8080/x")).toBe(true);
    expect(allows(grant, "http://127.0.0.1:8081/x")).toBe(false);
    expect(allows(grant, "http://localhost:8080/x")).toBe(false);
    expect(allows(g("example.com:*"), "https://example.com:9/")).toBe(true);
    for (const bad of ["", "example.com/path", "user@example.com", "ftp://x.com", "x.com:0"]) {
      expect(parseGrant(bad)).toBeNull();
    }
  });
  test("settings values", () => {
    const grant = grantFromSetting("http://127.0.0.1:8080/feed.xml")!;
    expect(allows(grant, "http://127.0.0.1:8080/other")).toBe(true);
    expect(allows(grant, "http://127.0.0.1:9/")).toBe(false);
    expect(allows(grantFromSetting("https://feeds.example.com/rss")!, "http://feeds.example.com/"))
      .toBe(false);
    expect(stringsAt({ feeds: [{ url: "a" }, { url: "" }, {}] }, "feeds[].url")).toEqual(["a"]);
  });
});

test("defaults fill in like the host's", () => {
  const schema = {
    type: "object",
    properties: {
      interval: { type: "integer", default: 15 },
      feeds: {
        type: "array",
        default: [],
        items: { type: "object", properties: { paused: { type: "boolean", default: false } } },
      },
      advanced: { type: "object", properties: { retries: { type: "integer", default: 3 } } },
    },
  };
  expect(withDefaults(schema, { feeds: [{ url: "x" }] })).toEqual({
    interval: 15,
    feeds: [{ url: "x", paused: false }],
    advanced: { retries: 3 },
  });
});

const manifest: PluginManifest = {
  id: "demo",
  name: "Demo",
  version: "1.0.0",
  description: "",
  author: null,
  homepage: null,
  apiVersion: 1,
  capabilities: {
    network: ["feeds.example.com"],
    networkFromSettings: [],
    localNetworkFromSettings: [],
    smtpFromSettings: [],
    api: ["torrents:add"],
    routes: [{ path: "/status", methods: ["GET"] }],
    kv: true,
    schedule: true,
    roles: [],
  },
  settings: null,
  spaceAware: false,
};

test("the harness enforces the manifest like the host", async () => {
  const seen: string[] = [];
  const plugin = definePlugin({
    async start(api) {
      api.schedule.every("poll", { minutes: 15 }, async () => {
        const r = await fetch("https://feeds.example.com/feed");
        seen.push(await r.text());
        await api.kv.set("last", seen.length);
        await api.torrents.add({ magnet: `magnet:?xt=urn:btih:${"a".repeat(40)}` });
        await api.torrents.add({ magnet: `magnet:?xt=urn:btih:${"a".repeat(40)}` });
      });
      api.http.route("GET", "/status", () => ({ seen }));
    },
  });
  const host = createTestHost({
    manifest,
    fetch: () => new Response("hello"),
  });
  await host.start(plugin);
  await host.runJob("poll");
  expect(seen).toEqual(["hello"]);
  expect(host.kv.get("last")).toBe(1);
  expect(host.added).toHaveLength(1);
  expect(await (await host.request("GET", "/status")).json()).toEqual({ seen: ["hello"] });
  expect((await host.request("POST", "/status")).status).toBe(404);

  // Undeclared: a host, an API scope, a route.
  const denied: unknown[] = [];
  for (const attempt of [
    () => fetch("https://elsewhere.example.com/"),
    () => host.api.torrents.list(),
    async () => host.api.http.route("GET", "/other", () => null),
    async () => host.api.events.on("torrent.added", () => {}),
    () => host.api.candidates.submit([]),
    () => host.api.torrents.move("aa", "tv"),
    () => host.api.torrents.rename("aa", "a", "b"),
    () => host.api.app.setAltSpeeds(true),
  ]) {
    await attempt().then(() => denied.push(null), (e) => denied.push(e));
  }
  expect(denied.every(isNotCapable)).toBe(true);
  await host.stop();
  // The real fetch is back.
  expect(globalThis.fetch).not.toBe(undefined);
});

test("email goes only through a server in the settings", async () => {
  const host = createTestHost({
    manifest: { ...manifest, capabilities: { ...manifest.capabilities, smtpFromSettings: ["servers[]"] } },
    settings: { servers: ["smtp.example.com", "192.168.1.2:2525"] },
    email(message) {
      if (message.to === "nobody@example.org") throw new ApitorrentError("refused", "no such person");
    },
  });
  await host.start(definePlugin({ start() {} }));
  const message = { from: "me@example.com", to: "you@example.org", subject: "s", text: "t" };
  const attempt = (over: object) =>
    host.api.email.send({ ...message, server: "smtp.example.com", ...over }).then(
      () => "sent",
      (e) => (isNotCapable(e) ? "denied" : e.code),
    );
  expect(await attempt({})).toBe("sent");
  expect(await attempt({ server: "SMTP.example.com:587" })).toBe("sent");
  expect(await attempt({ server: "192.168.1.2:2525", security: "starttls" })).toBe("sent");
  expect(await attempt({ to: "nobody@example.org" })).toBe("refused");
  expect(await attempt({ server: "smtp.example.com:25" })).toBe("denied");
  expect(await attempt({ server: "192.168.1.2" })).toBe("denied");
  expect(await attempt({ server: "example.com" })).toBe("denied");
  expect(host.emails).toHaveLength(4);
  await host.stop();
});

test("sources submit candidates; bad ones are listed, not stored", async () => {
  const host = createTestHost({
    manifest: { ...manifest, capabilities: { ...manifest.capabilities, roles: ["source"] } },
  });
  let outcome: unknown;
  await host.start(definePlugin({
    async start(api) {
      outcome = await api.candidates.submit([
        { id: "a", title: "A 1.0", version: "1.0", links: { magnet: `magnet:?xt=urn:btih:${"a".repeat(40)}` } },
        { id: "b", title: "B", links: { torrent: "ftp://example.com/b.torrent" } },
        { id: "", title: "nameless", links: {} },
      ]);
    },
  }));
  expect(outcome).toEqual({
    accepted: 1,
    rejected: ["b: links must be http(s) URLs", ": `id` and `title` are required"],
  });
  expect([...host.candidates.keys()]).toEqual(["a"]);
  await host.stop();
});

test("the harness signs clients in with tokens and keeps ordinary routes signed-in only", async () => {
  const manifest: PluginManifest = {
    id: "compat",
    name: "Compat",
    version: "1.0.0",
    description: "",
    author: null,
    homepage: null,
    apiVersion: 1,
    capabilities: {
      network: [],
      networkFromSettings: [],
      localNetworkFromSettings: [],
      smtpFromSettings: [],
      api: ["tokens:verify", "torrents:control"],
      routes: [
        { path: "/login", methods: ["POST"], auth: "plugin" },
        { path: "/me", methods: ["GET"], auth: "plugin" },
        { path: "/plain", methods: ["GET"] },
      ],
      kv: false,
      schedule: false,
      roles: ["api-compat"],
    },
    settings: null,
    spaceAware: false,
  };
  const reader = { userId: "u2", userName: "bob", role: "viewer" as const, mayWrite: false };
  const host = createTestHost({ manifest, tokens: { apt_bob: reader } });
  await host.start(
    definePlugin({
      start(api) {
        api.http.route("POST", "/login", async (req) => api.auth.login(await req.text()));
        api.http.route("GET", "/me", async (req, ctx) => ({
          caller: ctx.caller,
          session: await api.auth.session(new URL(req.url).searchParams.get("s") ?? ""),
        }));
        api.http.route("GET", "/plain", () => "ok");
      },
    }),
  );
  expect(await (await host.request("POST", "/login", { caller: null, body: "apt_nope" })).json()).toBeNull();
  const login = await (await host.request("POST", "/login", { caller: null, body: "apt_bob" })).json();
  expect(login.caller).toEqual(reader);
  const me = await (await host.request("GET", `/me?s=${login.session}`, { caller: null })).json();
  expect(me).toEqual({ caller: null, session: reader });
  host.revokeToken("apt_bob");
  const after = await (await host.request("GET", `/me?s=${login.session}`, { caller: null })).json();
  expect(after.session).toBeNull();
  expect((await host.request("GET", "/plain", { caller: null })).status).toBe(401);
  expect((await host.request("GET", "/plain")).status).toBe(200);

  await host.api.torrents.setSeedLimits("aa", { ratio: 2 });
  await host.api.torrents.editTags("aa", { add: ["hd"] });
  await host.api.torrents.queue("aa", "top");
  expect(host.controls).toEqual([
    { id: "aa", action: "setSeedLimits", limits: { ratio: 2 } },
    { id: "aa", action: "editTags", edit: { add: ["hd"] } },
    { id: "aa", action: "queue", to: "top" },
  ]);
  await host.stop();
});

test("the harness keeps a certificate's private key to itself", async () => {
  const host = createTestHost({
    manifest: { ...manifest, capabilities: { ...manifest.capabilities, api: ["torrents:read", "torrents:control"] } },
    setCertificate: (_, c) => (c?.certificate === "old" ? "expired" : null),
  });
  const { torrents } = host.api;
  await expect(torrents.setCertificate("aa", { certificate: "a" })).rejects.toThrow("private key");
  expect((await torrents.setCertificate("aa", { certificate: "old", privateKey: "k", dhParams: "d" })).problem).toBe("expired");
  expect((await torrents.setCertificate("aa", { certificate: "new" })).problem).toBeNull();
  expect(await torrents.certificate("aa")).toEqual({ certificate: "new", dhParams: null });
  expect(host.certificates.get("aa")?.privateKey).toBe("k");
  expect((await torrents.setCertificate("aa", null)).problem).toBe("missing");
  expect(await torrents.certificate("aa")).toEqual({ certificate: null, dhParams: null });
});

test("the harness has permissions of their own for trackers, speed limits, and bans", async () => {
  const manifest = (api: PluginManifest["capabilities"]["api"]): PluginManifest => ({
    id: "phone",
    name: "Phone",
    version: "1.0.0",
    description: "",
    author: null,
    homepage: null,
    apiVersion: 1,
    capabilities: { network: [], networkFromSettings: [], localNetworkFromSettings: [], smtpFromSettings: [], api, routes: [], kv: false, schedule: false, roles: [] },
    settings: null,
    spaceAware: false,
  });
  const host = createTestHost({
    manifest: manifest(["torrents:read", "torrents:trackers", "speeds:limits", "peers:ban"]),
    pieces: { aa: [2, 3] },
    stats: { connections: 4 },
  });
  const { app, torrents } = host.api;
  await torrents.setTrackers("aa", [["https://a.example/announce"]]);
  await app.setSpeedLimits({ download: 1000 });
  await app.banPeer("192.0.2.1");
  expect((await torrents.addPeers("aa", ["192.0.2.2:1"])).peers).toEqual([{ address: "192.0.2.2:1", outcome: "connecting", detail: null }]);
  expect(host.addedPeers).toEqual([{ id: "aa", peers: ["192.0.2.2:1"] }]);
  expect(host.controls).toEqual([{ id: "aa", action: "setTrackers", tiers: [["https://a.example/announce"]] }]);
  expect(host.speedLimits).toEqual({ download: 1000 });
  expect((await app.info()).speeds.downloadRate).toBe(1000);
  expect(host.bans).toEqual(["192.0.2.1"]);
  expect(await torrents.pieces("aa")).toEqual(new Uint8Array([2, 3]));
  expect(await torrents.pieces("bb")).toBeNull();
  expect(await app.stats()).toMatchObject({ connections: 4, totalUploaded: 0, freeSpace: null });
  await expect(torrents.setSequential("aa")).rejects.toThrow("torrents:control");
  const without = createTestHost({ manifest: manifest(["torrents:control", "speeds:control"]) }).api;
  await expect(without.torrents.setTrackers("aa", [])).rejects.toThrow("torrents:trackers");
  await expect(without.torrents.addPeers("aa", [])).rejects.toThrow("torrents:trackers");
  await expect(without.torrents.certificate("aa")).rejects.toThrow("torrents:read");
  await expect(without.app.setSpeedLimits({ upload: 0 })).rejects.toThrow("speeds:limits");
  await expect(without.app.banPeer("192.0.2.1")).rejects.toThrow("peers:ban");
});

test("the harness keeps the blocklist a plugin sets, and checks the capability", async () => {
  const manifest = (api: PluginManifest["capabilities"]["api"]): PluginManifest => ({
    id: "lists",
    name: "Lists",
    version: "1.0.0",
    description: "",
    author: null,
    homepage: null,
    apiVersion: 1,
    capabilities: { network: [], networkFromSettings: [], localNetworkFromSettings: [], smtpFromSettings: [], api, routes: [], kv: false, schedule: false, roles: [] },
    settings: null,
    spaceAware: false,
  });
  const host = createTestHost({ manifest: manifest(["blocklist:write"]) });
  expect(host.blocklist).toBeNull();
  expect((await host.api.blocklist.set("1.2.3.0/24\n5.6.7.8\n")).ranges).toBe(2);
  expect(host.blocklist).toBe("1.2.3.0/24\n5.6.7.8\n");
  await expect(host.api.blocklist.set("")).rejects.toThrow("can't be used");
  await host.api.blocklist.set(new Uint8Array([31, 139]));
  expect(host.blocklist).toEqual(new Uint8Array([31, 139]));
  await host.api.blocklist.clear();
  expect(host.blocklist).toBeNull();
  const without = createTestHost({ manifest: manifest([]) });
  await expect(without.api.blocklist.set("1.2.3.4")).rejects.toThrow("blocklist:write");
});

test("a build puts the translations in the manifest", async () => {
  const dir = await mkdtemp(join(tmpdir(), "plugin-"));
  await Bun.write(join(dir, "manifest.json"), JSON.stringify({ id: "x", name: "Feeds", version: "1.0.0", apiVersion: 1 }));
  await Bun.write(join(dir, "src/index.ts"), "export default {};");
  expect((await buildPlugin(dir)).bundle.manifest.translations).toBeUndefined();
  await Bun.write(join(dir, "locales/fr.json"), JSON.stringify({ Feeds: "Flux" }));
  expect((await buildPlugin(dir)).bundle.manifest.translations).toEqual({ fr: { Feeds: "Flux" } });
});

describe("texts for people", () => {
  const manifest = {
    id: "t",
    name: "T",
    version: "1.0.0",
    apiVersion: 1,
    capabilities: {},
    translations: {
      ru: {
        "{n, plural, one {# feed} other {# feeds}} of {host} failed":
          "{host}: {n, plural, one {# лента} few {# ленты} many {# лент} other {# ленты}} с ошибкой",
      },
      de: { "it is away": "er ist weg" },
    },
  } as unknown as PluginManifest;
  const { api } = createTestHost({ manifest });
  const feeds = (n: number) => text("{n, plural, one {# feed} other {# feeds}} of {host} failed", { n, host: "a.example" }, "EIO");

  test("are English as a string, and in the reader's language where translated", () => {
    expect(String(feeds(1))).toBe("1 feed of a.example failed: EIO");
    expect(`${feeds(3)}`).toBe("3 feeds of a.example failed: EIO");
    expect(api.translate(feeds(3), null)).toBe("3 feeds of a.example failed: EIO");
    expect(api.translate(feeds(3), "ru")).toBe("a.example: 3 ленты с ошибкой: EIO");
    expect(api.translate(feeds(5), "ru")).toBe("a.example: 5 лент с ошибкой: EIO");
    expect(api.translate(feeds(5), "de")).toBe("5 feeds of a.example failed: EIO");
    expect(api.translate("kept by an old version", "de")).toBe("kept by an old version");
  });

  test("survive JSON, and hold errors", () => {
    const why = new TextError(text("it is away", {}, "ETIMEDOUT"));
    expect(why.message).toBe("it is away: ETIMEDOUT");
    const outer = text("{host}: {why}", { host: "b", why });
    expect(api.translate(JSON.parse(JSON.stringify(outer)), "de")).toBe("b: er ist weg: ETIMEDOUT");
    expect(String(text("{host}: {why}", { host: "b", why: new Error("no") }))).toBe("b: no");
    expect(String(outer.mapWords((w) => w.replace("ETIMEDOUT", "…")))).toBe("b: it is away: …");
    expect(String(textOf("words"))).toBe("words");
    expect(String(textOf(Object.assign(new Error("m"), { text: { text: "ours" } })))).toBe("ours");
  });
});
