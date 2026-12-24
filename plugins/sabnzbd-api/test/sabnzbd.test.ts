import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { join as pathJoin } from "node:path";

import type { DownloadSummary, PluginCaller, PluginManifest } from "@apitorrent/plugin-sdk";
import { createTestHost } from "@apitorrent/plugin-sdk/testing";

import plugin, { type Settings } from "../src/index";
import { DISK_MESSAGE, duration, historySlot, inHistory, join, nameAndPassword, queueSlot, units } from "../src/map";
import manifestJson from "../manifest.json";

const manifest = manifestJson as unknown as PluginManifest;
const DOWNLOADS = "/data/downloads";
const TOKEN = "apt_full_token";
const READ_TOKEN = "apt_read_token";
const NZB = `<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"></nzb>`;

const admin: PluginCaller = { userId: "u1", userName: "alice", role: "admin", mayWrite: true };
const reader: PluginCaller = { userId: "u2", userName: "bob", role: "viewer", mayWrite: false };

function post(over: Partial<DownloadSummary> = {}): DownloadSummary {
  return {
    id: "00000000000000aa",
    space: 1,
    kind: "usenet",
    name: "Show.S01E02",
    host: "",
    state: "downloading",
    problem: null,
    message: null,
    size: 100 * 1024 * 1024,
    done: 25 * 1024 * 1024,
    stepDone: null,
    downloadRate: 1024 * 1024,
    savePath: DOWNLOADS,
    label: "tv",
    tags: [],
    queuePosition: 0,
    forced: false,
    rateLimit: 0,
    addedAt: 1_766_000_000_000,
    completedAt: null,
    ...over,
  };
}

interface Init {
  method?: "GET" | "POST";
  caller?: PluginCaller | null;
  upload?: { name: string; filename: string };
}

async function app(downloads: DownloadSummary[] = [], settings: Partial<Settings> = {}) {
  const fetched: string[] = [];
  const host = createTestHost<Settings>({
    manifest,
    settings,
    downloads,
    app: { downloadDir: DOWNLOADS },
    stats: { freeSpace: 5 * 1024 ** 3 },
    tokens: { [TOKEN]: admin, [READ_TOKEN]: reader },
    fetch: (request) => {
      fetched.push(request.url);
      return new Response(NZB, { headers: { "content-disposition": `attachment; filename="Other.Release.nzb"` } });
    },
  });
  await host.start(plugin);
  const raw = (query: string, init: Init = {}) => {
    const headers = new Headers();
    let body: string | undefined;
    if (init.upload) {
      const b = "----------------------------8dd1f6a2b3c4d5e";
      headers.set("content-type", `multipart/form-data; boundary=${b}`);
      body =
        `--${b}\r\nContent-Disposition: form-data; name="${init.upload.name}"; filename="${init.upload.filename}"\r\n` +
        `Content-Type: application/x-nzb\r\n\r\n${NZB}\r\n--${b}--\r\n`;
    }
    return host.request(init.method ?? "GET", `/api?${query}`, { caller: init.caller ?? null, headers, body });
  };
  /** A request with a key, and its answer. */
  const ask = async (query: string, init: Init & { token?: string } = {}) =>
    (await raw(`${query}&apikey=${init.token ?? TOKEN}`, init)).json();
  return { host, raw, ask, fetched };
}

interface Step {
  name: string;
  method?: "GET" | "POST";
  query?: string;
  upload?: { name: string; filename: string };
  /** What apitorrent did to the download in the meantime. */
  becomes?: Partial<DownloadSummary>;
  /** What is at a path of the answer. Text that starts with `^` is a pattern. */
  at?: Record<string, unknown>;
}

const fixtures = readdirSync(pathJoin(import.meta.dir, "fixtures")).map(
  (f) => JSON.parse(readFileSync(pathJoin(import.meta.dir, "fixtures", f), "utf8")) as { client: string; steps: Step[] },
);

