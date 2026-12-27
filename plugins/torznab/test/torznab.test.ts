import { afterEach, describe, expect, test } from "bun:test";

import type { PluginManifest, SearchHit, SearchSource } from "@apitorrent/plugin-sdk";
import { readTranslations } from "@apitorrent/plugin-sdk/build";
import { createTestHost } from "@apitorrent/plugin-sdk/testing";

import plugin, { type Endpoint, searchUrl, type Settings } from "../src/index";
import { parseResults } from "../src/torznab";
import manifestJson from "../manifest.json";

const manifest = manifestJson as unknown as PluginManifest;
const translated = { ...manifest, translations: await readTranslations(`${import.meta.dir}/../locales`) };
const KEY = "0123456789abcdef";
const at = new URL("http://indexers.lan:9696/1/api");
const hash = (c: string) => c.repeat(40);

const feed = (items: string) => `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:atom="http://www.w3.org/2005/Atom" xmlns:torznab="http://torznab.com/schemas/2015/feed">
  <channel><title>Mine</title>${items}</channel></rss>`;

const endpoint = (e: Partial<Endpoint>): Endpoint => ({
  name: "Mine",
  url: "http://indexers.lan:9696/1/",
  apiKey: KEY,
  categories: "",
  enabled: true,
  ...e,
});

describe("answers", () => {
  test("a full item", () => {
    const [hit, ...rest] = parseResults(
      feed(`<item>
        <title>Some Film &amp; more 2160p</title>
        <guid>https://site.example/torrent/1</guid>
        <prowlarrindexer id="3" type="private">Site</prowlarrindexer>
        <comments>https://site.example/torrent/1#comments</comments>
        <pubDate>Mon, 07 Dec 2026 10:00:00 GMT</pubDate>
        <size>123456789</size>
        <link>http://indexers.lan:9696/1/download?apikey=${KEY}&amp;link=abc</link>
        <enclosure url="http://indexers.lan:9696/1/download?apikey=${KEY}&amp;link=abc" length="123456789" type="application/x-bittorrent"/>
        <torznab:attr name="category" value="2000"/>
        <torznab:attr name="seeders" value="12"/>
        <torznab:attr name="peers" value="15"/>
        <torznab:attr name="infohash" value="${hash("A")}"/>
      </item>`),
      at,
    );
    expect(rest).toEqual([]);
    expect(hit).toEqual({
      title: "Some Film & more 2160p",
      size: 123456789,
      seeders: 12,
      leechers: 3,
      published: Date.UTC(2026, 11, 7, 10),
      indexer: "Site",
      infoHash: hash("A"),
      magnet: undefined,
      torrent: `http://indexers.lan:9696/1/download?apikey=${KEY}&link=abc`,
      details: "https://site.example/torrent/1#comments",
    });
  });

  test("a Usenet post", () => {
    const item = (more: string) => `<item>
      <title>Some.Film.2160p</title>
      <guid isPermaLink="true">https://nzb.example/details/abc</guid>
      <link>https://api.nzb.example/getnzb/abc.nzb&amp;i=1&amp;r=${KEY}</link>
      <pubDate>Mon, 07 Dec 2026 10:00:00 GMT</pubDate>${more}
      <enclosure url="https://api.nzb.example/getnzb/abc.nzb&amp;i=1&amp;r=${KEY}" length="987654321" type="application/x-nzb"/>
      <newznab:attr name="category" value="2045"/>
      <newznab:attr name="grabs" value="7"/>
    </item>`;
    const [full, bare] = parseResults(
      feed(item(`<newznab:attr name="usenetdate" value="Sun, 06 Dec 2026 08:00:00 GMT"/><newznab:attr name="size" value="1000"/>`) + item("")),
      new URL("https://nzb-api.example/api"),
    );
    expect(full).toEqual({
      title: "Some.Film.2160p",
      size: 1000,
      published: Date.UTC(2026, 11, 6, 8),
      indexer: undefined,
      nzb: `https://api.nzb.example/getnzb/abc.nzb&i=1&r=${KEY}`,
      details: "https://nzb.example/details/abc",
    });
    expect(bare).toMatchObject({ size: 987654321, published: Date.UTC(2026, 11, 7, 10) });
  });

  test("a post's link is never shown as its page", () => {
    const link = `https://other.example/getnzb/abc?i=1&amp;r=${KEY}`;
    const [hit] = parseResults(
      feed(`<item><title>x</title><guid>abc</guid><link>${link}</link><enclosure url="${link}" type="application/x-nzb"/></item>`),
      at,
    );
    expect(hit!.nzb).toContain(KEY);
    expect(hit!.details).toBeUndefined();
  });

  test("magnet links, wherever they are", () => {
    const magnet = `magnet:?xt=urn:btih:${hash("b")}&amp;dn=x`;
    const hits = parseResults(
      feed(`
      <item><title>a</title><link>${magnet}</link></item>
      <item><title>b</title><enclosure url="${magnet}" length="0" type="application/x-bittorrent"/></item>
      <item><title>c</title><torznab:attr name="magneturl" value="${magnet}"/><link>https://site.example/c.torrent</link></item>
      <item><title>d</title><newznab:attr name="infohash" value="${hash("c")}"/></item>
      <item><title>nothing to add</title><guid>1</guid></item>
      <item><link>${magnet}</link></item>`),
      at,
    );
    expect(hits.map((h) => h.title)).toEqual(["a", "b", "c", "d"]);
    expect(hits.slice(0, 3).map((h) => h.magnet)).toEqual(Array(3).fill(magnet.replace("&amp;", "&")));
    expect(hits[2]!.torrent).toBe("https://site.example/c.torrent");
    expect(hits[3]).toMatchObject({ infoHash: hash("c") });
    expect(hits[1]!.size).toBeUndefined();
  });

  test("only a page on the indexer's website is shown", () => {
    const page = (url: string) =>
      parseResults(
        feed(`<item><title>a</title><guid>${url}</guid><link>https://dl.example/x.torrent</link></item>`),
        at,
      )[0]!.details;
    expect(page("https://site.example/t/1")).toBe("https://site.example/t/1");
    for (const url of [
      `http://indexers.lan:9696/1/details?id=1`,
      "https://site.example/dl?passkey=secret",
      "https://site.example/dl?id=1&amp;apikey=secret",
      "https://user:secret@site.example/t/1",
      "https://site.example/files/1.torrent",
      "urn:uuid:1",
      "javascript:alert(1)",
    ]) {
      expect(page(url)).toBeUndefined();
    }
  });

  test("errors", () => {
    expect(() => parseResults('<error code="100" description="Invalid API Key"/>', at)).toThrow("Invalid API Key");
    for (const other of ["<html><body>Sign in</body></html>", "", "{}", "<rss></rss>"]) {
      expect(() => parseResults(other, at)).toThrow("didn't answer as Torznab or Newznab does");
    }
  });
});

