/**
 * `@apitorrent/plugin-sdk`: write apitorrent plugins in TypeScript.
 *
 * A plugin is one ES module whose default export is `definePlugin({ start(api) { … } })`.
 * apitorrent runs it in its own V8 isolate with a small set of web globals (`fetch`, `URL`,
 * timers, `crypto`, …; see `globals.d.ts`) and the `api` object below. Everything the
 * plugin does beyond computing is checked against the capabilities its manifest declares
 * and an admin approved; an undeclared call throws an error named `NotCapable`.
 *
 * Build with `apitorrent-plugin-build` (a single-file ESM bundle plus the manifest) and
 * test with `createTestHost` from `@apitorrent/plugin-sdk/testing`. For feeds and the like,
 * `@apitorrent/plugin-sdk/xml` reads XML.
 */

import type { AddOutcome } from "./generated/AddOutcome";
import type { AppEvent } from "./generated/AppEvent";
import type { AppInfo } from "./generated/AppInfo";
import type { AppStats } from "./generated/AppStats";
import type { DownloadSummary } from "./generated/DownloadSummary";
import type { PackQuery } from "./generated/PackQuery";
import type { AddPeersReport } from "./generated/AddPeersReport";
import type { TorrentUpdate } from "./generated/TorrentUpdate";
import type { UpdateFetch } from "./generated/UpdateFetch";
import type { PluginBlocklist } from "./generated/PluginBlocklist";
import type { PluginCaller } from "./generated/PluginCaller";
import type { SearchHit } from "./generated/SearchHit";
import type { SearchQuery } from "./generated/SearchQuery";
import type { SubmitCandidatesOutcome } from "./generated/SubmitCandidatesOutcome";
import type { SeedLimitAction } from "./generated/SeedLimitAction";
import type { SslStatus } from "./generated/SslStatus";
import type { StoredCertificate } from "./generated/StoredCertificate";
import type { TopFolder } from "./generated/TopFolder";
import type { TorrentDetail } from "./generated/TorrentDetail";
import type { TorrentSummary } from "./generated/TorrentSummary";
import type { UnregisteredQuery } from "./generated/UnregisteredQuery";
import type { StoredText, Text } from "./text";

export { rawText, Text, text, TextError, textOf, type StoredText, type TextValue } from "./text";

export type { AddOutcome } from "./generated/AddOutcome";
export type { AddPeerOutcome } from "./generated/AddPeerOutcome";
export type { AddPeersReport } from "./generated/AddPeersReport";
export type { AppEvent } from "./generated/AppEvent";
export type { DownloadSummary } from "./generated/DownloadSummary";
export type { AppInfo } from "./generated/AppInfo";
export type { AppStats } from "./generated/AppStats";
export type { PackFile } from "./generated/PackFile";
export type { PackQuery } from "./generated/PackQuery";
export type { TorrentUpdate } from "./generated/TorrentUpdate";
export type { UpdateFetch } from "./generated/UpdateFetch";
export type { PeerInfo } from "./generated/PeerInfo";
export type { PluginBlocklist } from "./generated/PluginBlocklist";
export type { PluginCaller } from "./generated/PluginCaller";
export type { PluginCapabilities } from "./generated/PluginCapabilities";
export type { PluginManifest } from "./generated/PluginManifest";
export type { SubmitCandidatesOutcome } from "./generated/SubmitCandidatesOutcome";
export type { PluginRouteAuth } from "./generated/PluginRouteAuth";
export type { QueueSettings } from "./generated/QueueSettings";
export type { SearchHit } from "./generated/SearchHit";
export type { SearchQuery } from "./generated/SearchQuery";
export type { SeedLimitAction } from "./generated/SeedLimitAction";
export type { SeedLimits } from "./generated/SeedLimits";
export type { CertificateProblem } from "./generated/CertificateProblem";
export type { SslStatus } from "./generated/SslStatus";
export type { StoredCertificate } from "./generated/StoredCertificate";
export type { TopFolder } from "./generated/TopFolder";
export type { TorrentDetail } from "./generated/TorrentDetail";
export type { TorrentFile } from "./generated/TorrentFile";
export type { TorrentState } from "./generated/TorrentState";
export type { TorrentSummary } from "./generated/TorrentSummary";
export type { TrackerInfo } from "./generated/TrackerInfo";
export type { UnregisteredQuery } from "./generated/UnregisteredQuery";

