import { afterEach, beforeEach, expect, spyOn, test } from "bun:test";

import type { PluginManifest, TorrentSummary } from "@apitorrent/plugin-sdk";
import { createTestHost } from "@apitorrent/plugin-sdk/testing";

import manifestJson from "../manifest.json";
import plugin, { MAX_WAITING, timing, type Settings } from "../src/index";
import { clipBytes, compose, oneLine, sizeText, withoutAddresses, type Notice } from "../src/message";
import { discordText } from "../src/services";

const manifest = manifestJson as unknown as PluginManifest;

const TOPIC = "topic-nobody-may-see";
const DISCORD = "https://discord.example/api/webhooks/123/discord-key";
const HOOK = "https://hook.example/in?key=hook-key";
const ALL: Partial<Settings> = {
  onAdded: true,
  ntfyTopic: TOPIC,
  ntfyServer: "https://ntfy.example",
  ntfyToken: "tk_ntfy-token",
  discordWebhookUrl: DISCORD,
  webhookUrl: HOOK,
  webhookAuthorization: "Bearer hook-token",
};
const SECRETS = [TOPIC, "tk_ntfy-token", "discord-key", "hook-key", "hook-token"];

const torrent = (over: Partial<TorrentSummary> = {}): TorrentSummary =>
  ({
    id: "t1",
    space: 1,
    name: "ubuntu-26.04.iso",
    infoHashV1: "a".repeat(40),
    infoHashV2: null,
    state: "seeding",
    size: 1_400_000_000,
    importedAt: null,
    label: "linux",
    tags: ["iso", "lts"],
    savePath: "/downloads",
    error: null,
    ...over,
  }) as TorrentSummary;
const added = (over?: Partial<TorrentSummary>) => ({ type: "torrent.added", torrent: torrent(over) }) as const;
const finished = (over?: Partial<TorrentSummary>) => ({ type: "torrent.finished", torrent: torrent(over) }) as const;
const failed = (error: string, over?: Partial<TorrentSummary>) =>
  ({ type: "torrent.stateChanged", previous: "downloading", torrent: torrent({ state: "error", error, ...over }) }) as const;

interface Sent {
  host: string;
  headers: Headers;
  body: any;
}

const normal = { ...timing };
let logged: string[];
let stops: (() => Promise<void>)[];
let spies: { mockRestore(): void }[];

beforeEach(() => {
  Object.assign(timing, { gather: 5, retries: [1, 1, 1] });
  logged = [];
  stops = [];
  spies = (["log", "info", "warn", "error"] as const).map((level) =>
    spyOn(console, level).mockImplementation((...args: unknown[]) => void logged.push(args.join(" "))),
  );
});
afterEach(async () => {
  for (const stop of stops) await stop();
  for (const spy of spies) spy.mockRestore();
  Object.assign(timing, normal);
  // Whatever a test did, nothing secret was logged.
  for (const secret of SECRETS) expect(logged.join("\n")).not.toContain(secret);
});

/** The plugin with `settings`; each request goes to `answer`, then into `sent`. */
async function setup(settings: Partial<Settings>, answer: (n: number, request: Request) => Response | Promise<Response> = () => new Response()) {
  const sent: Sent[] = [];
  const host = createTestHost<Settings>({
    manifest,
    settings,
    async fetch(request) {
      expect(request.method).toBe("POST");
      sent.push({ host: new URL(request.url).host, headers: request.headers, body: await request.json() });
      return await answer(sent.length, request);
    },
  });
  await host.start(plugin);
  stops.push(() => host.stop());
  const until = async (count: number) => {
    const deadline = Date.now() + 5000;
    while (sent.length < count) {
      if (Date.now() > deadline) throw new Error(`${sent.length} of ${count} requests`);
      await Bun.sleep(1);
    }
    return sent;
  };
  return { host, sent, until };
}