describe("requests", () => {
  test("URLs with and without the api at the end", () => {
    for (const url of ["http://h:1/1", "http://h:1/1/", "http://h:1/1/api", "http://h:1/1/api/?t=caps&limit=5#x"]) {
      expect(searchUrl(endpoint({ url }), "a b&c").href).toBe(
        `http://h:1/1/api?t=search&q=a+b%26c&extended=1&limit=100&apikey=${KEY}`,
      );
    }
    const u = searchUrl(endpoint({ apiKey: undefined, categories: " 2000, 5000 ", url: "https://h/torznab?x=1" }), "q");
    expect(u.href).toBe("https://h/torznab/api?x=1&t=search&q=q&extended=1&limit=100&cat=2000%2C5000");
  });

  test("what can't work says why, without the key", () => {
    const why = (e: Partial<Endpoint>) => {
      try {
        searchUrl(endpoint(e), "q");
      } catch (x) {
        return (x as Error).message;
      }
      return "";
    };
    expect(why({ url: "http://h/api?apikey=sneaky" })).toMatch(/take it out/);
    expect(why({ url: "http://h/api?ApiKey=sneaky" })).not.toContain("sneaky");
    expect(why({ url: "http://u:sneaky@h/" })).toMatch(/password/);
    expect(why({ categories: "films" })).toMatch(/must be numbers/);
  });
});

describe("the plugin", () => {
  let host: ReturnType<typeof createTestHost<Settings>>;
  const start = async (endpoints: Partial<Endpoint>[], answer: (r: Request) => Response) => {
    host = createTestHost<Settings>({ manifest: translated, settings: { endpoints: endpoints as Endpoint[] }, fetch: answer });
    await host.start(plugin);
  };
  const search = async (source: string) =>
    (await host.callRole("search", "search", { query: "film", source })) as SearchHit[];
  afterEach(() => host.stop());

  test("asks the endpoints that are on, each on its own", async () => {
    await start(
      [
        { name: "One", url: "http://10.0.0.5:9696/1", apiKey: KEY },
        { name: "Off", url: "http://off.example/", enabled: false },
        { name: "Two", url: "https://two.example/api/v2.0/indexers/all/results/torznab" },
      ],
      (r) =>
        new URL(r.url).host === "two.example"
          ? new Response(null, { status: 500 })
          : new Response(feed(`<item><title>x</title><link>https://a.example/x.torrent</link></item>`)),
    );
    const sources = (await host.callRole("search", "sources")) as SearchSource[];
    expect(sources).toEqual([
      { id: "0", name: "One" },
      { id: "2", name: "Two" },
    ]);
    expect((await search("0")).map((h) => h.title)).toEqual(["x"]);
    await expect(search("2")).rejects.toThrow("HTTP 500");
    await expect(search("9")).rejects.toThrow("removed");
    expect(host.fetches.map((r) => new URL(r.url).pathname)).toEqual([
      "/1/api",
      "/api/v2.0/indexers/all/results/torznab/api",
    ]);
  });

  test("a problem can be read in any language", async () => {
    await start([{ name: "One", url: "http://10.0.0.5:9696/1", apiKey: KEY }], () => new Response("nope", { status: 401 }));
    const problem = await search("0").then(() => null, (e: unknown) => e);
    expect(host.translate(problem, null)).toContain("didn't accept the API key");
    expect(host.translate(problem, "de")).toContain("der API-Schlüssel wurde nicht akzeptiert");
  });

  test("says what an endpoint said, or what its status means", async () => {
    const answers: [Response, string][] = [
      [new Response('<error code="100" description="Wrong key"/>', { status: 401 }), "it says: Wrong key"],
      [new Response("nope", { status: 401 }), "didn't accept the API key"],
      [new Response("<html/>", { status: 404 }), "nothing at this URL"],
      [new Response("", { status: 429 }), "try again later"],
      [new Response('<error code="201"/>'), "error 201"],
    ];
    let next = answers[0]![0];
    await start([{ name: "One", url: "http://10.0.0.5:9696/1", apiKey: KEY }], () => next);
    for (const [response, message] of answers) {
      next = response;
      await expect(search("0")).rejects.toThrow(message);
    }
  });
});
