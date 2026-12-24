/**
 * qBittorrent's Web API v2, so Sonarr, Radarr, Prowlarr, autobrr, cross-seed and other
 * qBittorrent clients work with apitorrent unchanged.
 *
 * **Where.** Every route is under `/api/v2/`, below the plugin's prefix: clients take
 * `/api/v1/plugins/qbittorrent-api` as their URL base. For a client that can't set one,
 * the daemon can mount the plugin at the root of a port of its own
 * (`--plugin-listen qbittorrent-api=127.0.0.1:8080`).
 *
 * **Sign-in.** `auth/login` takes any username and an apitorrent API token as the
 * password, and answers with qBittorrent's `SID` cookie. The token is checked by
 * apitorrent; this plugin only ever holds the session id. Sessions last an hour unused
 * and end at once when the token is revoked or expires. A read-only token (or a viewer's)
 * can read but not change anything: writes answer 403. A request that signed in to
 * apitorrent itself (a bearer token, or a loopback request with authentication off) needs
 * no login.
 *
 * **Categories are labels, and tags are tags.** This plugin keeps only what apitorrent has
 * no place for: a category's save path, and tags no torrent has. Torrents' files stay inside
 * apitorrent's download directory.
 *
 * **Errors.** What can't be done answers with an error that says why: 400 for a missing or
 * unreadable parameter, 404 for an unknown endpoint or torrent, 409 when apitorrent refuses.
 * As in qBittorrent, hashes it doesn't know are skipped where a request may name several.
 *
 * **SSL torrents.** `torrents/SSLParameters` answers what is stored, except the private key: it
 * is always empty. `torrents/setSSLParameters` takes an empty key as "the one you have", so a
 * client that sends back what it read changes nothing. DH parameters may be empty too.
 *
 * It reports itself as qBittorrent 4.6.7 with Web API 2.9.3, so clients use the 4.x names
 * (`pause`/`resume`, `pausedUP`); the 5.x names (`stop`/`start`) work too.
 */

import {
  definePlugin,
  isApitorrentError,
  isNotCapable,
  type AddOptions,
  type Api,
  type CertificateInput,
  type PluginCaller,
  type SeedLimitAction,
  type TorrentDetail,
  type TorrentSummary,
} from "@apitorrent/plugin-sdk";

import { bool, cookie, num, readParams, type Params } from "@apitorrent/plugin-sdk/form";
import {
  fromFilePriority,
  hashMatches,
  isPeer,
  pieceStates,
  preferences,
  qbHash,
  queueing,
  queuePlaces,
  rateLimits,
  sequential,
  serverStats,
  splitAddress,
  topFolder,
  torrentFiles,
  torrentInfo,
  torrentPeers,
  torrentProperties,
  torrentTrackers,
  trackerTorrents,
  type Detailed,
  type TorrentInfo,
} from "./map";
import { cleanPath, isAbsolute, relativeSavePath } from "./paths";

export const QB_VERSION = "v4.6.7";
export const WEBAPI_VERSION = "2.9.3";

export interface Settings {
  downloadHosts: string[];
  categorySavePaths: boolean;
}

/** A category as kept here: its save path relative to the download directory. */
interface Category {
  savePath: string;
}

const CATEGORIES = "categories";
/** Every tag a client has used, so a tag stays listed when its last torrent loses it. */
const TAGS = "tags";
/** Before 1.2.0 this plugin kept torrents' tags itself, under `torrent-tags:<id>`. */
const OLD_TORRENT_TAGS = "torrent-tags:";

type Api_ = Api<Settings>;

/** What a handler gets. */
interface Call {
  api: Api_;
  request: Request;
  params: Params;
  caller: PluginCaller;
}

type Handler = (c: Call) => Promise<Response>;

const text = (body: string, status = 200) =>
  new Response(body, { status, headers: { "content-type": "text/plain; charset=UTF-8" } });
const json = (value: unknown) => Response.json(value);
const ok = () => text("Ok.");
const forbidden = () => text("Forbidden", 403);
const notFound = () => text("Not Found", 404);

/** A request that can't be done: what to answer. */
class Refused extends Error {
  constructor(message: string, readonly status = 409) {
    super(message);
  }
}

/** Why a call was refused, here or by apitorrent; `undefined` for anything else that went wrong. */
function refusal(e: unknown): string | undefined {
  if (e instanceof Refused) return e.message;
  return isApitorrentError(e) && e.code !== "internal" ? e.message : undefined;
}

/** A parameter qBittorrent requires: it may be empty, but not missing. */
function need(params: Params, name: string): string {
  const v = params.get(name);
  if (v === undefined) throw new Refused(`Missing required parameter: ${name}`, 400);
  return v;
}

// --- Stored categories and tags -------------------------------------------------------

async function categories(api: Api_): Promise<Record<string, Category>> {
  return (await api.kv.get<Record<string, Category>>(CATEGORIES)) ?? {};
}

/** Stored categories plus labels torrents carry: a category is a label. */
async function allCategories(api: Api_, torrents: TorrentSummary[]) {
  const stored = await categories(api);
  const app = await api.app.info();
  const out: Record<string, { name: string; savePath: string }> = {};
  for (const t of torrents) {
    if (t.label) out[t.label] = { name: t.label, savePath: "" };
  }
  for (const [name, c] of Object.entries(stored)) {
    out[name] = { name, savePath: c.savePath === "" ? "" : joinDownload(app.downloadDir, c.savePath) };
  }
  return out;
}

function joinDownload(dir: string, rel: string): string {
  const sep = dir.includes("\\") && !dir.includes("/") ? "\\" : "/";
  return `${dir.replace(/[\\/]+$/, "")}${sep}${rel.split("/").join(sep)}`;
}

/** qBittorrent's rules for category names; `/` makes subcategories. */
function validCategory(name: string): boolean {
  return (
    name.trim() === name &&
    name !== "" &&
    !name.includes("\\") &&
    !name.startsWith("/") &&
    !name.endsWith("/") &&
    !name.includes("//") &&
    name.length <= 100
  );
}

async function knownTags(api: Api_): Promise<string[]> {
  return (await api.kv.get<string[]>(TAGS)) ?? [];
}