test("a finished torrent reaches every service that is set up", async () => {
  const { host, until } = await setup(ALL);
  await host.emit(finished());
  const sent = await until(3);
  const to = (name: string) => sent.find((s) => s.host === name)!;

  const ntfy = to("ntfy.example");
  expect(ntfy.headers.get("authorization")).toBe("Bearer tk_ntfy-token");
  expect(ntfy.body).toEqual({
    topic: TOPIC,
    title: "Torrent finished",
    message: "ubuntu-26.04.iso (1.4 GB)",
    tags: ["white_check_mark"],
    priority: 3,
  });

  const discord = to("discord.example");
  expect(discord.body.embeds[0]).toMatchObject({ title: "Torrent finished" });
  expect(discord.body.embeds[0].description).toBe("ubuntu-26.04.iso \\(1.4 GB\\)");
  expect(discord.body.allowed_mentions).toEqual({ parse: [] });

  const hook = to("hook.example");
  expect(hook.headers.get("authorization")).toBe("Bearer hook-token");
  expect(hook.headers.get("content-type")).toBe("application/json");
  expect(hook.body).toMatchObject({
    event: "finished",
    message: "ubuntu-26.04.iso (1.4 GB)",
    torrent: { id: "t1", name: "ubuntu-26.04.iso", label: "linux", tags: ["iso", "lts"], savePath: "/downloads", error: null },
  });
  expect(new Date(hook.body.time).getTime()).toBeGreaterThan(Date.now() - 60_000);
});

test("only the chosen events are sent", async () => {
  const { host, sent, until } = await setup({ webhookUrl: HOOK });
  await host.emit(added());
  await host.emit(finished());
  await host.emit(failed("disk full"));
  // Still in error, or over it: nothing new.
  await host.emit({ type: "torrent.stateChanged", previous: "error", torrent: torrent({ state: "error" }) });
  await host.emit({ type: "torrent.stateChanged", previous: "error", torrent: torrent() });
  await until(2);

  host.setSettings({ webhookUrl: HOOK, onAdded: true, onFinished: false, onError: false });
  await host.emit(finished());
  await host.emit(failed("disk full"));
  await host.emit(added({ importedAt: 5 }));
  await host.emit(added());
  await until(3);
  await Bun.sleep(20);
  expect(sent.map((s) => s.body.event)).toEqual(["finished", "error", "added"]);
  expect(sent[1]!.body.message).toBe("ubuntu-26.04.iso: disk full");
});

test("nothing is sent when nothing is set up", async () => {
  const { host, sent } = await setup({});
  await host.emit(finished());
  await Bun.sleep(20);
  expect(sent).toEqual([]);
  const r = await host.request("POST", "/test");
  expect(await r.json()).toEqual({ results: [] });
});

test("many at once are one message, and each its own for a webhook", async () => {
  const { host, sent, until } = await setup({ ...ALL, discordWebhookUrl: undefined });
  for (let i = 0; i < 25; i++) await host.emit(finished({ name: `t${i}`, size: 0 }));
  await until(26);
  await Bun.sleep(20);
  const ntfy = sent.filter((s) => s.host === "ntfy.example");
  expect(ntfy).toHaveLength(1);
  expect(ntfy[0]!.body.title).toBe("25 torrents finished");
  expect(ntfy[0]!.body.message.split("\n")).toEqual([...Array.from({ length: 10 }, (_, i) => `t${i}`), "and 15 more"]);
  const hooks = sent.filter((s) => s.host === "hook.example");
  expect(hooks.map((s) => s.body.torrent.name)).toEqual(Array.from({ length: 25 }, (_, i) => `t${i}`));
});

test("tries again when the server is busy or away, and not when it refuses", async () => {
  const answers = [
    () => new Response("busy", { status: 503 }),
    () => new Response("slow down", { status: 429, headers: { "retry-after": "0.001" } }),
    () => {
      throw new TypeError(`error sending request for url (${HOOK})`);
    },
    () => new Response(null, { status: 204 }),
    () => new Response("who are you? Bearer hook-token", { status: 401 }),
  ];
  const { host, sent, until } = await setup({ webhookUrl: HOOK, webhookAuthorization: "Bearer hook-token" }, (n) => answers[n - 1]!());
  await host.emit(finished({ id: "first" }));
  await until(4);
  await host.emit(finished({ id: "second" }));
  await until(5);
  await Bun.sleep(20);
  expect(sent.map((s) => s.body.torrent.id)).toEqual(["first", "first", "first", "first", "second"]);
  expect(logged.filter((l) => l.includes("will try again"))).toHaveLength(3);
  expect(logged.at(-1)).toContain("hook.example answered 401");
});

test("gives up after the last try, and goes on with the next", async () => {
  const { host, until } = await setup({ webhookUrl: HOOK }, (n) => new Response(null, { status: n <= 4 ? 500 : 200 }));
  await host.emit(finished({ id: "lost" }));
  await host.emit(finished({ id: "next" }));
  const sent = await until(5);
  expect(sent.map((s) => s.body.torrent.id)).toEqual(["lost", "lost", "lost", "lost", "next"]);
  expect(logged.at(-1)).toContain("not delivered");
});

