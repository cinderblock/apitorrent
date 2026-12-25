/**
 * A test harness for plugins, for `bun test`. It plays the host: it hands the plugin an
 * `api` backed by in-memory fakes, enforces the manifest's capabilities the way apitorrent
 * does (an undeclared call throws `NotCapable`), and swaps `fetch` for your handler while
 * the plugin runs, checking each URL against the network grants.
 *
 * ```ts
 * const host = createTestHost({ manifest, settings: { feeds: [...] }, fetch: (req) => … });
 * await host.start(plugin);
 * await host.runJob("poll");
 * expect(host.added).toHaveLength(1);
 * expect(host.candidates.size).toBe(3);
 * await host.stop();
 * ```
 *
 * Scheduled jobs never run on their own here; call `runJob`.
 *
 * `api.translate` uses the manifest's `translations`, which `readTranslations("locales")` from
 * `@apitorrent/plugin-sdk/build` reads. `request(…, { language: "de" })` asks as a German reader.
 *
 * For compatibility layers: `tokens` lists the API tokens `api.auth.login` accepts, and
 * `request(…, { caller: null })` calls a route the way a client that hasn't signed in to
 * apitorrent would (only routes declared with `"auth": "plugin"` take that).
 */

import type {
  AddDownloadOptions,
  AddOptions,
  AddOutcome,
  Api,
  AppEvent,
  AppInfo,
  AppStats,
  DownloadSummary,
  Email,
  EventContext,
  EventType,
  HttpMethod,
  Interval,
  LoginResult,
  Plugin,
  PluginCaller,
  PluginCapabilities,
  PluginManifest,
  ReleaseCandidate,
  QueueMove,
  RoleImpls,
  RouteHandler,
  SeedLimitsInput,
  TagEdit,
  TorrentDetail,
  TorrentSummary,
  AddPeersReport,
  CertificateInput,
  CertificateProblem,
  SslStatus,
  StoredCertificate,
} from "./index";
import { allows, allowsMail, grantFromSetting, grantFromUrl, parseGrant, stringsAt } from "./grants";
import { withDefaults } from "./schema";
import { Text, textOf, writeText, type StoredText } from "./text";

/** What a plugin did to a download that isn't a torrent. */
export type DownloadControl = { id: string } & (
  | { action: "pause" }
  | { action: "resume"; force: boolean }
  | { action: "setLabel"; label: string | null }
  | { action: "editTags"; edit: TagEdit }
  | { action: "setRateLimit"; rate: number }
  | { action: "setPassword"; password: string }
  | { action: "queue"; to: QueueMove }
);

export interface TestHostOptions<S> {
  manifest: PluginManifest;
  /** Settings as an admin saved them; the schema's defaults are filled in. */
  settings?: Partial<S> | Record<string, unknown>;
  /** What `api.torrents.list()` returns. The host keeps this array: change it between calls. */
  torrents?: TorrentSummary[];
  /** What `api.downloads.list()` returns. The host keeps this array, and adds to it. */
  downloads?: DownloadSummary[];
  /** What `api.torrents.get(id)` returns, by id. */
  details?: Record<string, TorrentDetail>;
  /** What `api.app.info()` returns, over defaults. */
  app?: Partial<AppInfo>;
  /** What `api.app.stats()` returns, over zeros. */
  stats?: Partial<AppStats>;
  /** What `api.torrents.pieces(id)` returns, by id: `null` for the others. */
  pieces?: Record<string, number[]>;
  /** The `.torrent` files `api.torrents.exportFile(id)` returns, by id, besides those added. */
  torrentFiles?: Record<string, Uint8Array>;
  /** API tokens `api.auth.login` accepts, and whose they are. */
  tokens?: Record<string, PluginCaller>;
  /** Answers the plugin's `fetch` calls that its grants allow. */
  fetch?: (request: Request) => Response | Promise<Response>;
  /** Takes the emails the plugin sends; throw an `ApitorrentError` to refuse one. */
  email?: (message: Email) => unknown;
  /**
   * Sees each torrent control (`pause`, `recheck`, `move`, …) before it is recorded; throw an
   * `ApitorrentError` to refuse one.
   */
  control?: (control: Control) => unknown;
  /** What becomes of peers the plugin adds: `connecting` without this. Throw to refuse them. */
  addPeers?: (id: string, peers: string[]) => AddPeersReport;
  /**
   * What is wrong with a certificate the plugin gives an SSL torrent (`null` takes it away):
   * nothing without this. Throw to refuse one.
   */
  setCertificate?: (id: string, certificate: CertificateInput | null) => CertificateProblem | null;
  /** Who calls the plugin's routes in `request()`. */
  caller?: PluginCaller;
}