describe("pinned client conversations", () => {
  for (const fx of fixtures) {
    test(fx.client, async () => {
      const { host, raw } = await app([], { downloadHosts: ["http://127.0.0.1:9696"] });
      const subst = (s: string) =>
        s.replaceAll("$TOKEN", TOKEN).replaceAll("$DOWNLOADS", DOWNLOADS).replaceAll("$ID", host.addedDownloads[0]?.id ?? "$ID");
      for (const step of fx.steps) {
        const where = `${fx.client}: ${step.name}`;
        if (step.becomes) Object.assign(host.downloads[0]!, step.becomes);
        if (!step.query) continue;
        const r = await raw(subst(step.query), { method: step.method, upload: step.upload });
        expect(r.status, where).toBe(200);
        const answer = await r.json();
        for (const [path, want] of Object.entries(step.at ?? {})) {
          const got = path.split(".").reduce((o, k) => o?.[k], answer);
          if (typeof want === "string" && want.startsWith("^")) expect(got, `${where}: ${path}`).toMatch(new RegExp(want));
          else expect(got, `${where}: ${path}`).toEqual(typeof want === "string" ? subst(want) : want);
        }
      }
      await host.stop();
    });
  }
});

describe("signing in", () => {
  test("a read-only token watches, and changes nothing", async () => {
    const { host, ask } = await app([post()]);
    expect((await ask("mode=queue", { token: READ_TOKEN })).queue.slots).toHaveLength(1);
    for (const q of [
      "mode=queue&name=delete&value=all",
      "mode=pause",
      "mode=queue&name=pause&value=00000000000000aa",
      "mode=history&name=delete&value=all",
      "mode=addurl&name=http://x.example/a.nzb",
    ]) {
      expect(await ask(q, { token: READ_TOKEN }), q).toEqual({ status: false, error: "This apitorrent API token is read-only. Use one that can manage downloads" });
    }
    expect(host.removedDownloads).toEqual([]);
    expect(host.downloadControls).toEqual([]);
  });

  test("a revoked token stops working at once", async () => {
    const { host, ask } = await app();
    expect((await ask("mode=queue")).queue).toBeDefined();
    host.revokeToken(TOKEN);
    expect(await ask("mode=queue")).toEqual({ status: false, error: "API Key Incorrect" });
  });

  test("a link on another website can't change anything", async () => {
    const { host, raw } = await app([post()]);
    expect((await (await raw("mode=queue", { caller: admin })).json()).queue.slots).toHaveLength(1);
    const r = await raw("mode=queue&name=delete&value=all", { caller: admin });
    expect(await r.json()).toEqual({ status: false, error: "API Key Required" });
    expect(host.removedDownloads).toEqual([]);
    // The server refuses a POST from another site itself.
    await raw("mode=queue&name=delete&value=all", { method: "POST", caller: admin });
    expect(host.removedDownloads).toHaveLength(1);
  });

  test("what isn't there is refused as SABnzbd does", async () => {
    const { ask } = await app();
    for (const mode of ["shutdown", "constructor", "", "queue&name=toString"]) {
      expect(await ask(`mode=${mode}`), mode).toEqual({ status: false, error: "not implemented" });
    }
  });
});

describe("adding", () => {
  const add = (filename: string) => ({ method: "POST" as const, upload: { name: "name", filename } });

  test("names, passwords, categories, and priorities", async () => {
    const { host, ask } = await app();
    await ask("mode=addfile&cat=tv&priority=2", add("A.Release{{se cret}}.nzb"));
    await ask("mode=addfile&cat=*&priority=1&nzbname=Better.Name&password=pw", add("x.nzb"));
    await ask("mode=addfile&cat=Default&priority=-2", add("Third.nzb"));
    expect(host.addedDownloads).toMatchObject([
      { name: "A.Release", password: "se cret", label: "tv", paused: false },
      { name: "Better.Name", password: "pw", label: undefined, paused: false },
      { name: "Third", password: undefined, label: undefined, paused: true },
    ]);
    // Where a label's downloads go is up to the space.
    expect(host.addedDownloads[0]!.savePath).toBeUndefined();
    const [first, second] = host.addedDownloads;
    expect(host.downloadControls).toEqual([
      { id: first!.id, action: "resume", force: true },
      { id: second!.id, action: "queue", to: "top" },
    ]);
  });

  test("an add without a file is refused", async () => {
    const { ask } = await app();
    expect(await ask("mode=addfile", { method: "POST" })).toEqual({ status: false, error: "expects one parameter" });
  });

  test("links are fetched only from hosts an admin allowed, and refusals don't repeat their keys", async () => {
    const { host, ask, fetched } = await app([], { downloadHosts: ["indexer.example"] });
    const bad = await ask(`mode=addurl&name=${encodeURIComponent("https://other.example/get?apikey=hush")}`);
    expect(bad.status).toBe(false);
    expect(bad.error).toContain("other.example");
    expect(bad.error).not.toContain("hush");
    expect(fetched).toEqual([]);
    const good = await ask(`mode=addurl&name=${encodeURIComponent("https://indexer.example/get?id=1")}&cat=movies`);
    expect(good.status).toBe(true);
    expect(host.addedDownloads[0]).toMatchObject({ name: "Other.Release", label: "movies" });
    expect((await ask("mode=addurl&name=nonsense")).status).toBe(false);
  });
});

