/**
 * Read a Torznab or Newznab answer: RSS 2.0, with what is particular to torrents in `torznab:attr`
 * elements, and to Usenet posts in `newznab:attr` ones. Torznab comes from Newznab, and some mix
 * them, so what an item is comes from the type of its file.
 */

import { text, TextError, type SearchHit, type Text } from "@apitorrent/plugin-sdk";
import { child, childrenNamed, parseXml, textOf, type XmlElement } from "@apitorrent/plugin-sdk/xml";

/** What people are told about an endpoint that didn't work. */
export class TorznabError extends TextError {
  constructor(
    why: Text,
    /** The endpoint said it itself. */
    readonly fromServer = false,
  ) {
    super(why);
  }
}

const HASH = /^([0-9a-f]{40}|[a-z2-7]{32}|[0-9a-f]{64})$/i;

/** The item's attributes, by lowercase name. The first of a name counts. */
function attributes(item: XmlElement): Map<string, string> {
  const found = new Map<string, string>();
  for (const el of item.children) {
    if (el.name !== "torznab:attr" && el.name !== "newznab:attr") continue;
    const name = el.attrs.name?.toLowerCase();
    const value = el.attrs.value?.trim();
    if (name && value && !found.has(name)) found.set(name, value);
  }
  return found;
}

function count(text: string | undefined): number | undefined {
  if (!text || !/^\d+$/.test(text.trim())) return undefined;
  return Number(text);
}

/**
 * Its page. Only the indexer's website: some endpoints give links to themselves, which may hold
 * the key and lead nowhere for whoever clicks them. A post's link is its NZB file, with the key in
 * it under names of all kinds.
 */
function page(item: XmlElement, endpoint: URL, isPost: boolean): string | undefined {
  for (const text of [textOf(item, "comments"), textOf(item, "guid"), isPost ? null : textOf(item, "link")]) {
    const url = text ? URL.parse(text) : null;
    if (!url || (url.protocol !== "https:" && url.protocol !== "http:")) continue;
    if (url.host === endpoint.host || url.username || url.password) continue;
    if (/\.(torrent|nzb)$/i.test(url.pathname) || /[?&](api_?key|passkey|token|auth\w*|rsskey|torrent_pass)=/i.test(url.search)) {
      continue;
    }
    return url.href;
  }
  return undefined;
}

function hit(item: XmlElement, endpoint: URL): SearchHit | null {
  const title = textOf(item, "title");
  if (!title) return null;
  const attr = attributes(item);
  const enclosures = childrenNamed(item, "enclosure").filter((e) => e.attrs.url);
  const nzb = enclosures.find((e) => /^application\/x-nzb\b/i.test(e.attrs.type?.trim() ?? ""))?.attrs.url!.trim();
  if (nzb && /^https?:/i.test(nzb)) return post(item, title, nzb, attr, endpoint);
  const links = [attr.get("magneturl"), textOf(item, "link"), ...enclosures.map((e) => e.attrs.url!.trim())];
  const magnet = links.find((l) => l && /^magnet:/i.test(l));
  // The enclosure is the file. The link is, for want of one.
  const files = links.slice(2).concat(links[1]);
  const file = files.find((l) => l && /^https?:/i.test(l));
  const hash = attr.get("infohash");
  const infoHash = hash && HASH.test(hash) ? hash : undefined;
  if (!magnet && !file && !infoHash) return null;

  const seeders = count(attr.get("seeders"));
  // "peers" are both kinds.
  const peers = count(attr.get("peers"));
  const leechers = count(attr.get("leechers")) ??
    (peers === undefined ? undefined : peers >= (seeders ?? 0) ? peers - (seeders ?? 0) : peers);
  return {
    title,
    size: sizeOf(item, attr),
    seeders,
    leechers,
    published: time(textOf(item, "pubDate"), attr.get("publishdate")),
    indexer: indexerOf(item, attr),
    infoHash,
    magnet,
    torrent: file,
    details: page(item, endpoint, false),
  };
}

function post(item: XmlElement, title: string, nzb: string, attr: Map<string, string>, endpoint: URL): SearchHit {
  return {
    title,
    size: sizeOf(item, attr),
    // When it was posted, which says how likely it is to be there still. The other is when the
    // indexer found it.
    published: time(attr.get("usenetdate"), textOf(item, "pubDate")),
    indexer: indexerOf(item, attr),
    nzb,
    details: page(item, endpoint, true),
  };
}

function sizeOf(item: XmlElement, attr: Map<string, string>): number | undefined {
  const lengths = childrenNamed(item, "enclosure").map((e) => e.attrs.length);
  return [textOf(item, "size"), attr.get("size"), ...lengths].map(count).find((n) => n);
}

/** The first of them that is a time. */
function time(...texts: (string | null | undefined)[]): number | undefined {
  return texts.map((t) => Date.parse(t ?? "")).find((t) => !Number.isNaN(t));
}

/** An endpoint that asks several indexers says which one it was. */
function indexerOf(item: XmlElement, attr: Map<string, string>): string | undefined {
  return textOf(item, "prowlarrindexer", "jackettindexer") ?? attr.get("indexer");
}

/** What `endpoint` answered. Throws what it says went wrong, if it does. */
export function parseResults(xml: string, endpoint: URL): SearchHit[] {
  const root = parseXml(xml);
  if (root?.name === "error") {
    const why = root.attrs.description?.trim();
    throw new TorznabError(why ? text("it says", {}, why) : text("it answered with error {code}", { code: root.attrs.code ?? "?" }), true);
  }
  const channel = root?.name === "rss" ? child(root, "channel") : undefined;
  if (!channel) {
    throw new TorznabError(
      text("it didn't answer as Torznab or Newznab does: check that its URL is an indexer's Torznab or Newznab URL"),
    );
  }
  return childrenNamed(channel, "item").flatMap((item) => hit(item, endpoint) ?? []);
}