export interface AddedTorrent extends AddOptions {
  id: string;
}

/** A call to a torrent control (`pause`, `setLabel`, `setSeedLimits`, …). */
export interface Control {
  id: string;
  action: string;
  label?: string | null;
  edit?: TagEdit;
  limits?: SeedLimitsInput | null;
  download?: number;
  upload?: number;
  /** Where in the queue, or a rename's new path. */
  to?: string;
  from?: string;
  on?: boolean;
  name?: string | null;
  savePath?: string;
  files?: { index: number; priority: number }[];
  tiers?: string[][];
}

/** Options for `request()`: a `RequestInit`, and who calls (`null`: nobody signed in). */
export interface TestRequestInit extends RequestInit {
  caller?: PluginCaller | null;
  /** The reader's language (`de`); nobody's without this. */
  language?: string | null;
}

const DEFAULT_CALLER: PluginCaller = { userId: "u1", userName: "admin", role: "admin", mayWrite: true };

type EventHandler = (e: AppEvent, context: EventContext<AppEvent>) => unknown;

export class NotCapable extends Error {
  override name = "NotCapable";
}

export class ApitorrentError extends Error {
  override name = "ApitorrentError";
  constructor(public code: string, message: string) {
    super(message);
  }
}

function infoHashOf(magnet: string): string | null {
  return /xt=urn:btih:([0-9a-fA-F]{40}|[A-Za-z2-7]{32})/.exec(magnet)?.[1]?.toLowerCase() ?? null;
}

async function digestHex(bytes: Uint8Array): Promise<string> {
  const d = await crypto.subtle.digest("SHA-1", bytes as Uint8Array<ArrayBuffer>);
  return Array.from(new Uint8Array(d), (b) => b.toString(16).padStart(2, "0")).join("");
}

function routeMatches(declared: string, path: string): boolean {
  return declared.endsWith("*") ? path.startsWith(declared.slice(0, -1)) : declared === path;
}