describe("the lists", () => {
  test("only Usenet downloads, in the queue's order, by category, with limits", async () => {
    const { ask } = await app([
      post({ id: "b", queuePosition: 3 }),
      post({ id: "a", queuePosition: 1, label: null }),
      post({ id: "link", kind: "link" }),
      post({ id: "c", queuePosition: 5, state: "queued" }),
    ]);
    const ids = async (q: string) =>
      (await ask(`mode=queue&${q}`)).queue.slots.map((s: { nzo_id: string }) => s.nzo_id);
    expect(await ids("start=0&limit=0")).toEqual(["a", "b", "c"]);
    expect(await ids("category=tv")).toEqual(["b", "c"]);
    expect(await ids("cat=*")).toEqual(["a"]);
    expect(await ids("start=1&limit=1")).toEqual(["b"]);
    expect(await ids("status=Queued")).toEqual(["c"]);
    expect(await ids("nzo_ids=a,c")).toEqual(["a", "c"]);
    const { queue } = await ask("mode=queue&limit=1");
    expect(queue).toMatchObject({ noofslots: 3, status: "Downloading", diskspace1: "5.00", paused: false, mb: "300.00" });
  });

  test("the history has the latest first, after what is being worked on", async () => {
    const { ask } = await app([
      post({ id: "old", state: "complete", completedAt: 1000 }),
      post({ id: "new", state: "complete", completedAt: 3000 }),
      post({ id: "bad", state: "error", problem: "incomplete", message: "3 articles are missing" }),
      post({ id: "now", state: "unpacking", stepDone: 0.5, addedAt: 1_766_000_000_001 }),
    ]);
    const { history } = await ask("mode=history");
    expect(history.slots.map((s: { nzo_id: string }) => s.nzo_id)).toEqual(["now", "bad", "new", "old"]);
    expect(history).toMatchObject({ noofslots: 4, ppslots: 1 });
    expect((await ask("mode=history&failed_only=1")).history.slots).toMatchObject([
      { nzo_id: "bad", status: "Failed", fail_message: "3 articles are missing" },
    ]);
  });

  test("labels in use are categories too", async () => {
    const { ask } = await app([post({ label: "anime" }), post({ id: "x", kind: "link", label: "iso" })]);
    expect((await ask("mode=get_cats")).categories).toEqual(["*", "tv", "movies", "music", "books", "prowlarr", "anime"]);
  });
});