test("keeps the newest when too much waits", async () => {
  let open = () => {};
  const gate = new Promise<void>((resolve) => (open = resolve));
  const { host, sent, until } = await setup({ webhookUrl: HOOK }, async () => {
    await gate;
    return new Response();
  });
  // The first is being sent; the rest wait, two too many.
  for (let i = 0; i < MAX_WAITING + 3; i++) await host.emit(finished({ id: `${i}` }));
  open();
  await until(MAX_WAITING + 1);
  expect(sent[1]!.body.torrent.id).toBe("3");
  expect(sent.at(-1)!.body.torrent.id).toBe(`${MAX_WAITING + 2}`);
  expect(logged.join("\n")).toContain("2 events were dropped");
});

test("a test says how each service went, without a secret", async () => {
  const { host, sent } = await setup(ALL, (_, request) => {
    const { host } = new URL(request.url);
    if (host === "ntfy.example") return new Response(null, { status: 200 });
    if (host === "discord.example") return new Response(`{"message":"${DISCORD}"}`, { status: 404 });
    throw new TypeError(`error sending request for url (${HOOK}): Bearer hook-token`);
  });
  const r = await host.request("POST", "/test");
  const text = await r.text();
  expect(JSON.parse(text)).toEqual({
    results: [
      { name: "ntfy", ok: true },
      { name: "Discord", ok: false, problem: "discord.example answered 404: nothing is at this address" },
      { name: "Webhook", ok: false, problem: expect.stringContaining("hook.example: error sending request") },
    ],
  });
  for (const secret of SECRETS) expect(text).not.toContain(secret);
  expect(sent.map((s) => s.body.event ?? s.body.title ?? s.body.embeds[0].title).sort()).toEqual([
    "Test from apitorrent",
    "Test from apitorrent",
    "test",
  ]);
});

test("a test needs write access, and a redirect isn't followed", async () => {
  const { host, sent } = await setup({ webhookUrl: HOOK }, () => new Response(null, { status: 302, headers: { location: "https://evil.example/" } }));
  const caller = { userId: "u2", userName: "v", role: "viewer", mayWrite: false } as const;
  expect((await host.request("POST", "/test", { caller })).status).toBe(403);
  expect(sent).toEqual([]);
  const r = await host.request("POST", "/test");
  expect((await r.json()).results[0].problem).toContain("redirects");
  expect(sent).toHaveLength(1);
});

test("every address and key is a write-only setting", () => {
  const properties = manifestJson.settings.properties as Record<string, { writeOnly?: boolean }>;
  const secret = Object.keys(properties).filter((k) => properties[k]!.writeOnly);
  expect(secret.sort()).toEqual(["discordWebhookUrl", "ntfyToken", "ntfyTopic", "webhookAuthorization", "webhookUrl"]);
});

test("a name is only text", () => {
  expect(oneLine("a\nb\u0000c \u202egpj.exe", 50)).toBe("a b c  gpj.exe");
  expect(oneLine("😀".repeat(10), 4)).toBe("😀😀😀…");
  expect(discordText("@everyone [x](https://e.example) **b** <@1>")).toBe(
    "\\@everyone \\[x\\]\\(https\\://e.example\\) \\*\\*b\\*\\* \\<\\@1\\>",
  );
});

test("what a message says", () => {
  const notice = (kind: Notice["kind"], over?: Partial<TorrentSummary>): Notice => ({ kind, time: 0, torrent: torrent(over) });
  expect(compose([notice("added", { size: 0 }), notice("error", { error: "no space", name: "b" })])).toEqual({
    title: "2 torrent updates",
    lines: ["Added: ubuntu-26.04.iso", "Error: b: no space"],
  });
  expect(compose([notice("error", { error: "GET https://t.example/ann?passkey=abc failed" })]).lines).toEqual([
    "ubuntu-26.04.iso: GET t.example failed",
  ]);
  expect(withoutAddresses("udp://t.example:80/passkey, and http://")).toBe("t.example:80 and http://");
  expect([0, 999, 1000, 1_400_000_000, 250e9, 999.9e9].map(sizeText)).toEqual(["0 B", "999 B", "1.0 kB", "1.4 GB", "250 GB", "1.0 TB"]);
  expect(clipBytes("ééé", 6)).toBe("ééé");
  expect(clipBytes("éééé", 7)).toBe("éé…");
});