export function createTestHost<S = Record<string, unknown>>(options: TestHostOptions<S>) {
  const manifest = options.manifest;
  // Manifests on disk leave out what defaults to empty, as the host allows.
  const declared: Partial<PluginCapabilities> = manifest.capabilities ?? {};
  const caps: PluginCapabilities = {
    network: declared.network ?? [],
    networkFromSettings: declared.networkFromSettings ?? [],
    localNetworkFromSettings: declared.localNetworkFromSettings ?? [],
    smtpFromSettings: declared.smtpFromSettings ?? [],
    api: declared.api ?? [],
    routes: declared.routes ?? [],
    kv: declared.kv ?? false,
    schedule: declared.schedule ?? false,
    roles: declared.roles ?? [],
  };
  const routeDecl = (method: string, path: string) =>
    caps.routes.find((r) => routeMatches(r.path, path) && r.methods.includes(method));
  let settings = withDefaults(manifest.settings, options.settings ?? {}) as S;
  const settingsListeners = new Set<(s: S) => void>();
  const kv = new Map<string, unknown>();
  const added: AddedTorrent[] = [];
  const controls: Control[] = [];
  const torrents: TorrentSummary[] = options.torrents ?? [];
  const downloads: DownloadSummary[] = options.downloads ?? [];
  const addedDownloads: (AddDownloadOptions & { id: string })[] = [];
  const downloadControls: DownloadControl[] = [];
  const removedDownloads: { id: string; deleteFiles: boolean }[] = [];
  const tokens = new Map(Object.entries(options.tokens ?? {}));
  const sessions = new Map<string, string>();
  const removed: { id: string; deleteFiles: boolean }[] = [];
  const fetches: Request[] = [];
  const emails: Email[] = [];
  const candidates = new Map<string, ReleaseCandidate>();
  let blocklist: string | Uint8Array | null = null;
  const jobs = new Map<string, { handler: () => unknown; interval: Interval }>();
  const routes: { method: string; path: string; handler: RouteHandler }[] = [];
  const roles = new Map<string, unknown>();
  const handlers = new Map<string, Set<EventHandler>>();
  let altSpeeds = false;
  /** The speed limits in force, once a plugin set them. */
  const speedLimits: { download?: number; upload?: number } = {};
  const bans: string[] = [];
  const addedPeers: { id: string; peers: string[] }[] = [];
  const certificates = new Map<string, CertificateInput>();
  let plugin: Plugin<S> | null = null;
  let realFetch: typeof globalThis.fetch | null = null;

  const need = (ok: boolean, what: string) => {
    if (!ok) throw new NotCapable(`${what} isn't declared in the plugin's manifest`);
  };
  const scope = (s: string) => need((caps.api as string[]).includes(s), `the \`${s}\` capability`);

  const checkSavePath = (p: string) => {
    if (/^([/\\]|[A-Za-z]:)/.test(p) || /(^|[/\\])\.\.([/\\]|$)/.test(p)) {
      throw new NotCapable(`savePath ${p} must be relative to the download directory`);
    }
  };
  const control = async (c: Control, needs = "torrents:control") => {
    scope(needs);
    await options.control?.(c);
    controls.push(c);
  };

  /** What it may know about the server, whichever downloads it works with. */
  const aboutTheApp = () => {
    if (!(caps.api as string[]).includes("downloads:read")) scope("torrents:read");
  };

  /** The download an action is for. */
  const download = (id: string) => {
    const d = downloads.find((x) => x.id === id);
    if (!d) throw new ApitorrentError("not_found", "no such download");
    return d;
  };
  const controlDownload = async (c: DownloadControl) => {
    scope("downloads:control");
    download(c.id);
    downloadControls.push(c);
  };

  const grants = () => [
    ...caps.network.map(parseGrant),
    ...caps.networkFromSettings.flatMap((p) => stringsAt(settings, p)).map(grantFromSetting),
    ...caps.localNetworkFromSettings.flatMap((p) => stringsAt(settings, p)).map(grantFromUrl),
  ].filter((g) => g !== null);

  const mockFetch = async (input: string | URL | Request, init?: RequestInit) => {
    const request = new Request(input, init);
    if (!grants().some((g) => allows(g, request.url))) {
      throw new NotCapable(
        `fetch to ${new URL(request.url).origin} is not allowed: the plugin has no network grant for it`,
      );
    }
    fetches.push(request.clone());
    if (!options.fetch) throw new TypeError(`fetch failed: no fetch handler for ${request.url}`);
    return await options.fetch(request);
  };

  const api: Api<S> = {
    plugin: { id: manifest.id, version: manifest.version },
    translate(text, language) {
      if (typeof text === "string") return text;
      const stored = JSON.parse(JSON.stringify(text)) as StoredText;
      if (language === null) return writeText(stored);
      const said = manifest.translations?.[language];
      return writeText(stored, (english) => said?.[english], new Intl.PluralRules(language));
    },
    app: {
      async info() {
        aboutTheApp();
        return {
          version: "0.1.0",
          downloadDir: "/downloads",
          seedLimits: { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" },
          queue: {
            maxActiveDownloads: 0,
            maxActiveSeeds: 0,
            maxActive: 0,
            ignoreSlow: false,
            slowDownloadRate: 2048,
            slowUploadRate: 2048,
            slowAfterSecs: 60,
          },
          peerPort: 6881,
          speeds: {
            downloadRate: speedLimits.download ?? 0,
            uploadRate: speedLimits.upload ?? 0,
            alt: {
              on: altSpeeds,
              differs: false,
              downloadRate: 0,
              uploadRate: 0,
              scheduled: false,
              held: false,
              nextChangeAt: null,
              timeZone: "UTC",
              utcOffsetMinutes: 0,
            },
          },
          unfinished: { folder: "", ending: false },
          reserveSpace: false,
          skipFiles: { enabled: false, patterns: [] },
          topFolder: "asIs",
          ...options.app,
        };
      },
      async setAltSpeeds(on: boolean) {
        scope("speeds:control");
        altSpeeds = on;
      },
      async setSpeedLimits(limits: { download?: number; upload?: number }) {
        scope("speeds:limits");
        for (const k of ["download", "upload"] as const) {
          if (limits[k] !== undefined) speedLimits[k] = limits[k];
        }
      },
      async banPeer(ip: string) {
        scope("peers:ban");
        bans.push(ip);
      },
      async stats() {
        aboutTheApp();
        return {
          sessionDownloaded: 0,
          sessionUploaded: 0,
          totalDownloaded: 0,
          totalUploaded: 0,
          connections: 0,
          dhtNodes: null,
          freeSpace: null,
          ...options.stats,
        };
      },
    },
    auth: {
      async login(token: string): Promise<LoginResult | null> {
        scope("tokens:verify");
        const caller = tokens.get(token);
        if (!caller) return null;
        const session = crypto.randomUUID().replaceAll("-", "");
        sessions.set(session, token);
        return { session, caller: structuredClone(caller) };
      },
      async session(id: string) {
        scope("tokens:verify");
        const token = sessions.get(id);
        const caller = token === undefined ? undefined : tokens.get(token);
        if (!caller) {
          sessions.delete(id);
          return null;
        }
        return structuredClone(caller);
      },
      async logout(id: string) {
        scope("tokens:verify");
        return sessions.delete(id);
      },
    },
    torrents: {
      async list() {
        scope("torrents:read");
        return structuredClone(torrents);
      },
      async get(id: string): Promise<TorrentDetail> {
        scope("torrents:read");
        const d = options.details?.[id];
        if (d) return structuredClone(d);
        throw new ApitorrentError("not_found", `no torrent ${id}`);
      },
      async pieces(id: string) {
        scope("torrents:read");
        const p = options.pieces?.[id];
        return p ? Uint8Array.from(p) : null;
      },
      async exportFile(id: string) {
        scope("torrents:read");
        const t = torrents.find((x) => x.id === id);
        if (!t) throw new ApitorrentError("not_found", `no torrent ${id}`);
        const data = options.torrentFiles?.[id] ?? added.find((a) => a.id === id)?.torrent;
        if (!data) throw new ApitorrentError("invalid_request", "it has no .torrent file yet");
        return { name: t.name, data: new Uint8Array(data as Uint8Array) };
      },
      async add(o: AddOptions): Promise<AddOutcome> {
        scope("torrents:add");
        if (o.savePath !== undefined) checkSavePath(o.savePath);
        let id: string | null;
        if (typeof o.magnet === "string") id = infoHashOf(o.magnet);
        else if (o.torrent) id = await digestHex(new Uint8Array(o.torrent as ArrayBuffer));
        else throw new TypeError("add needs `magnet` or `torrent`");
        if (!id) throw new ApitorrentError("invalid_request", "not a magnet link apitorrent can read");
        if (added.some((a) => a.id === id)) return { id: null, duplicate: true };
        if (o.certificate) {
          const ssl = o.torrent && new TextDecoder("latin1").decode(o.torrent as ArrayBuffer).includes("8:ssl-cert");
          if (!ssl) throw new ApitorrentError("not_ssl_torrent", "it takes no certificate");
          certificates.set(id, o.certificate);
        }
        added.push({ ...o, id });
        return { id, duplicate: false };
      },
      async pause(id: string) {
        await control({ id, action: "pause" });
      },
      async resume(id: string) {
        await control({ id, action: "resume" });
      },
      async setLabel(id: string, label: string | null) {
        await control({ id, action: "setLabel", label });
      },
      async editTags(id: string, edit: TagEdit) {
        await control({ id, action: "editTags", edit });
      },
      async setSeedLimits(id: string, limits: SeedLimitsInput | null) {
        await control({ id, action: "setSeedLimits", limits });
      },
      async setRateLimits(id: string, l: { download?: number; upload?: number }) {
        await control({ id, action: "setRateLimits", download: l.download ?? 0, upload: l.upload ?? 0 });
      },
      async queue(id: string, to: QueueMove) {
        if (!["top", "up", "down", "bottom"].includes(to)) throw new TypeError(`bad queue move ${to}`);
        await control({ id, action: "queue", to });
      },
      recheck: (id: string) => control({ id, action: "recheck" }),
      announce: (id: string) => control({ id, action: "announce" }),
      forceStart: (id: string, on = true) => control({ id, action: "forceStart", on }),
      setName: (id: string, name: string | null) => control({ id, action: "setName", name }),
      async move(id: string, savePath: string) {
        checkSavePath(savePath);
        await control({ id, action: "move", savePath }, "torrents:files");
      },
      rename: (id: string, from: string, to: string) =>
        control({ id, action: "rename", from, to }, "torrents:files"),
      setFilePriorities: (id: string, files: { index: number; priority: number }[]) =>
        control({ id, action: "setFilePriorities", files }),
      setSequential: (id: string, on = true) => control({ id, action: "setSequential", on }),
      setFirstLast: (id: string, on = true) => control({ id, action: "setFirstLast", on }),
      setSuperSeed: (id: string, on = true) => control({ id, action: "setSuperSeed", on }),
      setTrackers: (id: string, tiers: string[][]) =>
        control({ id, action: "setTrackers", tiers }, "torrents:trackers"),
      async addPeers(id: string, peers: string[]) {
        scope("torrents:trackers");
        const report = options.addPeers?.(id, peers) ?? {
          peers: peers.map((address) => ({ address, outcome: "connecting" as const, detail: null })),
        };
        addedPeers.push({ id, peers });
        return report;
      },
      async certificate(id: string): Promise<StoredCertificate> {
        scope("torrents:read");
        const c = certificates.get(id);
        return { certificate: c?.certificate ?? null, dhParams: c?.dhParams || null };
      },
      async setCertificate(id: string, c: CertificateInput | null): Promise<SslStatus> {
        scope("torrents:control");
        const privateKey = c?.privateKey ?? certificates.get(id)?.privateKey;
        if (c && !privateKey) throw new ApitorrentError("private_key_missing", "the private key is missing");
        const problem = options.setCertificate?.(id, c) ?? (c ? null : "missing");
        if (c) certificates.set(id, { ...c, privateKey });
        else certificates.delete(id);
        return { publisherValidUntil: null, certificate: null, problem };
      },
      async remove(id: string, o?: { deleteFiles?: boolean }) {
        scope("torrents:remove");
        removed.push({ id, deleteFiles: Boolean(o?.deleteFiles) });
      },
    },
    downloads: {
      async list() {
        scope("downloads:read");
        return structuredClone(downloads);
      },
      async add(o: AddDownloadOptions) {
        scope("downloads:add");
        if (o.savePath !== undefined) checkSavePath(o.savePath);
        const bytes = new Uint8Array(o.nzb as ArrayBuffer);
        if (!new TextDecoder().decode(bytes).includes("<nzb")) {
          throw new ApitorrentError("invalid_request", "this isn't an NZB file");
        }
        const dir = options.app?.downloadDir ?? "/downloads";
        const id = (addedDownloads.length + 1).toString(16).padStart(16, "0");
        addedDownloads.push({ ...o, id });
        downloads.push({
          id,
          space: 1,
          kind: "usenet",
          name: o.name ?? "A post",
          host: "",
          state: o.paused ? "paused" : "queued",
          problem: null,
          message: null,
          size: bytes.length,
          done: 0,
          stepDone: null,
          downloadRate: 0,
          savePath: o.savePath ? `${dir}/${o.savePath}` : dir,
          label: o.label ?? null,
          tags: o.tags ?? [],
          queuePosition: downloads.length,
          forced: false,
          rateLimit: 0,
          addedAt: Date.now(),
          completedAt: null,
        });
        return id;
      },
      pause: (id: string) => controlDownload({ id, action: "pause" }),
      resume: (id: string, o?: { force?: boolean }) =>
        controlDownload({ id, action: "resume", force: Boolean(o?.force) }),
      setLabel: (id: string, label: string | null) => controlDownload({ id, action: "setLabel", label }),
      editTags: (id: string, edit: TagEdit) => controlDownload({ id, action: "editTags", edit }),
      setRateLimit: (id: string, rate: number) => controlDownload({ id, action: "setRateLimit", rate }),
      setPassword: (id: string, password: string) => controlDownload({ id, action: "setPassword", password }),
      queue: (id: string, to: QueueMove) => controlDownload({ id, action: "queue", to }),
      async remove(id: string, o?: { deleteFiles?: boolean }) {
        scope("downloads:remove");
        downloads.splice(downloads.indexOf(download(id)), 1);
        removedDownloads.push({ id, deleteFiles: Boolean(o?.deleteFiles) });
      },
    },
    candidates: {
      async submit(list: ReleaseCandidate[]) {
        need((caps.roles as string[]).includes("source"), "the `source` role");
        if (!Array.isArray(list)) throw new TypeError("submit() needs an array of candidates");
        if (list.length > 1000) {
          throw new ApitorrentError("invalid_request", "at most 1000 candidates at a time");
        }
        const rejected: string[] = [];
        let accepted = 0;
        for (const c of list) {
          // The checks the server makes that a plugin can get wrong.
          const links = c?.links ?? {};
          const bad = !c?.id || !c.title ? "`id` and `title` are required"
            : [links.torrent, links.webseed].some((l) => l !== undefined && !/^https?:\/\//.test(l))
            ? "links must be http(s) URLs"
            : links.magnet !== undefined && !infoHashOf(links.magnet) && !/xt=urn:btmh:/.test(links.magnet)
            ? "`links.magnet` isn't a magnet link"
            : null;
          if (bad) {
            rejected.push(`${c?.id}: ${bad}`);
            continue;
          }
          candidates.set(c.id, structuredClone(c));
          accepted++;
        }
        return { accepted, rejected };
      },
    },
    email: {
      async send(message: Email) {
        const servers = caps.smtpFromSettings.flatMap((p) => stringsAt(settings, p));
        if (!servers.some((s) => allowsMail(s, message.server, message.security ?? "tls"))) {
          throw new NotCapable(`sending email through ${message.server} is not allowed: it isn't in a setting`);
        }
        message.signal?.throwIfAborted();
        emails.push(message);
        await options.email?.(message);
      },
    },
    blocklist: {
      async set(list: string | Uint8Array | ArrayBuffer) {
        scope("blocklist:write");
        const given = typeof list === "string" ? list : new Uint8Array(list).slice();
        if (given.length === 0) {
          throw new ApitorrentError("invalid_request", "the blocklist can't be used: nothing in it is an address or a range of addresses");
        }
        blocklist = given;
        // The harness doesn't read the list: every line counts as a range.
        const ranges = typeof given === "string" ? given.split("\n").filter((l) => l.trim() !== "").length : 1;
        return { plugin: manifest.id, ranges, skipped: 0, updatedAt: Date.now() };
      },
      async clear() {
        scope("blocklist:write");
        blocklist = null;
      },
    },
    events: {
      on(type: EventType, handler: (e: never, context: never) => unknown) {
        scope("events:read");
        const set = handlers.get(type) ?? new Set();
        set.add(handler as EventHandler);
        handlers.set(type, set);
        return () => set.delete(handler as EventHandler);
      },
    } as Api<S>["events"],
    kv: {
      async get<T>(key: string) {
        need(caps.kv, "storage (`kv`)");
        return structuredClone(kv.get(key)) as T | undefined;
      },
      async set(key: string, value: unknown) {
        need(caps.kv, "storage (`kv`)");
        if (JSON.stringify(value) === undefined) {
          throw new TypeError("kv values must be JSON-serialisable");
        }
        kv.set(key, JSON.parse(JSON.stringify(value)));
      },
      async delete(key: string) {
        need(caps.kv, "storage (`kv`)");
        return kv.delete(key);
      },
      async list(prefix = "", o?: { limit?: number }) {
        need(caps.kv, "storage (`kv`)");
        return [...kv.keys()].filter((k) => k.startsWith(prefix)).sort().slice(0, o?.limit ?? 1000);
      },
    },
    schedule: {
      every(name: string, interval: Interval, handler: () => unknown) {
        need(caps.schedule, "scheduling (`schedule`)");
        jobs.set(name, { handler, interval });
      },
      cancel(name: string) {
        jobs.delete(name);
      },
      async runNow(name: string) {
        await host.runJob(name);
      },
    },
    settings: {
      get: () => structuredClone(settings),
      onChange(handler: (s: S) => void) {
        settingsListeners.add(handler);
        return () => settingsListeners.delete(handler);
      },
    },
    http: {
      route(method: HttpMethod, path: string, handler: RouteHandler) {
        need(
          caps.routes.some((r) => r.path === path && r.methods.includes(method)),
          `route ${method} ${path}`,
        );
        routes.push({ method, path, handler });
      },
    },
    roles: {
      provide<R extends keyof RoleImpls>(role: R, impl: RoleImpls[R]) {
        need((caps.roles as string[]).includes(role), `the \`${role}\` role`);
        if (role === "tracker-adapter") {
          const trackers = (impl as RoleImpls["tracker-adapter"]).trackers;
          const ok = /^(\*\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$/;
          if (!Array.isArray(trackers) || !trackers.every((t) => typeof t === "string" && ok.test(t))) {
            throw new TypeError("a tracker adapter names the trackers it covers: `trackers: [\"host\"]`");
          }
        }
        roles.set(role, impl);
      },
    },
  };

  const host = {
    api,
    /** Torrents the plugin added, in order. */
    added,
    controls,
    removed,
    /** The torrents `api.torrents.list()` returns; change them between calls. */
    torrents,
    /** The downloads `api.downloads.list()` returns; change them between calls. */
    downloads,
    /** Usenet posts the plugin added, in order. */
    addedDownloads,
    downloadControls,
    removedDownloads,
    /** Revoke a token: sessions made from it end, as they do in apitorrent. */
    revokeToken(token: string) {
      tokens.delete(token);
    },
    /** The addresses the plugin banned. */
    bans,
    /** The peers the plugin added. */
    addedPeers,
    /** The certificates the plugin gave SSL torrents, by id, with their private keys. */
    certificates,
    /** The speed limits the plugin set. */
    speedLimits,
    /** Every request the plugin's `fetch` made (and was allowed to make). */
    fetches,
    /** Every email the plugin sent, or tried to: `options.email` may have refused it. */
    emails,
    /** Release candidates the plugin submitted, by id (the latest submission of each). */
    candidates,
    /** The blocklist the plugin last set, as it was given; null without one. */
    get blocklist() {
      return blocklist;
    },
    /** The plugin's key-value data. */
    kv,
    jobs,

    async start(p: Plugin<S>) {
      plugin = p;
      realFetch = globalThis.fetch;
      globalThis.fetch = mockFetch as typeof globalThis.fetch;
      await p.start(api);
    },

    async stop() {
      try {
        await plugin?.stop?.(api);
      } finally {
        if (realFetch) globalThis.fetch = realFetch;
        realFetch = null;
      }
    },

    async runJob(name: string) {
      const job = jobs.get(name);
      if (!job) throw new Error(`no scheduled job "${name}" (have: ${[...jobs.keys()].join(", ")})`);
      await job.handler();
    },

    /**
     * Call one of the plugin's routes, as a signed-in user would (or, with `caller: null`,
     * a client that hasn't signed in). `path` may carry a query string.
     */
    async request(method: HttpMethod, path: string, init: TestRequestInit = {}): Promise<Response> {
      const { caller: given, language = null, ...requestInit } = init;
      const routePath = path.split("?")[0]!;
      const decl = routeDecl(method, routePath);
      if (!decl) return Response.json({ code: "no_route" }, { status: 404 });
      const caller = given === undefined ? (options.caller ?? DEFAULT_CALLER) : given;
      if (caller === null && (decl.auth ?? "api") !== "plugin") {
        return Response.json({ code: "unauthenticated" }, { status: 401 });
      }
      const route = routes.find((r) => r.method === method && routeMatches(r.path, routePath));
      if (!route) return Response.json({ code: "no_route" }, { status: 404 });
      const req = new Request(`http://localhost:8742/api/v1/plugins/${manifest.id}${path}`, {
        ...requestInit,
        method,
      });
      const r = await route.handler(req, { caller, path: routePath, language });
      if (r instanceof Response) return r;
      return r === undefined ? new Response(null, { status: 204 }) : Response.json(r);
    },

    /**
     * Deliver an event to the plugin's handlers. `translated` has it as `inLanguage` gives it, by
     * language; in others it stays as it is.
     */
    async emit(event: AppEvent, translated: Record<string, AppEvent> = {}) {
      const inLanguage = (language: string | null) => structuredClone(translated[language ?? ""] ?? event);
      for (const type of [event.type, "*"]) {
        for (const h of handlers.get(type) ?? []) await h(structuredClone(event), { inLanguage });
      }
    },

    /** Call a method of a role the plugin provides, as the host would. */
    async callRole(role: keyof RoleImpls, method: string, ...args: unknown[]) {
      const impl = roles.get(role) as Record<string, (...a: unknown[]) => unknown> | undefined;
      const fn = impl?.[method];
      if (typeof fn !== "function") throw new Error(`the plugin doesn't provide ${role}.${method}()`);
      return await fn.apply(impl, args);
    },

    /** What a reader of `language` sees of an error the plugin threw or a text it made (`null`: English). */
    translate(what: unknown, language: string | null): string {
      return api.translate(what instanceof Text ? what : textOf(what), language);
    },

    /** Change the settings, as an admin would; the plugin's onChange handlers run. */
    setSettings(values: Partial<S> | Record<string, unknown>) {
      settings = withDefaults(manifest.settings, values) as S;
      for (const h of settingsListeners) h(structuredClone(settings));
    },
  };
  return host;
}