/** What to add. Give `magnet` or `torrent`. Needs `torrents:add`. */
export interface AddOptions {
  /** A magnet link. */
  magnet?: string;
  /** The bytes of a `.torrent` file. */
  torrent?: Uint8Array | ArrayBuffer;
  /** A folder relative to the download directory; never an absolute path or `..`. */
  savePath?: string;
  label?: string;
  /** Any number of tags, next to the one label. */
  tags?: string[];
  paused?: boolean;
  /** One per file (0 skips it). */
  filePriorities?: number[];
  /** The folder its files share. By default, as the server's settings say. */
  topFolder?: TopFolder;
  /** For an SSL torrent's `.torrent` file: the certificate its peers see. */
  certificate?: CertificateInput;
}

/** The certificate a publisher gave the user for an SSL torrent. Everything is PEM. */
export interface CertificateInput {
  /** The certificate, and after it the ones between it and the publisher's, if any. */
  certificate: string;
  /** Its private key. The server never gives it back; without one, it keeps the one it has. */
  privateKey?: string;
  /** Not needed: kept for clients that ask for them back. */
  dhParams?: string;
}

/** A change to a torrent's tags: `set` replaces them all, then `remove` and `add` apply. */
export interface TagEdit {
  set?: string[];
  add?: string[];
  remove?: string[];
}

/** A torrent's own seed limits. 0 means no limit of that kind. */
export interface SeedLimitsInput {
  ratio?: number;
  seedMinutes?: number;
  /** Minutes of seeding on end without uploading anything. */
  idleMinutes?: number;
  /** What happens when they are reached; `pause` by default. */
  action?: SeedLimitAction;
}

export type QueueMove = "top" | "up" | "down" | "bottom";

export interface Torrents {
  /** Needs `torrents:read`. */
  list(): Promise<TorrentSummary[]>;
  /** Needs `torrents:read`. Throws an `ApitorrentError` with code `not_found`. */
  get(id: string): Promise<TorrentDetail>;
  /**
   * Where each of its pieces stands, in order: 0 missing, 1 downloading, 2 here, 3 not wanted
   * (only skipped files need it). `null` while that isn't known: its files are being checked,
   * or it waits for its metadata. Needs `torrents:read`.
   */
  pieces(id: string): Promise<Uint8Array | null>;
  /** Its name, and its `.torrent` file with the trackers it has now. Needs `torrents:read`. */
  exportFile(id: string): Promise<{ name: string; data: Uint8Array }>;
  /** Needs `torrents:add`. A torrent that already exists comes back as a duplicate. */
  add(options: AddOptions): Promise<AddOutcome>;
  /** Needs `torrents:control`. */
  pause(id: string): Promise<void>;
  resume(id: string): Promise<void>;
  setLabel(id: string, label: string | null): Promise<void>;
  /** Change its tags. Tags the edit doesn't name stay, unless it has `set`. */
  editTags(id: string, edit: TagEdit): Promise<void>;
  /** The torrent's own seed limits; `null` follows its group's or the instance's. */
  setSeedLimits(id: string, limits: SeedLimitsInput | null): Promise<void>;
  /** The torrent's own rate limits in bytes per second (0: none of its own). */
  setRateLimits(id: string, limits: { download?: number; upload?: number }): Promise<void>;
  queue(id: string, to: QueueMove): Promise<void>;
  /** Verify its pieces on disk again. */
  recheck(id: string): Promise<void>;
  /**
   * Announce to its trackers now; one that asked for more time hears as soon as it allows.
   * Throws an `ApitorrentError` when the torrent isn't running or has no trackers.
   */
  announce(id: string): Promise<void>;
  /** Run it whatever the queue says, starting it if it is paused; `false` ends that. */
  forceStart(id: string, on?: boolean): Promise<void>;
  /** The name it is shown under; `null` goes back to its own. Its files keep theirs. */
  setName(id: string, name: string | null): Promise<void>;
  /**
   * Move its files to a folder relative to the download directory (`""`: that directory
   * itself). Needs `torrents:files`. Throws when it can't be done; otherwise the files move
   * in the background, and the torrent's state is `moving` until they are there.
   */
  move(id: string, savePath: string): Promise<void>;
  /**
   * Rename one of its files or folders. Needs `torrents:files`. Both are whole paths as
   * `get()` lists them, with `/`, so a file can also go to another folder of the torrent.
   */
  rename(id: string, from: string, to: string): Promise<void>;
  /** Files' priorities, 0 (skip) to 7; files that aren't named keep theirs. */
  setFilePriorities(id: string, files: { index: number; priority: number }[]): Promise<void>;
  /** Download every file front to back, or stop doing so. */
  setSequential(id: string, on?: boolean): Promise<void>;
  /** Fetch each file's first and last piece first, or stop doing so. */
  setFirstLast(id: string, on?: boolean): Promise<void>;
  /** Super-seed it (BEP 16), or stop doing so. */
  setSuperSeed(id: string, on?: boolean): Promise<void>;
  /** Replace its trackers: announce URLs, by tier. Needs `torrents:trackers`. */
  setTrackers(id: string, tiers: string[][]): Promise<void>;
  /**
   * Try peers, each `203.0.113.5:6881` or `[2001:db8::1]:6881`. Needs `torrents:trackers`. It
   * says what became of each (one that is being tried is `connecting`), and fails for a private
   * torrent, or when an address isn't one.
   */
  addPeers(id: string, peers: string[]): Promise<AddPeersReport>;
  /** The certificate an SSL torrent shows its peers, without its private key. Needs `torrents:read`. */
  certificate(id: string): Promise<StoredCertificate>;
  /**
   * Give an SSL torrent its certificate, or take it away (`null`). Needs `torrents:control`. It
   * says whether the torrent can connect with it, and fails when it can't be read, when the key
   * isn't its own, and for an ordinary torrent (`not_ssl_torrent`).
   */
  setCertificate(id: string, certificate: CertificateInput | null): Promise<SslStatus>;
  /**
   * Needs `torrents:remove`. With `deleteFiles`, its files go to the trash or are deleted for
   * good, as the server's settings say. It fails, and the torrent stays, if they can't go to
   * the trash. Files that another torrent uses stay.
   */
  remove(id: string, options?: { deleteFiles?: boolean }): Promise<void>;
}