/** The tags there are: those torrents have, and those clients made or used. */
async function allTags(api: Api_, torrents: TorrentSummary[]): Promise<string[]> {
  return [...new Set([...(await knownTags(api)), ...torrents.flatMap((t) => t.tags)])].sort();
}

function splitTags(v: string | undefined): string[] {
  return [...new Set((v ?? "").split(",").map((t) => t.trim()).filter((t) => t !== ""))];
}

/** Tags to put on torrents, or to make: apitorrent's rules, checked before anything changes. */
function newTags(v: string | undefined): string[] {
  const tags = splitTags(v);
  for (const t of tags) {
    if ([...t].length > 100 || /\p{Cc}/u.test(t)) {
      throw new Refused("A tag can have up to 100 characters, and no control characters (such as line breaks)");
    }
  }
  if (tags.length > 100) throw new Refused("A torrent can have up to 100 tags");
  return tags;
}

async function addKnownTags(api: Api_, tags: string[]) {
  const known = await knownTags(api);
  const more = tags.filter((t) => !known.includes(t));
  if (more.length) await api.kv.set(TAGS, [...known, ...more].sort());
}

/** Put the tags this plugin kept before 1.2.0 on their torrents. */
async function adoptOldTags(api: Api_) {
  const torrents = new Set((await api.torrents.list()).map((t) => t.id));
  for (;;) {
    const keys = await api.kv.list(OLD_TORRENT_TAGS, { limit: 500 });
    let settled = 0;
    for (const key of keys) {
      const id = key.slice(OLD_TORRENT_TAGS.length);
      if (torrents.has(id)) {
        try {
          const tags = (await api.kv.get<string[]>(key)) ?? [];
          await api.torrents.editTags(id, { add: newTags(tags.join(",")) });
        } catch (e) {
          // They stay stored, for the next start.
          console.warn(`could not put the tags of torrent ${id} on it: ${e}`);
          continue;
        }
      }
      await api.kv.delete(key);
      settled++;
    }
    if (settled === 0) return;
  }
}

// --- Torrents in qBittorrent's shapes -------------------------------------------------

/** The torrents a `hashes` parameter names: `all`, or hashes separated by `|`. */
function select(torrents: TorrentSummary[], hashes: string | undefined): TorrentSummary[] {
  if (hashes === undefined || hashes === "") return [];
  if (hashes === "all") return torrents;
  const wanted = hashes.split("|").map((h) => h.trim()).filter(Boolean);
  return torrents.filter((t) => wanted.some((h) => hashMatches(t, h)));
}

async function detail(api: Api_, t: TorrentSummary): Promise<TorrentDetail | undefined> {
  try {
    return await api.torrents.get(t.id);
  } catch (e) {
    if (isApitorrentError(e) && e.code === "not_found") return undefined;
    throw e;
  }
}

function details(api: Api_, torrents: TorrentSummary[]): Promise<Detailed[]> {
  return Promise.all(torrents.map(async (t) => ({ t, d: await detail(api, t) })));
}

/** `torrents/info` filters (`filter=`), as qBittorrent defines them. */
const FILTERS: Record<string, (i: TorrentInfo) => boolean> = {
  all: () => true,
  downloading: (i) => /DL$|^downloading$/.test(i.state) && !i.state.startsWith("paused"),
  seeding: (i) => i.state === "uploading" || i.state === "stalledUP" || i.state === "forcedUP" || i.state === "queuedUP",
  completed: (i) => i.progress >= 1,
  paused: (i) => i.state.startsWith("paused") || i.state.startsWith("stopped"),
  stopped: (i) => i.state.startsWith("paused") || i.state.startsWith("stopped"),
  active: (i) => i.dlspeed > 0 || i.upspeed > 0,
  inactive: (i) => i.dlspeed === 0 && i.upspeed === 0,
  resumed: (i) => !i.state.startsWith("paused"),
  running: (i) => !i.state.startsWith("paused"),
  stalled: (i) => i.state === "stalledUP" || i.state === "stalledDL",
  stalled_uploading: (i) => i.state === "stalledUP",
  stalled_downloading: (i) => i.state === "stalledDL",
  checking: (i) => i.state.startsWith("checking"),
  moving: (i) => i.state === "moving",
  errored: (i) => i.state === "error" || i.state === "missingFiles",
};

async function info({ api, params }: Call): Promise<Response> {
  let torrents = await api.torrents.list();
  const places = queuePlaces(await api.app.info(), torrents);
  const hashes = params.get("hashes");
  if (hashes !== undefined && hashes !== "") torrents = select(torrents, hashes);
  const category = params.get("category");
  if (category !== undefined) torrents = torrents.filter((t) => (t.label ?? "") === category);
  const now = Date.now();
  let list = (await details(api, torrents)).map(({ t, d }) => torrentInfo(t, d, now, places.get(t.id)));
  const tag = params.get("tag");
  if (tag !== undefined) {
    list = list.filter((i) => (tag === "" ? i.tags === "" : i.tags.split(", ").includes(tag)));
  }
  const filter = FILTERS[params.get("filter") ?? "all"] ?? FILTERS.all!;
  list = list.filter(filter);
  const sort = params.get("sort") as keyof TorrentInfo | undefined;
  if (sort && list.length && sort in list[0]!) {
    list.sort((a, b) => {
      const x = a[sort];
      const y = b[sort];
      return x < y ? -1 : x > y ? 1 : 0;
    });
    if (bool(params.get("reverse"))) list.reverse();
  }
  const offset = Math.max(0, num(params.get("offset"), 0));
  const start = offset < 0 ? Math.max(0, list.length + offset) : offset;
  const limit = num(params.get("limit"), 0);
  list = list.slice(start, limit > 0 ? start + limit : undefined);
  return json(list);
}

/** The torrent a required `hash` names. */
async function named(api: Api_, params: Params): Promise<TorrentSummary> {
  need(params, "hash");
  const t = await one(api, params);
  if (!t) throw new Refused("Not Found", 404);
  return t;
}

async function one(api: Api_, params: Params): Promise<TorrentSummary | undefined> {
  const hash = params.get("hash");
  if (!hash) return undefined;
  return (await api.torrents.list()).find((t) => hashMatches(t, hash));
}