describe("changes", () => {
  test("a finished post's files stay, and those of others go", async () => {
    const { host, ask } = await app([
      post({ id: "done", state: "complete", completedAt: 1 }),
      post({ id: "bad", state: "error", problem: "cantUnpack" }),
      post({ id: "going" }),
      post({ id: "link", kind: "link" }),
    ]);
    const both = await ask("mode=history&name=delete&del_files=1&value=done,bad");
    expect(both).toEqual({ status: true, nzo_ids: ["done", "bad"] });
    expect(await ask("mode=queue&name=delete&value=going,link")).toEqual({ status: true, nzo_ids: ["going"] });
    expect(host.removedDownloads).toEqual([
      { id: "done", deleteFiles: false },
      { id: "bad", deleteFiles: true },
      { id: "going", deleteFiles: true },
    ]);
    expect(await ask("mode=queue&name=delete&value=nothing")).toEqual({ status: false, nzo_ids: [] });
  });

  test("clearing the history leaves what is still being worked on, and what waits for a password", async () => {
    const { host, ask } = await app([
      post({ id: "done", state: "complete", completedAt: 1 }),
      post({ id: "bad", state: "error", problem: "incomplete" }),
      post({ id: "locked", state: "error", problem: "needsPassword" }),
      post({ id: "busy", state: "unpacking" }),
    ]);
    await ask("mode=history&name=delete&value=failed");
    expect(host.removedDownloads.map((r) => r.id)).toEqual(["bad"]);
    await ask("mode=history&name=delete&value=all");
    expect(host.removedDownloads.map((r) => r.id)).toEqual(["bad", "done"]);
  });

  test("pausing, priorities, passwords, categories, and trying again", async () => {
    const { host, ask } = await app([
      post({ id: "a", forced: true }),
      post({ id: "b", state: "paused" }),
      post({ id: "c", state: "error", problem: "needsPassword" }),
      post({ id: "d", state: "error", problem: "incomplete" }),
    ]);
    const did = async (q: string) => {
      host.downloadControls.length = 0;
      const answer = await ask(q);
      return [answer, host.downloadControls.map(({ id, action, ...rest }) => [id, action, ...Object.values(rest)])];
    };
    expect(await did("mode=pause")).toEqual([{ status: true }, [["a", "pause"]]]);
    expect(await did("mode=resume")).toEqual([{ status: true }, [["b", "resume", false]]]);
    expect(await did("mode=queue&name=priority&value=a&value2=-1")).toEqual([
      { position: 0 },
      [["a", "resume", false], ["a", "queue", "bottom"]],
    ]);
    expect((await did("mode=queue&name=priority&value=a&value2=x"))[0]).toEqual({
      status: false,
      error: "expects an integer value",
    });
    expect(await did("mode=queue&name=rename&value=c&value2=Name&value3=pw")).toEqual([
      { status: true, nzo_ids: ["c"] },
      [["c", "setPassword", "pw"]],
    ]);
    expect(await did("mode=change_cat&value=a&value2=movies")).toEqual([
      { status: true, nzo_ids: ["a"] },
      [["a", "setLabel", "movies"]],
    ]);
    expect((await did("mode=change_cat&value=a&value2=*"))[1]).toEqual([["a", "setLabel", null]]);
    expect(await did("mode=retry&value=d")).toEqual([{ status: true, nzo_id: "d" }, [["d", "resume", false]]]);
    expect((await did("mode=retry&value=a"))[0]).toEqual({ status: false, error: "item does not exist" });
  });
});

describe("SABnzbd's shapes", () => {
  test("a release isn't blamed for what isn't its fault", () => {
    const locked = post({ state: "error", problem: "needsPassword" });
    expect(inHistory(locked)).toBe(false);
    expect(queueSlot(locked, 0)).toMatchObject({ status: "Paused", filename: "ENCRYPTED / Show.S01E02" });
    expect(inHistory(post({ state: "error", problem: "newsServer" }))).toBe(false);
    expect(historySlot(post({ state: "error", problem: "disk", message: "no space" })).fail_message).toBe(DISK_MESSAGE);
  });

  test("numbers, times, and paths", () => {
    expect(queueSlot(post(), 4)).toMatchObject({
      index: 4,
      mb: "100.00",
      mbleft: "75.00",
      percentage: "25",
      timeleft: "0:01:15",
    });
    expect(queueSlot(post({ size: null, done: 5, downloadRate: 0 }), 0)).toMatchObject({
      mb: "0.00",
      mbleft: "0.00",
      percentage: "0",
      timeleft: "0:00:00",
    });
    expect(duration(90061)).toBe("1:01:01:01");
    expect(units(1536)).toBe("1.5 KB");
    expect(join("C:\\Downloads", "A")).toBe("C:\\Downloads\\A");
    expect(join("/", "A")).toBe("/A");
    expect(historySlot(post({ state: "unpacking", stepDone: 0.42 }))).toMatchObject({
      status: "Extracting",
      storage: "",
      action_line: "Extracting: 42%",
    });
    expect(nameAndPassword("A {{b}}")).toEqual({ name: "A", password: "b" });
    expect(nameAndPassword("A.B")).toEqual({ name: "A.B" });
  });
});
