/**
 * SABnzbd's API, so Sonarr, Radarr, Prowlarr, and other SABnzbd clients can hand apitorrent their
 * Usenet downloads.
 *
 * **Where.** `/api`, below the plugin's prefix: clients take `/api/v1/plugins/sabnzbd-api` as their
 * URL base. A client that can't set one gets a port of its own
 * (`--plugin-listen sabnzbd-api=127.0.0.1:8080`). `/sabnzbd/api` works too, for clients that always
 * put that in front.
 *
 * **Sign-in.** The API key is an apitorrent API token. Clients that sign in with a user name and a
 * password give the token as the password. The token is checked by apitorrent; this plugin keeps
 * only the session it gets, in memory. A read-only token (or a viewer's) can read but not change
 * anything. Requests change things with GET here, which another website can make a browser send, so
 * being signed in to apitorrent itself is enough to read, but not to change anything with a GET.
 *
 * **What it lists.** The Usenet downloads of its space, and nothing else. Categories are labels.
 * Where a label's downloads go is up to the space's folder rules.
 *
 * **Removing.** A post that isn't finished goes with its files. The files of a finished one stay,
 * also when a client says `del_files`, as in SABnzbd: the *arr apps delete what they imported
 * themselves.
 *
 * **Errors.** As in SABnzbd, `{"status": false, "error": "…"}` with HTTP status 200.
 */

import {
  definePlugin,
  isApitorrentError,
  isNotCapable,
  type Api,
  type DownloadSummary,
  type PluginCaller,
} from "@apitorrent/plugin-sdk";
import { num, readParams, type Params } from "@apitorrent/plugin-sdk/form";

import {
  categoryOf,
  historySlot,
  historyStatus,
  inHistory,
  labelOf,
  nameAndPassword,
  nameOfFile,
  NO_CATEGORY,
  queue,
  queueStatus,
} from "./map";

/** The version of SABnzbd whose API this is. */
export const SAB_VERSION = "4.5.5";

export interface Settings {
  downloadHosts: string[];
  categories: string[];
}

type Api_ = Api<Settings>;

interface Call {
  api: Api_;
  params: Params;
  /** Throws unless this request may change things. */
  mayChange(): void;
}

type Handler = (c: Call) => Promise<unknown>;

/** A request that can't be done, and why. */
class Refused extends Error {}

const failed = (error: string) => Response.json({ status: false, error });

// --- Which downloads --------------------------------------------------------------------

async function posts(api: Api_): Promise<DownloadSummary[]> {
  return (await api.downloads.list()).filter((d) => d.kind === "usenet");
}

const inQueue = (d: DownloadSummary) => !inHistory(d);
const place = (a: DownloadSummary, b: DownloadSummary) => a.queuePosition - b.queuePosition;
/** What is being worked on first, then what ended last. */
const latest = (a: DownloadSummary, b: DownloadSummary) =>
  (b.completedAt ?? Infinity) === (a.completedAt ?? Infinity) ? b.addedAt - a.addedAt
    : (b.completedAt ?? Infinity) > (a.completedAt ?? Infinity) ? 1 : -1;

/** A parameter that lists things, separated by commas. */
function listOf(value: string | undefined): string[] {
  return (value ?? "").split(",").map((s) => s.trim()).filter((s) => s !== "");
}

/** Those a client asked for: by category, id, status, or what is in their name. */
function asked(list: DownloadSummary[], params: Params, status: (d: DownloadSummary) => string): DownloadSummary[] {
  const categories = listOf(params.get("cat") ?? params.get("category")).map((c) => labelOf(c) ?? NO_CATEGORY);
  const ids = listOf(params.get("nzo_ids"));
  const statuses = listOf(params.get("status")).map((s) => s.toLowerCase());
  const search = (params.get("search") ?? "").trim().toLowerCase();
  return list.filter(
    (d) =>
      (categories.length === 0 || categories.includes(categoryOf(d))) &&
      (ids.length === 0 || ids.includes(d.id)) &&
      (statuses.length === 0 || statuses.includes(status(d).toLowerCase())) &&
      d.name.toLowerCase().includes(search),
  );
}

/** The part of a list a client asked for. A limit of 0 is none. */
function page<T>(list: T[], params: Params): { start: number; items: T[] } {
  const start = Math.max(0, Math.trunc(num(params.get("start"), 0)));
  const limit = Math.trunc(num(params.get("limit"), 0));
  return { start, items: list.slice(start, limit > 0 ? start + limit : undefined) };
}

