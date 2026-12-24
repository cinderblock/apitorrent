/**
 * Notifications: a message when a torrent or a file from a link is added, finishes, or has an
 * error, through
 * ntfy, email, Telegram, Slack, Pushover, Gotify, Discord, or a webhook.
 *
 * - What happens close together becomes one message, so adding a hundred torrents doesn't
 *   ring a phone a hundred times. A webhook is for programs, and gets every event.
 * - A message that can't be delivered is tried again a few times. Messages wait in memory:
 *   what is undelivered when apitorrent stops is gone.
 * - Web addresses, tokens, and the mail password are write-only settings. Logs and answers
 *   name the service and its host, never a URL or a key (see `send`).
 *
 * `POST /test` sends a test to each service that is set up and says how each went:
 * `{ "results": [{ "name": "ntfy", "ok": true }, { "name": "Discord", "ok": false,
 * "problem": "discord.com answered 404: …" }] }`. The plugin's page in the web UI has a
 * button for it.
 */

import { definePlugin, type Api } from "@apitorrent/plugin-sdk";

import type { Notice } from "./message";
import { SERVICES, send, type Service, type Settings } from "./services";

export type { Settings } from "./services";

/** In ms; the tests shorten them. */
export const timing = {
  /** How long to gather events into one message. */
  gather: 3000,
  /** The waits before trying again. After the last, the message is dropped. */
  retries: [5_000, 30_000, 120_000],
  /** Long enough for a mail server that checks a message before taking it. */
  timeout: 60_000,
  /** For a test, whose sender is waiting: a plugin's route has 30 s to answer. */
  testTimeout: 15_000,
};

/** The most events kept for one service while it can't be reached. */
export const MAX_WAITING = 1000;

/** Delivers to one service, in order, one request at a time. */
class Outbox {
  #api: Api<Settings>;
  #service: Service;
  #waiting: Notice[] = [];
  #dropped = 0;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #wake: (() => void) | undefined;
  #running = false;
  #stopped = false;

  constructor(api: Api<Settings>, service: Service) {
    this.#api = api;
    this.#service = service;
  }

  add(notice: Notice) {
    if (this.#stopped || !this.#service.outgoing(this.#api.settings.get(), [notice])) return;
    this.#waiting.push(notice);
    if (this.#waiting.length > MAX_WAITING) {
      this.#waiting.shift();
      this.#dropped++;
    }
    if (!this.#running) void this.#run();
  }

  stop() {
    this.#stopped = true;
    this.#waiting = [];
    clearTimeout(this.#timer);
    this.#wake?.();
  }

  #sleep(ms: number): Promise<void> {
    return new Promise((resolve) => {
      this.#wake = resolve;
      this.#timer = setTimeout(resolve, ms);
    });
  }

  async #run() {
    this.#running = true;
    const { name, each } = this.#service;
    while (this.#waiting.length > 0) {
      if (!each) await this.#sleep(timing.gather);
      const batch = this.#waiting.splice(0, each ? 1 : this.#waiting.length);
      if (batch.length > 0) await this.#deliver(batch);
      if (this.#dropped > 0) {
        console.warn(`${name}: too much was waiting, so ${this.#dropped} events were dropped`);
        this.#dropped = 0;
      }
    }
    this.#running = false;
  }

  async #deliver(batch: Notice[]) {
    const { name, outgoing } = this.#service;
    for (let attempt = 0; !this.#stopped; attempt++) {
      // Read each time: a corrected setting takes effect on the next attempt.
      const out = outgoing(this.#api.settings.get(), batch);
      if (!out) return;
      const result = await send(this.#api, out, timing.timeout);
      if (result.ok) return;
      const wait = result.again ? timing.retries[attempt] : undefined;
      if (wait === undefined) {
        console.error(`${name}: not delivered: ${result.problem}`);
        return;
      }
      console.warn(`${name}: will try again: ${result.problem}`);
      await this.#sleep(Math.max(wait, result.waitMs ?? 0));
    }
  }
}

export interface TestResult {
  name: string;
  ok: boolean;
  problem?: string;
}

async function sendTest(api: Api<Settings>): Promise<TestResult[]> {
  const notice: Notice = { kind: "test", time: Date.now(), torrent: null };
  const sent = SERVICES.map(async ({ name, outgoing }): Promise<TestResult | null> => {
    const out = outgoing(api.settings.get(), [notice]);
    if (!out) return null;
    const result = await send(api, out, timing.testTimeout);
    return result.ok ? { name, ok: true } : { name, ok: false, problem: result.problem };
  });
  return (await Promise.all(sent)).filter((r) => r !== null);
}

let outboxes: Outbox[] = [];

export default definePlugin<Settings>({
  start(api: Api<Settings>) {
    outboxes = SERVICES.map((s) => new Outbox(api, s));
    const notify = (notice: Notice) => {
      for (const o of outboxes) o.add(notice);
    };

    api.events.on("torrent.added", ({ torrent }) => {
      // Torrents brought over from another client aren't news.
      if (api.settings.get().onAdded && torrent.importedAt === null) {
        notify({ kind: "added", time: Date.now(), torrent });
      }
    });
    api.events.on("torrent.finished", ({ torrent }) => {
      if (api.settings.get().onFinished) notify({ kind: "finished", time: Date.now(), torrent });
    });
    api.events.on("torrent.stateChanged", ({ torrent, previous }) => {
      if (api.settings.get().onError && torrent.state === "error" && previous !== "error") {
        notify({ kind: "error", time: Date.now(), torrent });
      }
    });

    api.events.on("download.added", ({ download }) => {
      if (api.settings.get().onAdded) notify({ kind: "added", time: Date.now(), torrent: null, file: download });
    });
    api.events.on("download.finished", ({ download }) => {
      if (api.settings.get().onFinished) notify({ kind: "finished", time: Date.now(), torrent: null, file: download });
    });
    api.events.on("download.failed", ({ download }) => {
      if (api.settings.get().onError) notify({ kind: "error", time: Date.now(), torrent: null, file: download });
    });

    api.http.route("POST", "/test", async (_request, { caller }) => {
      if (!caller?.mayWrite) return Response.json({ code: "forbidden" }, { status: 403 });
      return { results: await sendTest(api) };
    });
  },

  stop() {
    for (const o of outboxes) o.stop();
    outboxes = [];
  },
});