/** A Usenet post to download. Needs `downloads:add`. */
export interface AddDownloadOptions {
  /** The bytes of an NZB file. */
  nzb: Uint8Array | ArrayBuffer;
  /** The folder it gets. By default, as the NZB file says. */
  name?: string;
  /** A folder relative to the download directory; never an absolute path or `..`. */
  savePath?: string;
  label?: string;
  tags?: string[];
  paused?: boolean;
  /** The password of the archives in it. */
  password?: string;
}

/** Downloads that aren't torrents: files from links, and Usenet posts. */
export interface Downloads {
  /** Needs `downloads:read`. */
  list(): Promise<DownloadSummary[]>;
  /**
   * Download from Usenet. Resolves to the download's id. Fails with code `no_news_server` when no
   * Usenet server is set up. Needs `downloads:add`.
   */
  add(options: AddDownloadOptions): Promise<string>;
  /** Needs `downloads:control`, as do the ones below. */
  pause(id: string): Promise<void>;
  /** Let it run in its turn, or at once with `force`. One that stopped tries again. */
  resume(id: string, options?: { force?: boolean }): Promise<void>;
  /** The files stay where they are. */
  setLabel(id: string, label: string | null): Promise<void>;
  editTags(id: string, edit: TagEdit): Promise<void>;
  /** Its own limit in bytes per second (0: none of its own). */
  setRateLimit(id: string, rate: number): Promise<void>;
  /** The password of the archives in a Usenet post. One that stopped for it goes on. */
  setPassword(id: string, password: string): Promise<void>;
  /** Move it in the queue, which it shares with torrents. */
  queue(id: string, to: QueueMove): Promise<void>;
  /**
   * Needs `downloads:remove`. What is there of an unfinished one is deleted. With
   * `deleteFiles`, the files of a finished one go to the trash or are deleted for good, as the
   * server's settings say.
   */
  remove(id: string, options?: { deleteFiles?: boolean }): Promise<void>;
}

export type EventType = AppEvent["type"] | "*";
export type EventOf<T extends EventType> = T extends "*" ? AppEvent
  : Extract<AppEvent, { type: T }>;

export interface EventContext<E> {
  /**
   * The event with what apitorrent says in it, such as why a torrent has an error, in this
   * language (`de`). The event itself is in English.
   */
  inLanguage(language: string | null): E;
}

export interface Events {
  /** Needs `events:read`. Returns a function that unsubscribes. */
  on<T extends EventType>(
    type: T,
    handler: (event: EventOf<T>, context: EventContext<EventOf<T>>) => void | Promise<void>,
  ): () => void;
}