/** The downloads whose ids a parameter lists; ids of others are skipped, as in SABnzbd. */
async function named(api: Api_, value: string | undefined): Promise<DownloadSummary[]> {
  const ids = listOf(value);
  if (ids.length === 0) throw new Refused("expects one parameter");
  return (await posts(api)).filter((d) => ids.includes(d.id));
}

/** Do something to each, and say to which. */
async function each(list: DownloadSummary[], act: (d: DownloadSummary) => Promise<void>) {
  const done: string[] = [];
  for (const d of list) {
    try {
      await act(d);
      done.push(d.id);
    } catch (e) {
      // Someone else removed it in the meantime.
      if (!isApitorrentError(e) || e.code !== "not_found") throw e;
    }
  }
  return { status: done.length > 0, nzo_ids: done };
}

// --- About the server -------------------------------------------------------------------

/** The categories clients may use: the setting's, and the labels Usenet downloads have. */
async function categories(api: Api_): Promise<string[]> {
  const labels = (await posts(api)).flatMap((d) => (d.label ? [d.label] : []));
  const listed = api.settings.get().categories.map((c) => c.trim()).filter((c) => labelOf(c) !== undefined);
  return [NO_CATEGORY, ...new Set([...listed, ...labels.sort()])];
}

async function config({ api }: Call) {
  const { downloadDir } = await api.app.info();
  return {
    config: {
      misc: {
        complete_dir: downloadDir,
        download_dir: downloadDir,
        // Files stay as the post has them, and nothing leaves the list by itself.
        enable_tv_sorting: false,
        tv_categories: [],
        enable_movie_sorting: false,
        movie_categories: [],
        enable_date_sorting: false,
        date_categories: [],
        pre_check: false,
        history_retention: "",
        history_retention_option: "all",
        history_retention_number: 0,
      },
      categories: (await categories(api)).map((name, order) => ({
        name,
        order,
        pp: name === NO_CATEGORY ? "3" : "",
        script: name === NO_CATEGORY ? "None" : "Default",
        dir: "",
        newzbin: "",
        priority: name === NO_CATEGORY ? 0 : -100,
      })),
      servers: [],
      sorters: [],
    },
  };
}

async function status({ api }: Call) {
  const { downloadDir } = await api.app.info();
  return { status: { version: SAB_VERSION, completedir: downloadDir, downloaddir: downloadDir, paused: false } };
}

// --- Adding -----------------------------------------------------------------------------

const FORCE = 2;
const HIGH = 1;
const PAUSED = -2;

/** Add an NZB file with a request's options. `fallback` is the name when the client gives none. */
async function addNzb({ api, params }: Call, nzb: Uint8Array, fallback: string) {
  const { name, password } = nameAndPassword(params.get("nzbname")?.trim() || fallback);
  const priority = num(params.get("priority"), 0);
  const id = await api.downloads.add({
    nzb,
    name: nameOfFile(name) || undefined,
    label: labelOf(params.get("cat")),
    password: params.get("password") || password,
    paused: priority === PAUSED,
  });
  await prioritise(api, id, priority);
  return { status: true, nzo_ids: [id] };
}

async function prioritise(api: Api_, id: string, priority: number) {
  if (priority >= FORCE) await api.downloads.resume(id, { force: true });
  else if (priority === HIGH) await api.downloads.queue(id, "top");
}

async function addFile(c: Call) {
  c.mayChange();
  const file = c.params.files("name")[0] ?? c.params.files("nzbfile")[0];
  if (!file) throw new Refused("expects one parameter");
  return await addNzb(c, file.data, nameOfFile(file.filename));
}

async function addUrl(c: Call) {
  c.mayChange();
  const link = (c.params.get("name") ?? "").trim();
  if (link === "") throw new Refused("expects one parameter");
  let url: URL;
  try {
    url = new URL(link);
  } catch {
    throw new Refused("This isn't a valid URL");
  }
  let response: Response;
  try {
    response = await fetch(url.href);
  } catch (e) {
    // The link itself may hold the indexer's key, so only its host is named.
    if (isNotCapable(e)) {
      throw new Refused(`apitorrent may not fetch NZB files from ${url.host} yet. Add it to Allowed NZB hosts in the settings of its SABnzbd API plugin`);
    }
    console.warn(`could not fetch an NZB file from ${url.host}`);
    throw new Refused(`Could not reach ${url.host}`);
  }
  if (!response.ok) throw new Refused(`${url.host} answered with HTTP status ${response.status}`);
  const named = /filename\s*=\s*(?:"([^"]*)"|([^;]*))/i.exec(response.headers.get("content-disposition") ?? "");
  const file = named?.[1] ?? named?.[2] ?? url.pathname;
  // `/api?t=get&id=…` says nothing: then the name is the one in the NZB file.
  return await addNzb(c, await response.bytes(), /\.nzb$/i.test(file.trim()) ? nameOfFile(file.trim()) : "");
}

