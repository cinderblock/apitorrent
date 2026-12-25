import { afterEach, beforeEach, expect, spyOn, test } from "bun:test";

import type { DownloadSummary, Email, PluginManifest, TorrentSummary } from "@apitorrent/plugin-sdk";
import { readTranslations } from "@apitorrent/plugin-sdk/build";
import { ApitorrentError, createTestHost } from "@apitorrent/plugin-sdk/testing";

import manifestJson from "../manifest.json";
import plugin, { MAX_WAITING, timing, type Settings } from "../src/index";
import { clipBytes, clipChars, compose, oneLine, sizeText, withoutAddresses, type Notice } from "../src/message";
import { discordText, slackText, telegramText } from "../src/services";

const manifest = manifestJson as unknown as PluginManifest;
const translated = { ...manifest, translations: await readTranslations(`${import.meta.dir}/../locales`) };

const TOPIC = "topic-nobody-may-see";
const DISCORD = "https://discord.example/api/webhooks/123/discord-key";
const SLACK = "https://slack.example/services/T0/B0/slack-key";
const HOOK = "https://hook.example/in?key=hook-key";
const ALL: Partial<Settings> = {
  onAdded: true,
  ntfyTopic: TOPIC,
  ntfyServer: "https://ntfy.example",
  ntfyToken: "tk_ntfy-token",
  emailTo: "me@example.com, you@example.org",
  emailServer: "smtp.example.com",
  emailUsername: "me@example.com",
  emailPassword: "mail-password",
  telegramBotToken: "123456:telegram-token",
  telegramChatId: "-1001234",
  slackWebhookUrl: SLACK,
  pushoverUserKey: "pushover-user",
  pushoverToken: "pushover-token",
  gotifyServer: "https://gotify.example/push/",
  gotifyToken: "gotify-token",
  discordWebhookUrl: DISCORD,
  webhookUrl: HOOK,
  webhookAuthorization: "Bearer hook-token",
};
const SECRETS = [
  TOPIC,
  "tk_ntfy-token",
  "telegram-token",
  "slack-key",
  "pushover-user",
  "pushover-token",
  "gotify-token",
  "discord-key",
  "hook-key",
  "hook-token",
  "mail-password",
];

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

const file = (over: Partial<DownloadSummary> = {}): DownloadSummary =>
  ({
    id: "f1",
    space: 1,
    name: "disk.img",
    host: "files.example",
    state: "complete",
    problem: null,
    message: null,
    size: 2_000_000,
    label: null,
    tags: [],
    savePath: "/downloads",
    ...over,
  }) as DownloadSummary;