/** A private store of JSON values. Needs `kv`. */
export interface Kv {
  get<T = unknown>(key: string): Promise<T | undefined>;
  set(key: string, value: unknown): Promise<void>;
  delete(key: string): Promise<boolean>;
  /** Keys starting with `prefix`, sorted. */
  list(prefix?: string, options?: { limit?: number }): Promise<string[]>;
}

export type Interval =
  | number
  | { days?: number; hours?: number; minutes?: number; seconds?: number; milliseconds?: number };

/**
 * Jobs the host runs on an interval. Needs `schedule`. A job doesn't overlap itself: a
 * tick that arrives while the last run is still going is skipped. After a restart the next
 * run is due one interval after the last one.
 */
export interface Schedule {
  every(name: string, interval: Interval, handler: () => unknown): void;
  cancel(name: string): void;
  runNow(name: string): Promise<void>;
}

export interface Settings<S> {
  /** The current settings, with the schema's defaults filled in. */
  get(): S;
  /** Called when an admin changes them; returns a function that unsubscribes. */
  onChange(handler: (settings: S) => void): () => void;
}

export type HttpMethod = "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE";

export interface RouteContext {
  /**
   * The signed-in user who called. Always set on ordinary routes. On a route declared with
   * `"auth": "plugin"` it is `null` unless the request also signed in to apitorrent (a
   * bearer token, a browser session, or a loopback request with authentication off).
   */
  caller: PluginCaller | null;
  /** The path relative to `/api/v1/plugins/<id>` (or to the plugin's own listener). */
  path: string;
  /**
   * The language of whoever asked, for `api.translate`: `de`, `pt-BR`, and so on. `null` when the
   * request names none that apitorrent has, as a script's doesn't.
   */
  language: string | null;
}

/** About this apitorrent instance. `info` and `stats` need `torrents:read` or `downloads:read`. */
export interface App {
  info(): Promise<AppInfo>;
  /**
   * Turn the alternative speed limits on or off, for the whole server. Needs
   * `speeds:control`. When a caller asks for it, allow only server admins
   * (`caller.role === "admin"`), as apitorrent's own API does.
   */
  setAltSpeeds(on: boolean): Promise<void>;
  /**
   * Set the speed limits in force now (the usual or the alternative ones), for the whole
   * server, in bytes per second; 0 is unlimited, and one left out stays. Needs
   * `speeds:limits`. When a caller asks for it, allow only server admins.
   */
  setSpeedLimits(limits: { download?: number; upload?: number }): Promise<void>;
  /**
   * Ban a peer's IP address, for the whole server. Needs `peers:ban`. When a caller asks for
   * it, allow only server admins.
   */
  banPeer(ip: string): Promise<void>;
  /** How the server is doing: what it transferred, its connections, and the free space. */
  stats(): Promise<AppStats>;
}

export interface LoginResult {
  /** An opaque session id; give it to the client (as a cookie, say). */
  session: string;
  caller: PluginCaller;
}

/**
 * Signing clients in with apitorrent API tokens, for compatibility layers whose clients
 * log in their own way. Needs `tokens:verify` (and the `api-compat` role). The host keeps
 * the sessions: they last an hour unused, end when the plugin restarts, and end at once
 * when the token is revoked or expires.
 */
export interface Auth {
  /** Check a token a client presented. `null` when it isn't a live API token. */
  login(token: string): Promise<LoginResult | null>;
  /** Who a session belongs to, or `null` once it has ended. Using it keeps it alive. */
  session(id: string): Promise<PluginCaller | null>;
  logout(id: string): Promise<boolean>;
}

/**
 * Return a `Response`, or any JSON value (sent as `application/json`), or nothing (204).
 * Responses are served with a sandboxing Content-Security-Policy. Only routes declared with
 * `"auth": "plugin"` may set cookies (host-only, never named like apitorrent's).
 */
export type RouteHandler = (
  request: Request,
  context: RouteContext,
) => unknown | Promise<unknown>;

export interface Http {
  /**
   * Serve a route declared in the manifest's `routes` (same path and method). `/feeds/*`
   * matches `/feeds/` and everything below it.
   */
  route(method: HttpMethod, path: string, handler: RouteHandler): void;
}

/**
 * A release a `source` offers (see the architecture doc, "Automation"). The server's rules
 * match candidates, order them by version and keep the latest as torrents.
 */
