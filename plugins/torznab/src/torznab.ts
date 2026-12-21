/**
 * Read a Torznab answer: RSS 2.0, with what is particular to torrents in `torznab:attr`
 * elements (or `newznab:attr`, the protocol it comes from).
 */

import type { SearchHit } from "@apitorrent/plugin-sdk";
import { child, childrenNamed, parseXml, textOf, type XmlElement } from "@apitorrent/plugin-sdk/xml";

/** What people are told about an endpoint that didn't work. */
export class TorznabError extends Error {
  constructor(
    message: string,
    /** The endpoint said it itself. */
    readonly fromServer = false,
  ) {
    super(message);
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
 * The torrent's page. Only the indexer's website: some endpoints give links to themselves,
 * which may hold the key and lead nowhere for whoever clicks them.
 */
function page(item: XmlElement, endpoint: URL): string | undefined {
  for (const text of [textOf(item, "comments"), textOf(item, "guid"), textOf(item, "link")]) {
    const url = text ? URL.parse(text) : null;
    if (!url || (url.protocol !== "https:" && url.protocol !== "http:")) continue;
    if (url.host === endpoint.host || url.username || url.password) continue;
    if (/\.torrent$/i.test(url.pathname) || /[?&](api_?key|passkey|token|auth\w*|rsskey|torrent_pass)=/i.test(url.search)) {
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
  const size = [textOf(item, "size"), attr.get("size"), ...enclosures.map((e) => e.attrs.length)]
    .map(count)
    .find((n) => n);
  const published = Date.parse(textOf(item, "pubDate") ?? attr.get("publishdate") ?? "");
  // An endpoint that asks several indexers says which one it was.
  const indexer = textOf(item, "prowlarrindexer", "jackettindexer") ?? attr.get("indexer");
  return {
    title,
    size,
    seeders,
    leechers,
    published: Number.isNaN(published) ? undefined : published,
    indexer,
    infoHash,
    magnet,
    torrent: file,
    details: page(item, endpoint),
  };
}

/** What `endpoint` answered. Throws what it says went wrong, if it does. */
export function parseResults(xml: string, endpoint: URL): SearchHit[] {
  const root = parseXml(xml);
  if (root?.name === "error") {
    const why = root.attrs.description?.trim();
    throw new TorznabError(why ? `it says: ${why}` : `it answered with error ${root.attrs.code ?? "?"}`, true);
  }
  const channel = root?.name === "rss" ? child(root, "channel") : undefined;
  if (!channel) {
    throw new TorznabError("it didn't answer as Torznab does: check that its URL is an indexer's Torznab URL");
  }
  return childrenNamed(channel, "item").flatMap((item) => hit(item, endpoint) ?? []);
}