/** The torrent a read names, with its details. */
async function known({ api, params }: Call): Promise<{ t: TorrentSummary; d: TorrentDetail }> {
  const t = await one(api, params);
  const d = t && (await detail(api, t));
  if (!t || !d) throw new Refused("Not Found", 404);
  return { t, d };
}

async function properties(c: Call): Promise<Response> {
  const { t, d } = await known(c);
  return json(torrentProperties(t, d, Date.now()));
}

async function files(c: Call): Promise<Response> {
  const { d } = await known(c);
  let list = torrentFiles(d);
  const indexes = c.params.get("indexes");
  if (indexes) {
    const want = new Set(indexes.split("|").map(Number));
    list = list.filter((f) => want.has(f.index));
  }
  return json(list);
}

async function trackers(c: Call): Promise<Response> {
  const { t, d } = await known(c);
  return json(torrentTrackers(t, d));
}

/** Empty while the pieces aren't known: before the metadata, or during a check. */
async function pieces(c: Call): Promise<Response> {
  const { t } = await known(c);
  return json(pieceStates(await c.api.torrents.pieces(t.id)));
}

async function webSeeds(c: Call): Promise<Response> {
  const { d } = await known(c);
  return json(d.webSeeds.map((url) => ({ url })));
}

/** The `.torrent` file. */
async function exportFile(c: Call): Promise<Response> {
  const { t } = await known(c);
  const { data } = await c.api.torrents.exportFile(t.id);
  return new Response(data as Uint8Array<ArrayBuffer>, {
    headers: {
      "content-type": "application/x-bittorrent",
      "content-disposition": `attachment; filename="${qbHash(t)}.torrent"`,
    },
  });
}

/** An SSL torrent's certificate and DH parameters. The key never leaves the server. */
async function sslParameters({ api, params }: Call): Promise<Response> {
  const t = await named(api, params);
  const { certificate, dhParams } = await api.torrents.certificate(t.id);
  return json({ ssl_certificate: certificate ?? "", ssl_private_key: "", ssl_dh_params: dhParams ?? "" });
}

/** The certificate in a request, if it has one. */
function certificateIn(params: Params): CertificateInput | undefined {
  const given = (name: string) => (params.get(name)?.trim() ? params.get(name) : undefined);
  const certificate = given("ssl_certificate");
  if (certificate === undefined) return undefined;
  return { certificate, privateKey: given("ssl_private_key"), dhParams: given("ssl_dh_params") };
}

/** qBittorrent answers 400 when it can't read the certificate or its key. */
async function setSslParameters({ api, params }: Call): Promise<Response> {
  for (const name of ["ssl_certificate", "ssl_private_key", "ssl_dh_params"]) need(params, name);
  const t = await named(api, params);
  const certificate = certificateIn(params);
  if (!certificate) throw new Refused("The certificate is empty", 400);
  try {
    await api.torrents.setCertificate(t.id, certificate);
  } catch (e) {
    if (isApitorrentError(e) && /^(certificate|private_key)_/.test(e.code)) throw new Refused(e.message, 400);
    throw e;
  }
  return text("");
}

// --- Adding ---------------------------------------------------------------------------

const MAGNET = /^magnet:\?/i;
const BARE_HASH = /^([0-9a-f]{40}|[0-9a-f]{64})$/i;

async function add({ api, params }: Call): Promise<Response> {
  const settings = api.settings.get();
  const app = await api.app.info();
  const category = (params.get("category") ?? "").trim();
  const known = await categories(api);
  if (category !== "" && !validCategory(category)) return text("Incorrect category name", 400);
  // The folder: the client's, else the category's (qBittorrent's automatic mode).
  let savePath: string | null = null;
  const asked = params.get("savepath") ?? params.get("savePath");
  if (asked !== undefined && asked.trim() !== "") {
    savePath = relativeSavePath(asked, app.downloadDir);
    if (savePath === null) {
      console.warn(`refused an add: save path ${asked} is outside the download directory ${app.downloadDir}`);
      return text("Fails.");
    }
  } else if (settings.categorySavePaths && bool(params.get("autoTMM"), true) && known[category]) {
    savePath = known[category]!.savePath;
  }
  if (category !== "" && !known[category]) {
    // qBittorrent creates a category an add names.
    await api.kv.set(CATEGORIES, { ...known, [category]: { savePath: "" } });
  }
  const tags = newTags(params.get("tags"));
  const limits = shareLimits(params);
  let paused = bool(params.get("paused")) || bool(params.get("stopped"));
  const base = {
    label: category || undefined,
    tags,
    savePath: savePath || undefined,
    topFolder: topFolder(params.get("contentLayout"), params.get("root_folder")),
  };

  const sources: ({ magnet: string } | { torrent: Uint8Array } | { url: string })[] = [];
  for (const line of (params.all("urls").join("\n")).split(/\r?\n/)) {
    const u = line.trim();
    if (u === "") continue;
    if (MAGNET.test(u)) sources.push({ magnet: u });
    else if (BARE_HASH.test(u)) {
      sources.push({ magnet: u.length === 40 ? `magnet:?xt=urn:btih:${u}` : `magnet:?xt=urn:btmh:1220${u}` });
    } else sources.push({ url: u });
  }
  for (const f of params.files("torrents")) sources.push({ torrent: f.data });
  if (sources.length === 0) return text("Fails.");
  // A .torrent file has its metadata from the start, so stopping at it means not starting.
  const stop = params.get("stopCondition") ?? "";
  if (stop === "MetadataReceived" && sources.every((s) => "torrent" in s)) paused = true;
  else if (stop === "MetadataReceived") {
    throw new Refused("A link can't stop by itself when its metadata arrives. Add it paused, or add its .torrent file");
  } else if (stop === "FilesChecked") {
    throw new Refused("A new torrent can't stop by itself after its files are checked. Add it paused");
  } else if (stop !== "" && stop !== "None") throw new Refused(`Unknown stop condition "${stop}"`, 400);

  let added = 0;
  let invalid = 0;
  for (const s of sources) {
    let source: { magnet: string } | { torrent: Uint8Array };
    if ("url" in s) {
      const fetched = await download(s.url);
      if (!fetched) continue;
      source = fetched;
    } else source = s;
    try {
      const r = await addWith(api, { ...source, ...base, paused }, certificateIn(params));
      if (r.duplicate || !r.id) continue;
      added++;
      await afterAdd(api, r.id, params, tags, limits);
    } catch (e) {
      if (isApitorrentError(e) && (e.code === "invalid_torrent" || e.code === "invalid_request")) {
        invalid++;
        console.warn(`refused an add: ${e.message}`);
      } else throw e;
    }
  }
  if (added > 0) return ok();
  // qBittorrent answers 415 when every torrent file was unreadable.
  if (invalid > 0 && invalid === sources.length) return text("Torrent file is not valid.", 415);
  return text("Fails.");
}