// --- The queue and the history ----------------------------------------------------------

async function remove(api: Api_, list: DownloadSummary[]) {
  return await each(list, (d) => api.downloads.remove(d.id, { deleteFiles: d.state !== "complete" }));
}

const QUEUE_ACTIONS: Record<string, Handler> = {
  delete: async ({ api, params }) => {
    if (params.get("value")?.toLowerCase() !== "all") return await remove(api, await named(api, params.get("value")));
    return await remove(api, searched((await posts(api)).filter(inQueue), params));
  },
  purge: async ({ api, params }) => await remove(api, searched((await posts(api)).filter(inQueue), params)),
  pause: async ({ api, params }) => await each(await named(api, params.get("value")), (d) => api.downloads.pause(d.id)),
  resume: async ({ api, params }) => await each(await named(api, params.get("value")), (d) => api.downloads.resume(d.id)),
  priority: async ({ api, params }) => {
    const priority = num(params.get("value2"), Number.NaN);
    if (Number.isNaN(priority)) throw new Refused("expects an integer value");
    const list = await named(api, params.get("value"));
    await each(list, async (d) => {
      if (priority === PAUSED) return await api.downloads.pause(d.id);
      // One that was forced goes back to waiting for its turn.
      if (priority < FORCE && d.forced) await api.downloads.resume(d.id);
      if (priority === -1) await api.downloads.queue(d.id, "bottom");
      await prioritise(api, d.id, priority);
    });
    const now = (await posts(api)).filter(inQueue).sort(place);
    return { position: now.findIndex((d) => d.id === list[0]?.id) };
  },
  /** SABnzbd's way to give a password to one that waits for it: a new name, and with it the password. */
  rename: async ({ api, params }) => {
    const password = params.get("value3") || nameAndPassword(params.get("value2") ?? "").password;
    if (!password) throw new Refused("Downloads can't be renamed through this API. Only an archive password can be set");
    return await each(await named(api, params.get("value")), (d) => api.downloads.setPassword(d.id, password));
  },
};

const HISTORY_ACTIONS: Record<string, Handler> = {
  delete: async ({ api, params }) => {
    const which = params.get("value")?.toLowerCase();
    if (which !== "all" && which !== "failed" && which !== "completed") {
      return await remove(api, await named(api, params.get("value")));
    }
    // Not those being checked or unpacked: they aren't done.
    const ended = (await posts(api)).filter(
      (d) => (d.state === "complete" && which !== "failed") || (d.state === "error" && inHistory(d) && which !== "completed"),
    );
    await remove(api, searched(ended, params));
    return { status: true };
  },
};

function searched(list: DownloadSummary[], params: Params): DownloadSummary[] {
  const search = (params.get("search") ?? "").trim().toLowerCase();
  return list.filter((d) => d.name.toLowerCase().includes(search));
}

/** `mode=queue` and `mode=history` read, or do what `name` says. */
function listOr(actions: Record<string, Handler>, read: Handler): Handler {
  return async (c) => {
    const name = c.params.get("name");
    if (!name) return await read(c);
    const action = Object.hasOwn(actions, name) ? actions[name] : undefined;
    if (!action) throw new Refused("not implemented");
    c.mayChange();
    return await action(c);
  };
}

async function readQueue({ api, params }: Call) {
  const all = (await posts(api)).filter(inQueue).sort(place);
  const matching = asked(all, params, queueStatus);
  const { start, items } = page(matching, params);
  return { queue: queue(all, matching, items, start, await api.app.stats(), SAB_VERSION) };
}

async function readHistory({ api, params }: Call) {
  let list = asked((await posts(api)).filter(inHistory), params, historyStatus);
  if (params.get("failed_only") === "1") list = list.filter((d) => historyStatus(d) === "Failed");
  const { items } = page(list.sort(latest), params);
  const working = list.filter((d) => d.state === "checking" || d.state === "unpacking").length;
  return { history: { version: SAB_VERSION, noofslots: list.length, ppslots: working, slots: items.map(historySlot) } };
}