interface Sent {
  host: string;
  path: string;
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

/** The plugin with `settings`, and its translations; each request goes to `answer`, then into `sent`, and each email to `mail`. */
async function setup(
  settings: Partial<Settings>,
  answer: (n: number, request: Request) => Response | Promise<Response> = () => new Response(),
  mail: (message: Email) => unknown = () => {},
) {
  const sent: Sent[] = [];
  const host = createTestHost<Settings>({
    manifest: translated,
    settings,
    email: mail,
    async fetch(request) {
      expect(request.method).toBe("POST");
      const { host, pathname } = new URL(request.url);
      sent.push({ host, path: pathname, headers: request.headers, body: await request.json() });
      return await answer(sent.length, request);
    },
  });
  await host.start(plugin);
  stops.push(() => host.stop());
  const until = async (count: number, what: readonly unknown[] = sent) => {
    const deadline = Date.now() + 5000;
    while (what.length < count) {
      if (Date.now() > deadline) throw new Error(`${what.length} of ${count}`);
      await Bun.sleep(1);
    }
    return sent;
  };
  return { host, sent, until };
}

test("a finished torrent reaches every service that is set up", async () => {
  const { host, until } = await setup(ALL);
  await host.emit(finished());
  const sent = await until(7);
  await until(1, host.emails);
  expect(host.emails[0]).toMatchObject({
    server: "smtp.example.com",
    security: "tls",
    username: "me@example.com",
    password: "mail-password",
    from: "apitorrent <me@example.com>",
    to: ["me@example.com", "you@example.org"],
    subject: "Torrent finished: ubuntu-26.04.iso",
    text: "ubuntu-26.04.iso (1.4 GB)\n",
  });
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

  const telegram = to("api.telegram.org");
  expect(telegram.path).toBe("/bot123456:telegram-token/sendMessage");
  expect(telegram.body).toEqual({
    chat_id: "-1001234",
    text: "Torrent finished\nubuntu-26.04.iso (1.4 GB)",
    link_preview_options: { is_disabled: true },
  });

  const slack = to("slack.example");
  expect(slack.body).toEqual({
    text: "Torrent finished: ubuntu-26.04.iso (1.4 GB)",
    blocks: [
      { type: "header", text: { type: "plain_text", text: "Torrent finished", emoji: false } },
      { type: "section", text: { type: "plain_text", text: "ubuntu-26.04.iso (1.4 GB)", emoji: false } },
    ],
  });

  const pushover = to("api.pushover.net");
  expect(pushover.path).toBe("/1/messages.json");
  expect(pushover.body).toEqual({
    token: "pushover-token",
    user: "pushover-user",
    title: "Torrent finished",
    message: "ubuntu-26.04.iso (1.4 GB)",
    priority: 0,
    timestamp: expect.any(Number),
  });
  expect(Math.abs(pushover.body.timestamp - Date.now() / 1000)).toBeLessThan(60);

  const gotify = to("gotify.example");
  expect(gotify.path).toBe("/push/message");
  expect(gotify.headers.get("authorization")).toBe("Bearer gotify-token");
  expect(gotify.body).toEqual({ title: "Torrent finished", message: "ubuntu-26.04.iso (1.4 GB)", priority: 5 });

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

test("a file from a link is told like a torrent", async () => {
  const { host, sent, until } = await setup({ webhookUrl: HOOK, onAdded: true });
  await host.emit({ type: "download.added", download: file({ state: "queued", size: null }) });
  await host.emit({ type: "download.finished", download: file() });
  await host.emit({
    type: "download.failed",
    download: file({ state: "error", problem: "needsLogin", message: "the server answered HTTP 401 Unauthorized" }),
  });
  await until(3);
  expect(sent.map((s) => [s.body.event, s.body.title, s.body.message])).toEqual([
    ["added", "Download added", "disk.img"],
    ["finished", "Download finished", "disk.img (2.0 MB)"],
    ["error", "Download error", "disk.img: the credentials for files.example are missing or no longer work"],
  ]);
  expect(sent[1]!.body.torrent).toBeNull();
  expect(sent[1]!.body.file).toEqual({
    id: "f1",
    name: "disk.img",
    host: "files.example",
    size: 2_000_000,
    label: null,
    tags: [],
    savePath: "/downloads",
    error: null,
  });

  const about = (notice: Partial<Notice>): Notice => ({ kind: "finished", time: 0, torrent: null, ...notice });
  const both = [about({ torrent: torrent() }), about({ file: file() })];
  expect(compose(both).title).toBe("2 downloads finished");
  expect(compose([both[0]!, about({ kind: "added", file: file() })]).title).toBe("2 download updates");
});

test("nothing is sent when nothing is set up", async () => {
  const { host, sent } = await setup({});
  await host.emit(finished());
  await Bun.sleep(20);
  expect(sent).toEqual([]);
  const r = await host.request("POST", "/test");
  expect(await r.json()).toEqual({ results: [] });
});

test("messages are in the language of the settings, and what a program reads isn't", async () => {
  const { host, sent, until } = await setup({
    language: "Deutsch",
    ntfyTopic: TOPIC,
    ntfyServer: "https://ntfy.example",
    webhookUrl: HOOK,
  });
  await host.emit(finished());
  await until(2);
  const ntfy = () => sent.filter((s) => s.host === "ntfy.example").at(-1)!.body;
  expect(ntfy()).toMatchObject({ title: "Torrent fertig", message: "ubuntu-26.04.iso (1,4 GB)" });

  // The error was kept by the server, which has it in both languages.
  await host.emit(failed("the disk is full"), { de: failed("der Datenträger ist voll") });
  await until(4);
  expect(ntfy().title).toBe("Torrent-Fehler");
  expect(ntfy().message).toContain("der Datenträger ist voll");
  const hook = sent.filter((s) => s.host === "hook.example").at(-1)!.body;
  expect(JSON.stringify(hook)).toContain("the disk is full");

  for (let i = 0; i < 12; i++) await host.emit(finished({ name: `t${i}`, size: 0 }));
  await until(17);
  expect(ntfy().title).toBe("12 Torrents fertig");
  expect(ntfy().message).toContain("und 2 weitere");
});

test("a test is sent in the language of the settings, and its result is in the reader's", async () => {
  const { host, sent } = await setup({ language: "Русский", ntfyTopic: TOPIC, ntfyServer: "https://ntfy.example" }, () =>
    new Response("", { status: 401 }),
  );
  const { results } = await (await host.request("POST", "/test", { language: "de" })).json();
  expect(sent[0]!.body.title).toBe("Проверка от apitorrent");
  expect(results[0].problem).toStartWith("ntfy.example antwortete mit 401: der Zugriff wurde verweigert.");
});

test("many at once are one message, and each its own for a webhook", async () => {
  const { host, sent, until } = await setup({ onAdded: true, ntfyTopic: TOPIC, ntfyServer: "https://ntfy.example", webhookUrl: HOOK });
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

test("email is set up with a server and an address, and says who it's from", async () => {
  const { host, until } = await setup({ emailServer: "smtp.example.com" });
  await host.emit(finished());
  await Bun.sleep(20);
  expect(host.emails).toEqual([]);
  const base = { emailServer: "smtp.example.com", emailTo: "you@example.org", emailSecurity: "STARTTLS" as const };
  const cases = [
    [{}, "apitorrent <you@example.org>"],
    [{ emailUsername: "me" }, "apitorrent <you@example.org>"],
    [{ emailUsername: "me@example.com" }, "apitorrent <me@example.com>"],
    [{ emailUsername: "me@example.com", emailFrom: "Box <box@example.com>" }, "Box <box@example.com>"],
  ] as const;
  for (const [i, [over, from]] of cases.entries()) {
    host.setSettings({ ...base, ...over });
    await host.emit(finished({ name: "a\r\nBcc: x@example.org" }));
    await host.emit(finished({ id: "t2" }));
    await until(i + 1, host.emails);
    expect(host.emails[i]).toMatchObject({ from, security: "starttls", subject: "2 torrents finished" });
  }
  host.setSettings({ ...base, emailSecurity: "TLS" });
  await host.emit(failed("no space", { name: "a\r\nBcc: x@example.org" }));
  await until(5, host.emails);
  expect(host.emails[4]).toMatchObject({ security: "tls", subject: "Torrent error: a Bcc: x@example.org" });
});

test("email is tried again when that can help", async () => {
  const errors = ["try_later", "unreachable", null, "sign_in_refused", "refused", "invalid_request"];
  let n = 0;
  const { emailTo, emailServer, emailUsername, emailPassword } = ALL;
  const { host, until } = await setup({ emailTo, emailServer, emailUsername, emailPassword }, undefined, () => {
    const code = errors[n++];
    if (code) throw new ApitorrentError(code, "535 no mail-password, see https://help.example/?key=hook-key");
  });
  for (const [i, sent] of [3, 4, 5, 6].entries()) {
    await host.emit(finished({ name: `t${i}` }));
    await until(sent, host.emails);
    await Bun.sleep(20);
  }
  expect(host.emails.map((e) => e.subject.at(-1))).toEqual(["0", "0", "0", "1", "2", "3"]);
  expect(logged.filter((l) => l.includes("will try again"))).toHaveLength(2);
  expect(logged.filter((l) => l.includes("not delivered"))).toEqual([
    "Email: not delivered: smtp.example.com: sign-in was refused. Check the username and password, and whether it needs an app password: 535 no …, see help.example",
    "Email: not delivered: smtp.example.com: 535 no …, see help.example",
    "Email: not delivered: smtp.example.com: 535 no …, see help.example",
  ]);
});

test("a test says how each service went, without a secret", async () => {
  const { host, sent } = await setup(ALL, (_, request) => {
    const { host } = new URL(request.url);
    if (host === "ntfy.example") return new Response(null, { status: 200 });
    if (host === "api.telegram.org") throw new TypeError(`error sending request for url (${request.url})`);
    if (host === "slack.example") return new Response("invalid_token", { status: 403 });
    if (host === "api.pushover.net") return Response.json({ user: "pushover-user is invalid", status: 0 }, { status: 400 });
    if (host === "gotify.example") return new Response(null, { status: 401 });
    if (host === "discord.example") return new Response(`{"message":"${DISCORD}"}`, { status: 404 });
    throw new TypeError(`error sending request for url (${HOOK}): Bearer hook-token`);
  });
  const r = await host.request("POST", "/test");
  const text = await r.text();
  expect(JSON.parse(text)).toEqual({
    results: [
      { name: "ntfy", ok: true },
      { name: "Email", ok: true },
      { name: "Telegram", ok: false, problem: "api.telegram.org: error sending request for url (api.telegram.org" },
      { name: "Slack", ok: false, problem: expect.stringContaining("slack.example answered 403: the webhook wasn't accepted.") },
      { name: "Pushover", ok: false, problem: expect.stringContaining("api.pushover.net answered 400: the user key or") },
      { name: "Gotify", ok: false, problem: expect.stringContaining("gotify.example answered 401: the app token") },
      { name: "Discord", ok: false, problem: expect.stringContaining("discord.example answered 404: nothing was found there.") },
      { name: "Webhook", ok: false, problem: expect.stringContaining("hook.example: error sending request") },
    ],
  });
  for (const secret of SECRETS) expect(text).not.toContain(secret);
  expect(sent.map((s) => s.body.event ?? s.body.title ?? s.body.embeds?.[0].title ?? s.body.text).sort()).toEqual([
    "Test from apitorrent",
    "Test from apitorrent",
    "Test from apitorrent",
    "Test from apitorrent",
    "Test from apitorrent\nNotifications work.",
    "Test from apitorrent: Notifications work.",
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
  expect(secret.sort()).toEqual([
    "discordWebhookUrl",
    "emailPassword",
    "gotifyToken",
    "ntfyToken",
    "ntfyTopic",
    "pushoverToken",
    "pushoverUserKey",
    "slackWebhookUrl",
    "telegramBotToken",
    "webhookAuthorization",
    "webhookUrl",
  ]);
});

test("an error stands out, and a service half set up gets nothing", async () => {
  const { host, sent, until } = await setup({
    pushoverUserKey: "pushover-user",
    pushoverToken: "pushover-token",
    gotifyServer: "https://gotify.example",
    gotifyToken: "gotify-token",
    telegramBotToken: "123456:telegram-token",
  });
  await host.emit(failed("disk full"));
  await until(2);
  await Bun.sleep(20);
  expect(sent.map((s) => [s.host, s.body.priority]).sort()).toEqual([
    ["api.pushover.net", 1],
    ["gotify.example", 8],
  ]);
});

test("Pushover isn't asked again once its messages are used up, and Telegram is when it says to wait", async () => {
  const { pushoverUserKey, pushoverToken, telegramBotToken, telegramChatId } = ALL;
  const { host, sent, until } = await setup(
    { pushoverUserKey, pushoverToken, telegramBotToken, telegramChatId },
    (_, request) =>
      new URL(request.url).host === "api.pushover.net" || sent.filter((s) => s.host === "api.telegram.org").length < 2
        ? new Response(null, { status: 429 })
        : new Response(),
  );
  await host.emit(finished());
  await until(3);
  await Bun.sleep(20);
  expect(sent.map((s) => s.host).sort()).toEqual(["api.pushover.net", "api.telegram.org", "api.telegram.org"]);
  expect(logged.join("\n")).toContain("Pushover: not delivered: api.pushover.net answered 429: the application has sent all");
});

test("a name is only text", () => {
  expect(telegramText("by @someone")).toBe("by @\u2060someone");
  expect(slackText("<!channel> & <https://e.example|x>")).toBe("&lt;!channel&gt; &amp; &lt;https://e.example|x&gt;");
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
  expect([0, 999, 1000, 1_400_000_000, 250e9, 999.9e9].map((n) => sizeText(n))).toEqual(["0 B", "999 B", "1.0 kB", "1.4 GB", "250 GB", "1.0 TB"]);
  expect(clipBytes("ééé", 6)).toBe("ééé");
  expect(clipBytes("éééé", 7)).toBe("éé…");
  expect(clipChars("😀😀", 4)).toBe("😀😀");
  expect(clipChars("😀😀😀", 4)).toBe("😀…");
});