/** Add a torrent with the certificate a client gave for it. As in qBittorrent, only an SSL torrent takes it. */
async function addWith(api: Api_, torrent: AddOptions, certificate: CertificateInput | undefined) {
  if (!certificate) return api.torrents.add(torrent);
  try {
    return await api.torrents.add({ ...torrent, certificate });
  } catch (e) {
    if (!isApitorrentError(e) || e.code !== "not_ssl_torrent") throw e;
    console.warn(`added a torrent without the certificate given for it: ${e.message}`);
    return api.torrents.add(torrent);
  }
}

/** Fetch a `.torrent` URL, or follow it to a magnet link (Prowlarr and Jackett redirect). */
async function download(url: string): Promise<{ torrent: Uint8Array } | { magnet: string } | null> {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    console.warn(`refused an add: ${url} is not a URL or magnet link`);
    return null;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
  try {
    const r = await fetch(url, { redirect: "manual" });
    const location = r.headers.get("location");
    if (r.status >= 300 && r.status < 400 && location && MAGNET.test(location)) {
      return { magnet: location };
    }
    if (r.status >= 300 && r.status < 400 && location) {
      return await download(new URL(location, url).href);
    }
    if (!r.ok) {
      console.warn(`could not fetch ${parsed.origin}${parsed.pathname}: HTTP ${r.status}`);
      return null;
    }
    return { torrent: await r.bytes() };
  } catch (e) {
    if (isNotCapable(e)) {
      console.warn(
        `could not fetch a .torrent from ${parsed.host}: add it to the plugin's "download hosts" setting`,
      );
    } else console.warn(`could not fetch ${parsed.origin}${parsed.pathname}: ${e}`);
    return null;
  }
}

/** Options of an add that apply once the torrent exists. */
async function afterAdd(api: Api_, id: string, params: Params, tags: string[], limits: ShareLimits) {
  await addKnownTags(api, tags);
  const name = torrentName(params.get("rename"));
  if (name !== "") {
    try {
      await api.torrents.setName(id, name);
    } catch (e) {
      const why = refusal(e);
      if (why === undefined) throw e;
      console.warn(`added a torrent under its own name, not the one asked for: ${why}`);
    }
  }
  if (!followsGlobal(limits)) await setShareLimitsFor(api, id, limits);
  const up = num(params.get("upLimit"), 0);
  const dl = num(params.get("dlLimit"), 0);
  if (up > 0 || dl > 0) {
    await api.torrents.setRateLimits(id, { download: Math.max(0, dl), upload: Math.max(0, up) });
  }
  const inOrder = bool(params.get("sequentialDownload"));
  const endsFirst = bool(params.get("firstLastPiecePrio"));
  if (inOrder || endsFirst) {
    if ((await api.torrents.get(id)).files.length === 0) {
      console.warn("added a magnet link without the download order asked for: it can be set once the metadata is there");
      return;
    }
    if (inOrder) await api.torrents.setSequential(id);
    if (endsFirst) await api.torrents.setFirstLast(id);
  }
}

interface ShareLimits {
  ratio: number;
  minutes: number;
  idle: number;
  /** What to do when one is reached; `undefined` for what the instance does. */
  action: SeedLimitAction | undefined;
}

const SHARE_LIMIT_ACTIONS: Record<string, SeedLimitAction> = {
  Stop: "pause",
  Remove: "remove",
  RemoveWithContent: "removeWithData",
};

/**
 * qBittorrent's share limits: `-2` follows the global limits, `-1` means none, otherwise
 * a ratio, minutes of seeding, or minutes of seeding without an upload.
 */
function shareLimits(params: Params): ShareLimits {
  if (params.get("shareLimitsMode") === "MatchAll") {
    throw new Refused("Seeding stops at the first limit reached. Waiting for all limits isn't supported");
  }
  const action = params.get("shareLimitAction") ?? "Default";
  if (action === "EnableSuperSeeding") {
    throw new Refused("Super seeding can't be turned on when a seeding limit is reached");
  }
  if (action !== "Default" && !SHARE_LIMIT_ACTIONS[action]) throw new Refused(`Unknown share limit action "${action}"`, 400);
  return {
    ratio: num(params.get("ratioLimit"), -2),
    minutes: num(params.get("seedingTimeLimit"), -2),
    idle: num(params.get("inactiveSeedingTimeLimit"), -2),
    action: SHARE_LIMIT_ACTIONS[action],
  };
}

function followsGlobal(l: ShareLimits): boolean {
  return l.ratio === -2 && l.minutes === -2 && l.idle === -2 && l.action === undefined;
}

async function setShareLimitsFor(api: Api_, id: string, l: ShareLimits) {
  if (followsGlobal(l)) {
    await api.torrents.setSeedLimits(id, null);
    return;
  }
  // A part that follows the global limits takes the instance's value.
  const global = (await api.app.info()).seedLimits;
  const ratio = l.ratio === -2 ? global.ratio : Math.max(0, l.ratio);
  const minutes = (limit: number, all: number) => (limit === -2 ? all : Math.max(0, Math.round(limit)));
  const seedMinutes = minutes(l.minutes, global.seedMinutes);
  const idleMinutes = minutes(l.idle, global.idleMinutes);
  await api.torrents.setSeedLimits(id, { ratio, seedMinutes, idleMinutes, action: l.action ?? global.action });
}

// --- Changing torrents ----------------------------------------------------------------

/**
 * Do `f` to each torrent `hashes` names. One that apitorrent refuses doesn't keep the others
 * from it, but the answer is then an error that says what was refused.
 */