async function retry({ api, params }: Call) {
  const d = (await named(api, params.get("value"))).find((x) => x.state === "error");
  if (!d) throw new Refused("item does not exist");
  const password = params.get("password");
  if (password) await api.downloads.setPassword(d.id, password);
  await api.downloads.resume(d.id);
  return { status: true, nzo_id: d.id };
}

/** Every Usenet download at once: apitorrent has no switch for them that new ones follow. */
async function pauseAll({ api }: Call) {
  const running = (await posts(api)).filter((d) => inQueue(d) && queueStatus(d) !== "Paused");
  await each(running, (d) => api.downloads.pause(d.id));
  return { status: true };
}

async function resumeAll({ api }: Call) {
  const paused = (await posts(api)).filter((d) => d.state === "paused" || d.problem === "newsServer");
  await each(paused, (d) => api.downloads.resume(d.id));
  return { status: true };
}

const change = (handler: Handler): Handler => async (c) => {
  c.mayChange();
  return await handler(c);
};

const MODES: Record<string, Handler> = {
  get_config: config,
  get_cats: async ({ api }) => ({ categories: await categories(api) }),
  get_scripts: async () => ({ scripts: ["None"] }),
  fullstatus: status,
  status,
  queue: listOr(QUEUE_ACTIONS, readQueue),
  history: listOr(HISTORY_ACTIONS, readHistory),
  addfile: addFile,
  addurl: addUrl,
  retry: change(retry),
  pause: change(pauseAll),
  resume: change(resumeAll),
  change_cat: change(async ({ api, params }) => {
    const label = labelOf(params.get("value2")) ?? null;
    return await each(await named(api, params.get("value")), (d) => api.downloads.setLabel(d.id, label));
  }),
};

// --- Sign-in and dispatch ---------------------------------------------------------------

/** Sessions by the token they were made from. They end with the token, or an hour after their last use. */
class Sessions {
  private readonly byToken = new Map<string, string>();

  constructor(private readonly api: Api_) {}

  async caller(token: string): Promise<PluginCaller | null> {
    const known = this.byToken.get(token);
    const caller = known === undefined ? null : await this.api.auth.session(known);
    if (caller) return caller;
    this.byToken.delete(token);
    const login = await this.api.auth.login(token).catch(() => null);
    if (!login) return null;
    // Those of revoked tokens would stay for good.
    if (this.byToken.size >= 100) this.byToken.delete(this.byToken.keys().next().value!);
    this.byToken.set(token, login.session);
    return await this.api.auth.session(login.session);
  }
}

async function handle(api: Api_, sessions: Sessions, request: Request, signedIn: PluginCaller | null): Promise<Response> {
  const params = await readParams(request);
  const mode = params.get("mode") ?? "";
  // Both are open in SABnzbd too: clients ask before they have a key.
  if (mode === "version") return Response.json({ version: SAB_VERSION });
  const token = params.get("apikey") || params.get("ma_password") || "";
  if (mode === "auth") return Response.json({ auth: "apikey" });
  const caller = token ? await sessions.caller(token) : signedIn;
  if (!caller) {
    if (token) console.info("refused a client: its API key is not a live apitorrent API token");
    return failed(token ? "API Key Incorrect" : "API Key Required");
  }
  const handler = Object.hasOwn(MODES, mode) ? MODES[mode] : undefined;
  if (!handler) return failed("not implemented");
  const mayChange = () => {
    if (!caller.mayWrite) throw new Refused("This apitorrent API token is read-only. Use one that can manage downloads");
    if (!token && request.method === "GET") throw new Refused("API Key Required");
  };
  try {
    return Response.json(await handler({ api, params, mayChange }));
  } catch (e) {
    const known = e instanceof Refused || (isApitorrentError(e) && e.code !== "internal");
    if (!known) throw e;
    const why = (e as Error).message;
    console.info(`refused ${mode} for ${caller.userName}: ${why}`);
    return failed(why);
  }
}

export default definePlugin<Settings>({
  start(api) {
    const sessions = new Sessions(api);
    for (const path of ["/api", "/sabnzbd/api"]) {
      for (const method of ["GET", "POST"] as const) {
        api.http.route(method, path, (request, ctx) => handle(api, sessions, request, ctx.caller));
      }
    }
    api.roles.provide("api-compat", {});
  },
});