export interface ReleaseCandidate {
  /** Unique within this plugin, and stable: the same release always has the same id. */
  id: string;
  title: string;
  /** As the upstream names it (`24.04.1`, `2026.11.08`); rules order by it. */
  version?: string;
  /** ISO 8601 / RFC 3339 (`2026-11-08T12:00:00Z`). */
  published?: string;
  /**
   * Where the data is. A `.torrent` link is fetched with this plugin's own network grants,
   * and only once a rule takes the candidate. A web seed is added to a magnet link.
   */
  links: { torrent?: string; magnet?: string; webseed?: string };
  /** Anything rules may match on: flavour, architecture, size, … */
  metadata?: Record<string, unknown>;
}

/** Hand release candidates to the server's rules. Needs the `source` role. */
export interface Candidates {
  /**
   * Offer candidates (at most 1000 per call). Submitting one again updates it. Candidates
   * the server refuses are listed in `rejected` with the reason; the rest are stored.
   */
  submit(candidates: ReleaseCandidate[]): Promise<SubmitCandidatesOutcome>;
}

/** One email, as plain text, and the server that sends it. */
export interface Email {
  /**
   * The mail server: a host name or IP address, optionally with a port
   * (`smtp.example.com`, `smtp.example.com:2525`). It must be the value of a setting the
   * manifest lists in `smtpFromSettings`. Without a port it is 465, or 587 with `starttls`.
   */
  server: string;
  /**
   * How the connection is encrypted: from the start (`tls`, the default), or after asking
   * the server to (`starttls`). Nothing is sent to a server that does neither.
   */
  security?: "tls" | "starttls";
  /** Give both or neither. */
  username?: string;
  password?: string;
  /** `me@example.com`, or with a name: `Me <me@example.com>`. */
  from: string;
  /** At most 50 addresses, which all see each other. */
  to: string | string[];
  /** One line, at most 500 characters. */
  subject: string;
  text: string;
  /** Gives up when it aborts. The host does so after a minute. */
  signal?: AbortSignal;
}

/** Email through a mail server from the settings. Needs `smtpFromSettings`. */
export interface EmailApi {
  /**
   * Resolves once the server has taken the message. Throws an `ApitorrentError` with code
   * - `invalid_request`: the message or an address can't be sent as it is;
   * - `sign_in_refused`: the server didn't accept the username and password;
   * - `refused`: the server doesn't take the message, and won't later;
   * - `try_later`: the server doesn't take it now;
   * - `unreachable`: there was no encrypted connection, or it was lost.
   */
  send(message: Email): Promise<void>;
}

/**
 * This plugin's blocklist: IP addresses no torrent on the server connects to or accepts
 * connections from. It applies alongside the server's own list and other plugins' lists.
 * Needs `blocklist:write`, which a `spaceAware` plugin can't have.
 */
export interface Blocklist {
  /**
   * Replace the list. Takes P2P (PeerGuardian), DAT, or CIDR lines, as text or as the bytes
   * of a plain, gzipped, or zipped file, so a downloaded list can be passed on as it is. The
   * server keeps the list across restarts until it is replaced or cleared, or the plugin is
   * disabled. Lines that can't be parsed are counted in `skipped`. If no address can be
   * parsed, it throws an `ApitorrentError` (`invalid_request`) and the previous list stays in
   * use.
   */
  set(list: string | Uint8Array | ArrayBuffer): Promise<PluginBlocklist>;
  /** Remove the list. */
  clear(): Promise<void>;
}

export interface SourceRole {
  candidates(limit?: number): ReleaseCandidate[] | Promise<ReleaseCandidate[]>;
}

/** An ACME DNS-01 TXT record. */
export interface TxtRecord {
  /** The name being validated, without `*.` (`example.com` for `*.example.com`). */
  domain: string;
  /** The record's full name: `_acme-challenge.<domain>`, without a trailing dot. */
  name: string;
  value: string;
}

/**
 * Publishes ACME DNS-01 records. apitorrent keeps the ACME account, keys and certificates;
 * the provider only adds and removes records, and the daemon itself waits until the zone's
 * authoritative servers answer with a new record. Several records may share a name (a
 * wildcard and its base domain); `removeTxt` must remove only the one with that value.
 */
export interface DnsProviderRole {
  setTxt(record: TxtRecord): Promise<void>;
  removeTxt(record: TxtRecord): Promise<void>;
}

/** A pack that holds a torrent's files: a magnet link, or a `.torrent` file's bytes. */
export type PackSource = { magnet: string } | { torrent: Uint8Array | ArrayBuffer };