async function each(
  api: Api_,
  params: Params,
  f: (t: TorrentSummary) => Promise<unknown>,
  hashes = need(params, "hashes"),
) {
  const refused: string[] = [];
  for (const t of select(await api.torrents.list(), hashes)) {
    try {
      await f(t);
    } catch (e) {
      const why = refusal(e);
      if (why === undefined) throw e;
      refused.push(`${t.name}: ${why}`);
    }
  }
  if (refused.length) throw new Refused(refused.join("\n"));
  return ok();
}

const pause: Handler = ({ api, params }) => each(api, params, (t) => api.torrents.pause(t.id));

/** Resuming also ends a force start, as it does in qBittorrent. */
async function resumeOne(api: Api_, t: TorrentSummary) {
  if (t.forced) await api.torrents.forceStart(t.id, false);
  await api.torrents.resume(t.id);
}

const resume: Handler = ({ api, params }) => each(api, params, (t) => resumeOne(api, t));

/** Recheck. A magnet link without its metadata has nothing to check, so it is skipped. */
const recheck: Handler = ({ api, params }) =>
  each(api, params, async (t) => {
    if (t.piecesTotal > 0) await api.torrents.recheck(t.id);
  });

/** States a torrent leaves by starting, and it announces when it starts. */
const ANNOUNCES_SOON = new Set(["metadata", "queued", "checking", "moving"]);

async function reannounce({ api, params }: Call): Promise<Response> {
  let fine = 0;
  const refused: string[] = [];
  for (const t of select(await api.torrents.list(), need(params, "hashes"))) {
    try {
      await api.torrents.announce(t.id);
      fine++;
    } catch (e) {
      const why = refusal(e);
      if (why === undefined) throw e;
      if (ANNOUNCES_SOON.has(t.state)) fine++;
      else refused.push(`${t.name}: ${why}`);
    }
  }
  // "All" includes paused torrents, which is no reason to call it failed.
  if (refused.length && fine === 0) throw new Refused(refused.join("\n"));
  return ok();
}

// --- Where files are, and names -------------------------------------------------------

/** Move torrents. apitorrent checks that each can go there, then moves it in the background. */
async function moveTo({ api, params }: Call, hashes: string, location: string): Promise<Response> {
  if (location.trim() === "") throw new Refused("Save path cannot be empty", 400);
  const { downloadDir } = await api.app.info();
  const rel = relativeSavePath(location, downloadDir);
  if (rel === null) {
    throw new Refused(`Save path must be inside apitorrent's download directory (${downloadDir})`);
  }
  return await each(api, params, (t) => api.torrents.move(t.id, rel), hashes);
}

/** A torrent's name as qBittorrent takes it: one line, without spaces around it. */
function torrentName(v: string | undefined): string {
  return (v ?? "").trim().replace(/\r?\n|\r/g, " ");
}

async function rename({ api, params }: Call): Promise<Response> {
  const name = torrentName(need(params, "name"));
  if (name === "") throw new Refused("Incorrect torrent name");
  const t = await named(api, params);
  await api.torrents.setName(t.id, name);
  return ok();
}

/** Rename a file or a folder of a torrent: whole paths, as `torrents/files` lists them. */
async function renamePath({ api, params }: Call, what: "file" | "folder"): Promise<Response> {
  const from = cleanPath(need(params, "oldPath"));
  const to = cleanPath(need(params, "newPath"));
  const t = await named(api, params);
  if (from === "") throw new Refused("The old path is empty");
  if (to === "") throw new Refused("The new path is empty");
  if (isAbsolute(to)) throw new Refused(`Absolute path isn't allowed: '${to}'`);
  const { files } = await api.torrents.get(t.id);
  const there = what === "file"
    ? files.some((f) => f.path === from)
    : files.some((f) => f.path.startsWith(`${from}/`));
  if (!there) throw new Refused(`No such ${what}: '${from}'`);
  await api.torrents.rename(t.id, from, to);
  return ok();
}

async function remove({ api, params }: Call): Promise<Response> {
  const deleteFiles = bool(params.get("deleteFiles"));
  return await each(api, params, (t) => api.torrents.remove(t.id, { deleteFiles }));
}

async function setCategory({ api, params }: Call): Promise<Response> {
  const category = (params.get("category") ?? "").trim();
  if (category !== "") {
    const torrents = await api.torrents.list();
    if (!(category in (await allCategories(api, torrents)))) return text("Incorrect category name", 409);
  }
  return await each(api, params, (t) => api.torrents.setLabel(t.id, category || null));
}

async function categoryList({ api }: Call): Promise<Response> {
  return json(await allCategories(api, await api.torrents.list()));
}

/** There is one folder for unfinished files, or none: refuse what asks for anything else. */
function checkDownloadPath(params: Params, unfinished: string) {
  const own = params.get("downloadPathEnabled") ?? "";
  if (bool(own)) throw new Refused("A category can't have its own folder for unfinished files");
  if (own !== "" && unfinished !== "") {
    throw new Refused("The folder for unfinished files is used for every category, and can't be turned off for one");
  }
}

async function saveCategory(c: Call, creating: boolean): Promise<Response> {
  const { api, params } = c;
  const name = (params.get("category") ?? "").trim();
  if (!validCategory(name)) return text("Invalid category name", 400);
  const asked = params.get("savePath") ?? params.get("savepath") ?? "";
  const app = await api.app.info();
  checkDownloadPath(params, app.unfinished.folder);
  const rel = relativeSavePath(asked, app.downloadDir);
  if (rel === null) {
    return text(`Save path must be inside apitorrent's download directory (${app.downloadDir})`, 400);
  }
  const stored = await categories(api);
  const inUse = (await api.torrents.list()).some((t) => t.label === name);
  const exists = name in stored || inUse;
  if (creating && exists) return text("Category already exists", 409);
  if (!creating && !exists) return text("Category does not exist", 409);
  await api.kv.set(CATEGORIES, { ...stored, [name]: { savePath: rel } });
  return ok();
}

async function removeCategories({ api, params }: Call): Promise<Response> {
  const names = (params.get("categories") ?? "").split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  const stored = await categories(api);
  for (const n of names) delete stored[n];
  await api.kv.set(CATEGORIES, stored);
  for (const t of await api.torrents.list()) {
    if (t.label && names.includes(t.label)) await api.torrents.setLabel(t.id, null);
  }
  return ok();
}

async function tagList({ api }: Call): Promise<Response> {
  return json(await allTags(api, await api.torrents.list()));
}

async function createTags({ api, params }: Call): Promise<Response> {
  await addKnownTags(api, newTags(need(params, "tags")));
  return ok();
}

async function deleteTags({ api, params }: Call): Promise<Response> {
  const gone = splitTags(need(params, "tags"));
  await api.kv.set(TAGS, (await knownTags(api)).filter((t) => !gone.includes(t)));
  for (const t of await api.torrents.list()) {
    if (t.tags.some((x) => gone.includes(x))) await api.torrents.editTags(t.id, { remove: gone });
  }
  return ok();
}

async function addTags({ api, params }: Call): Promise<Response> {
  const hashes = need(params, "hashes");
  const add = newTags(need(params, "tags"));
  await addKnownTags(api, add);
  if (add.length === 0) return ok();
  return await each(api, params, (t) => api.torrents.editTags(t.id, { add }), hashes);
}

/** Without `tags`, every tag comes off. */
async function removeTags({ api, params }: Call): Promise<Response> {
  const remove = splitTags(params.get("tags"));
  return await each(api, params, (t) => api.torrents.editTags(t.id, remove.length ? { remove } : { set: [] }));
}

async function setTags({ api, params }: Call): Promise<Response> {
  const hashes = need(params, "hashes");
  const set = newTags(need(params, "tags"));
  await addKnownTags(api, set);
  return await each(api, params, (t) => api.torrents.editTags(t.id, { set }), hashes);
}

async function setShareLimits({ api, params }: Call): Promise<Response> {
  const limits = shareLimits(params);
  return await each(api, params, (t) => setShareLimitsFor(api, t.id, limits));
}

async function queue(c: Call, to: "top" | "bottom" | "up" | "down"): Promise<Response> {
  // Like qBittorrent: without queueing there is nothing to order.
  if (!queueing(await c.api.app.info())) {
    return text("Torrent queueing must be enabled", 409);
  }
  return await each(c.api, c.params, (t) => c.api.torrents.queue(t.id, to));
}

async function setLimit({ api, params }: Call, which: "download" | "upload"): Promise<Response> {
  const limit = Math.max(0, num(params.get("limit"), 0));
  return await each(api, params, async (t) => {
    const d = await api.torrents.get(t.id);
    const next = { download: d.limits.downloadRate, upload: d.limits.uploadRate };
    next[which] = limit;
    await api.torrents.setRateLimits(t.id, next);
  });
}

/** Both start a paused torrent: past the queue, or in its turn. */
async function setForceStart({ api, params }: Call): Promise<Response> {
  const force = bool(need(params, "value"));
  return await each(api, params, (t) => (force ? api.torrents.forceStart(t.id, true) : resumeOne(api, t)));
}

// --- Files, download order, and trackers ----------------------------------------------

/** A torrent's details, refused while a magnet link still waits for its metadata. */
async function withMetadata(api: Api_, t: TorrentSummary): Promise<TorrentDetail> {
  const d = await api.torrents.get(t.id);
  if (d.files.length === 0) throw new Refused("its metadata isn't here yet");
  return d;
}

async function setFilePriority({ api, params }: Call): Promise<Response> {
  const ids = need(params, "id").split("|").map((s) => s.trim());
  if (!ids.every((s) => /^\d+$/.test(s))) throw new Refused("File IDs must be integers", 400);
  const priority = fromFilePriority(Number(need(params, "priority")));
  if (priority === undefined) throw new Refused("Priority is not valid", 400);
  const t = await named(api, params);
  const there = new Set((await withMetadata(api, t)).files.map((f) => f.index));
  const files = ids.map((s) => ({ index: Number(s), priority }));
  const missing = files.find((f) => !there.has(f.index));
  if (missing) throw new Refused(`File ID is not valid: ${missing.index}`);
  await api.torrents.setFilePriorities(t.id, files);
  return ok();
}

/** A handler that sets an option of each torrent, given what it is now. */
function option(set: (c: Call, id: string, d: TorrentDetail) => Promise<void>): Handler {
  return (c) => each(c.api, c.params, async (t) => await set(c, t.id, await withMetadata(c.api, t)));
}

const toggleSequential = option(({ api }, id, d) => api.torrents.setSequential(id, !sequential(d)));
const toggleFirstLast = option(({ api }, id, d) => api.torrents.setFirstLast(id, !d.firstLast));
const setSuperSeeding: Handler = (c) => {
  const on = bool(need(c.params, "value"));
  return option(({ api }, id) => api.torrents.setSuperSeed(id, on))(c);
};

/** New trackers, one a line; an empty line starts the next tier. Those it has are skipped. */
async function addTrackers({ api, params }: Call): Promise<Response> {
  const lines = need(params, "urls").split("\n").map((l) => l.trim());
  const t = await named(api, params);
  const tiers = (await api.torrents.get(t.id)).trackers.map((tier) => [...tier]);
  const has = new Set(tiers.flat());
  const before = has.size;
  let tier = 0;
  for (const url of lines) {
    if (url === "") tier++;
    else if (!has.has(url)) {
      has.add(url);
      while (tiers.length <= tier) tiers.push([]);
      tiers[tier]!.push(url);
    }
  }
  if (has.size > before) await api.torrents.setTrackers(t.id, tiers);
  return ok();
}

async function editTracker({ api, params }: Call): Promise<Response> {
  const from = need(params, "origUrl").trim();
  const to = need(params, "newUrl").trim();
  if (!URL.canParse(to)) throw new Refused("New tracker URL is invalid", 400);
  const t = await named(api, params);
  const { trackers } = await api.torrents.get(t.id);
  if (!trackers.flat().includes(from)) throw new Refused("Tracker not found");
  if (from === to) return ok();
  if (trackers.flat().includes(to)) throw new Refused("New tracker URL already exists");
  await api.torrents.setTrackers(t.id, trackers.map((tier) => tier.map((u) => (u === from ? to : u))));
  return ok();
}

async function removeTrackers({ api, params }: Call): Promise<Response> {
  const gone = need(params, "urls").split("|").map((u) => u.trim());
  const t = await named(api, params);
  const { trackers } = await api.torrents.get(t.id);
  if (!trackers.flat().some((u) => gone.includes(u))) throw new Refused("No trackers were removed");
  await api.torrents.setTrackers(t.id, trackers.map((tier) => tier.filter((u) => !gone.includes(u))));
  return ok();
}