/**
 * Tracker-specific behaviour for the trackers named in `trackers` (host names, or `*.`
 * and a domain for its subdomains). For those trackers `isUnregistered` replaces the
 * built-in "unregistered" patterns, and `findPack` may name the pack that replaced a
 * torrent the tracker deleted; apitorrent adds it, reuses the files, and retires the old
 * torrent. Fetching the pack downloads a whole pack: let users turn that on in settings.
 *
 * `findUpdate` may instead name the newer version that replaced the torrent, which needn't
 * hold any of the same files. apitorrent links the two; if it doesn't have the new version
 * yet, `fetchUpdate` supplies it. Return `null` unless you're sure it's the same release.
 */
export interface TrackerAdapterRole {
  trackers: string[];
  isUnregistered?(query: UnregisteredQuery): boolean | Promise<boolean>;
  findPack?(query: PackQuery): PackSource | null | Promise<PackSource | null>;
  findUpdate?(query: PackQuery): TorrentUpdate | null | Promise<TorrentUpdate | null>;
  fetchUpdate?(fetch: UpdateFetch): PackSource | null | Promise<PackSource | null>;
}

/** Something a search plugin can ask, such as an indexer from its settings. */
export interface SearchSource {
  /** Unique within the plugin. */
  id: string;
  /** People see it next to its results. */
  name: string;
}

/**
 * Finds torrents for people who search in apitorrent. apitorrent asks every source at once
 * and shows the results as they come, so answer for one source, and throw what went wrong
 * with it: the message is shown next to its name.
 *
 * Links in the results stay on the server, which downloads the torrents people pick, with the
 * plugin's network grants where they apply. A server that may be on the local network needs
 * `localNetworkFromSettings`.
 */
export interface SearchRole {
  /** What can be searched now. Answer from the settings, without asking anyone. */
  sources(): SearchSource[] | Promise<SearchSource[]>;
  /** Ask one source. At most 1000 results are read, and it may take 90 seconds. */
  search(query: SearchQuery): SearchHit[] | Promise<SearchHit[]>;
}

export interface RoleImpls {
  source: SourceRole;
  "dns-provider": DnsProviderRole;
  "tracker-adapter": TrackerAdapterRole;
  search: SearchRole;
  "api-compat": Record<string, (...args: never[]) => unknown>;
}

export interface Roles {
  /** Fill a role declared in the manifest's `roles`. The host calls these methods. */
  provide<R extends keyof RoleImpls>(role: R, impl: RoleImpls[R]): void;
}

export interface Api<S = Record<string, unknown>> {
  plugin: { readonly id: string; readonly version: string };
  /**
   * A text in a language apitorrent has (`de`), or in English for `null`. It uses the
   * translations in the plugin's `locales`, and English where there is none. A string stays as
   * it is, so what an older version of a plugin kept needs no care.
   *
   * What a route or a role throws needs no translating: throw a `TextError`.
   */
  translate(text: Text | StoredText | string, language: string | null): string;
  app: App;
  auth: Auth;
  torrents: Torrents;
  downloads: Downloads;
  candidates: Candidates;
  email: EmailApi;
  blocklist: Blocklist;
  events: Events;
  kv: Kv;
  schedule: Schedule;
  settings: Settings<S>;
  http: Http;
  roles: Roles;
}

export interface Plugin<S = Record<string, unknown>> {
  /** Register routes, jobs, handlers and roles. The plugin runs once this resolves. */
  start(api: Api<S>): void | Promise<void>;
  /** Called before the plugin stops (disable, upgrade, shutdown); a few seconds at most. */
  stop?(api: Api<S>): void | Promise<void>;
}

/** Declare a plugin. Make it the module's default export. */
export function definePlugin<S = Record<string, unknown>>(plugin: Plugin<S>): Plugin<S> {
  return plugin;
}

/** A failed apitorrent call (`api.torrents.*`, `api.email.send`), with a stable `code`. */
export interface ApitorrentErrorLike extends Error {
  name: "ApitorrentError";
  code: string;
  /** The message with its parts: `textOf(e)` gives it, for a translation. */
  text?: StoredText;
}

export function isApitorrentError(e: unknown): e is ApitorrentErrorLike {
  return e instanceof Error && e.name === "ApitorrentError";
}

/** Whether `e` is the error for a call the plugin's capabilities don't allow. */
export function isNotCapable(e: unknown): boolean {
  return e instanceof Error && e.name === "NotCapable";
}