/**
 * Add peers: `ip:port`, separated by `|`. Answers how many each torrent took. One that is banned
 * or on the blocklist counts as failed, and so do all of them for a private torrent.
 */
async function addPeers({ api, params }: Call): Promise<Response> {
  const hashes = need(params, "hashes");
  const peers = need(params, "peers").split("|").map((p) => p.trim());
  const good = peers.filter(isPeer);
  if (good.length === 0) throw new Refused("No valid peers were specified", 400);
  const out: Record<string, { added: number; failed: number }> = {};
  for (const t of select(await api.torrents.list(), hashes)) {
    let added = 0;
    // One by one, so that one apitorrent refuses doesn't stop the others.
    for (const p of good) {
      try {
        const [peer] = (await api.torrents.addPeers(t.id, [p])).peers;
        if (peer && peer.outcome !== "banned" && peer.outcome !== "blocklisted") added++;
      } catch (e) {
        if (refusal(e) === undefined) throw e;
      }
    }
    out[qbHash(t)] = { added, failed: peers.length - added };
  }
  return json(out);
}

// --- App, transfer, sync --------------------------------------------------------------

async function transferInfo(api: Api_) {
  const torrents = await api.torrents.list();
  const limits = rateLimits(await api.app.info());
  const stats = await api.app.stats();
  return {
    connection_status: "connected",
    dht_nodes: stats.dhtNodes ?? 0,
    dl_info_data: stats.sessionDownloaded,
    dl_info_speed: torrents.reduce((n, t) => n + t.downloadRate, 0),
    dl_rate_limit: limits.download,
    up_info_data: stats.sessionUploaded,
    up_info_speed: torrents.reduce((n, t) => n + t.uploadRate, 0),
    up_rate_limit: limits.upload,
  };
}

/** What changes the whole server takes a server admin. */
function adminOnly(caller: PluginCaller, what: string) {
  if (caller.role !== "admin") throw new Refused(`Only a server admin can ${what}`, 403);
}

async function setAltSpeeds({ api, caller }: Call, on: boolean): Promise<Response> {
  adminOnly(caller, "turn the alternative speed limits on or off");
  await api.app.setAltSpeeds(on);
  return ok();
}

async function setSpeedLimitsMode(c: Call): Promise<Response> {
  const mode = need(c.params, "mode").trim();
  if (!/^[+-]?\d+$/.test(mode)) throw new Refused("'mode': invalid argument", 400);
  return await setAltSpeeds(c, Number(mode) !== 0);
}

/** The server's limit in force, the usual or the alternative one: bytes a second, 0 for none. */
async function setServerLimit({ api, caller, params }: Call, which: "download" | "upload"): Promise<Response> {
  adminOnly(caller, "change the server's speed limits");
  const limit = need(params, "limit").trim();
  if (!/^-?\d+$/.test(limit)) throw new Refused("'limit': invalid argument", 400);
  await api.app.setSpeedLimits({ [which]: Math.max(0, Number(limit)) });
  return ok();
}

/** Ban peers' addresses: `ip:port`, separated by `|`. */
async function banPeers({ api, caller, params }: Call): Promise<Response> {
  adminOnly(caller, "ban peers");
  const refused: string[] = [];
  for (const p of need(params, "peers").split("|")) {
    try {
      const address = splitAddress(p);
      if (!address) throw new Refused("not an address with a port");
      await api.app.banPeer(address.ip);
    } catch (e) {
      const why = refusal(e);
      if (why === undefined) throw e;
      refused.push(`${p}: ${why}`);
    }
  }
  if (refused.length) throw new Refused(refused.join("\n"), 400);
  return ok();
}

const nextRid = (params: Params) => Math.max(0, Math.floor(num(params.get("rid"), 0))) + 1;

/** `sync/torrentPeers`, always as a full update too. */
async function peers(c: Call): Promise<Response> {
  const { t, d } = await known(c);
  return json(torrentPeers(t, d, nextRid(c.params)));
}

/** `sync/maindata`, always as a full update: correct for every client, if not minimal. */
async function maindata({ api, params }: Call): Promise<Response> {
  const torrents = await api.torrents.list();
  const list = await details(api, torrents);
  const app = await api.app.info();
  const places = queuePlaces(app, torrents);
  const now = Date.now();
  return json({
    categories: await allCategories(api, torrents),
    full_update: true,
    rid: nextRid(params),
    server_state: {
      ...(await transferInfo(api)),
      ...serverStats(await api.app.stats()),
      queueing: queueing(app),
      use_subcategories: false,
      use_alt_speed_limits: app.speeds.alt.on,
      refresh_interval: 1500,
    },
    tags: await allTags(api, torrents),
    torrents: Object.fromEntries(list.map(({ t, d }) => [qbHash(t), torrentInfo(t, d, now, places.get(t.id))])),
    trackers: trackerTorrents(list),
  });
}

// --- Routing --------------------------------------------------------------------------

/** Endpoints that only read; everything else changes something and needs `mayWrite`. */
const READS: Record<string, Handler> = {
  "app/version": async () => text(QB_VERSION),
  "app/webapiVersion": async () => text(WEBAPI_VERSION),
  "app/buildInfo": async ({ api }) => {
    const app = await api.app.info();
    return json({
      apitorrent: app.version,
      bitness: 64,
      boost: "1.86.0",
      libtorrent: "2.0.10.0",
      openssl: "3.4.0",
      qt: "6.7.3",
      zlib: "1.3.1",
    });
  },
  "app/preferences": async ({ api }) => json(preferences(await api.app.info())),
  "app/defaultSavePath": async ({ api }) => text((await api.app.info()).downloadDir),
  "transfer/info": async ({ api }) => json(await transferInfo(api)),
  "transfer/speedLimitsMode": async ({ api }) => text((await api.app.info()).speeds.alt.on ? "1" : "0"),
  "transfer/downloadLimit": async ({ api }) => text(String(rateLimits(await api.app.info()).download)),
  "transfer/uploadLimit": async ({ api }) => text(String(rateLimits(await api.app.info()).upload)),
  "sync/maindata": maindata,
  "sync/torrentPeers": peers,
  "torrents/info": info,
  "torrents/properties": properties,
  "torrents/files": files,
  "torrents/trackers": trackers,
  "torrents/pieceStates": pieces,
  "torrents/webseeds": webSeeds,
  "torrents/export": exportFile,
  "torrents/SSLParameters": sslParameters,
  "torrents/categories": categoryList,
  "torrents/tags": tagList,
};

const WRITES: Record<string, Handler> = {
  "torrents/add": add,
  "torrents/pause": pause,
  "torrents/stop": pause,
  "torrents/resume": resume,
  "torrents/start": resume,
  "torrents/delete": remove,
  "torrents/setCategory": setCategory,
  "torrents/createCategory": (c) => saveCategory(c, true),
  "torrents/editCategory": (c) => saveCategory(c, false),
  "torrents/removeCategories": removeCategories,
  "torrents/createTags": createTags,
  "torrents/deleteTags": deleteTags,
  "torrents/addTags": addTags,
  "torrents/removeTags": removeTags,
  "torrents/setTags": setTags,
  "torrents/setShareLimits": setShareLimits,
  "torrents/topPrio": (c) => queue(c, "top"),
  "torrents/bottomPrio": (c) => queue(c, "bottom"),
  "torrents/increasePrio": (c) => queue(c, "up"),
  "torrents/decreasePrio": (c) => queue(c, "down"),
  "torrents/setDownloadLimit": (c) => setLimit(c, "download"),
  "torrents/setUploadLimit": (c) => setLimit(c, "upload"),
  "torrents/setForceStart": setForceStart,
  "torrents/recheck": recheck,
  "torrents/reannounce": reannounce,
  "torrents/setLocation": (c) => moveTo(c, need(c.params, "hashes"), need(c.params, "location")),
  "torrents/setSavePath": (c) => moveTo(c, need(c.params, "id"), need(c.params, "path")),
  "torrents/rename": rename,
  "torrents/renameFile": (c) => renamePath(c, "file"),
  "torrents/renameFolder": (c) => renamePath(c, "folder"),
  "torrents/filePrio": setFilePriority,
  "torrents/toggleSequentialDownload": toggleSequential,
  "torrents/toggleFirstLastPiecePrio": toggleFirstLast,
  "torrents/setSuperSeeding": setSuperSeeding,
  "torrents/addTrackers": addTrackers,
  "torrents/editTracker": editTracker,
  "torrents/removeTrackers": removeTrackers,
  "torrents/addPeers": addPeers,
  "torrents/setSSLParameters": setSslParameters,
  "transfer/setDownloadLimit": (c) => setServerLimit(c, "download"),
  "transfer/setUploadLimit": (c) => setServerLimit(c, "upload"),
  "transfer/banPeers": banPeers,
  "transfer/toggleSpeedLimitsMode": async (c) => setAltSpeeds(c, !(await c.api.app.info()).speeds.alt.on),
  "transfer/setSpeedLimitsMode": setSpeedLimitsMode,
};

/** Who a request is: apitorrent's own sign-in, or our session cookie. */
async function who(api: Api_, request: Request, caller: PluginCaller | null): Promise<PluginCaller | null> {
  if (caller) return caller;
  const sid = cookie(request, "SID");
  return sid ? await api.auth.session(sid) : null;
}

/** The session cookie, as qBittorrent sets it. */
function sessionCookie(value: string): string {
  return `SID=${value}; HttpOnly; SameSite=Strict; Path=/`;
}

/** A marker cookie for clients that signed in to apitorrent itself and insist on one. */
const SIGNED_IN = "apitorrent";

async function login(api: Api_, params: Params, caller: PluginCaller | null): Promise<Response> {
  const password = params.get("password") ?? "";
  const session = password ? await api.auth.login(password).catch(() => null) : null;
  if (session) {
    return new Response("Ok.", {
      headers: { "content-type": "text/plain; charset=UTF-8", "set-cookie": sessionCookie(session.session) },
    });
  }
  if (caller) {
    return new Response("Ok.", {
      headers: { "content-type": "text/plain; charset=UTF-8", "set-cookie": sessionCookie(SIGNED_IN) },
    });
  }
  console.info("a client failed to sign in: the password is not a live apitorrent API token");
  return text("Fails.");
}

export async function handle(api: Api_, request: Request, caller: PluginCaller | null, path: string) {
  const endpoint = path.replace(/^\/api\/v2\//, "");
  if (endpoint === "auth/login") {
    if (request.method !== "POST") return text("Method Not Allowed", 405);
    return await login(api, await readParams(request), caller);
  }
  const user = await who(api, request, caller);
  if (endpoint === "auth/logout") {
    const sid = cookie(request, "SID");
    if (sid && sid !== SIGNED_IN) await api.auth.logout(sid);
    return new Response(null, {
      status: 200,
      headers: { "set-cookie": "SID=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0" },
    });
  }
  const read = READS[endpoint];
  const write = WRITES[endpoint];
  if (!read && !write) return notFound();
  // Unauthenticated requests get 403, which tells qBittorrent clients to sign in again.
  if (!user) return forbidden();
  if (write) {
    if (request.method !== "POST") return text("Method Not Allowed", 405);
    if (!user.mayWrite) {
      console.warn(`refused ${endpoint} for ${user.userName}: the token may only read`);
      return forbidden();
    }
  }
  const params = await readParams(request);
  try {
    return await (read ?? write)!({ api, request, params, caller: user });
  } catch (e) {
    if (e instanceof Refused) {
      console.info(`refused ${endpoint}: ${e.message}`);
      return text(e.message, e.status);
    }
    const why = refusal(e);
    if (why === undefined) throw e;
    console.info(`refused ${endpoint}: ${why}`);
    return text(why, isApitorrentError(e) && e.code === "not_found" ? 404 : 409);
  }
}

export default definePlugin<Settings>({
  start(api) {
    const ready = adoptOldTags(api).catch((e) => console.error(`could not move the tags kept here: ${e}`));
    const serve = async (request: Request, ctx: { caller: PluginCaller | null; path: string }) => {
      await ready;
      return await handle(api, request, ctx.caller, ctx.path);
    };
    api.http.route("GET", "/api/v2/*", serve);
    api.http.route("POST", "/api/v2/*", serve);
    api.roles.provide("api-compat", {});
  },
});
