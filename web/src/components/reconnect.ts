// Waits for a server that is gone for a moment, as when it restarts for an update.

import { ApiRequestError } from "../api/client";

/** How long a server may be gone. A restart takes far less. */
const BACK_WITHIN_MS = 60_000;
const ASK_EVERY_MS = 1000;

/** What a proxy answers while the server behind it is gone. */
const GONE = new Set([502, 503, 504]);

/** Whether the server didn't answer at all: a refusal in its own words has a code. */
export function isGone(e: unknown): boolean {
  return !(e instanceof ApiRequestError) || (GONE.has(e.status) && e.code === "http_error");
}

interface Waiting {
  /** Nobody waits any more. */
  over: () => boolean;
  /** The server is gone; it is asked again. */
  onGone: () => void;
  sleep?: (ms: number) => Promise<void>;
  now?: () => number;
}

/**
 * Ask until the server answers. Resolves to whether it was gone in between, and throws what it says when it refuses, or
 * the last failure when it isn't back in time.
 */
export async function untilBack(ask: () => Promise<void>, w: Waiting): Promise<boolean> {
  const sleep = w.sleep ?? ((ms) => new Promise<void>((done) => setTimeout(done, ms)));
  const now = w.now ?? (() => performance.now());
  const until = now() + BACK_WITHIN_MS;
  for (let gone = false; ; gone = true) {
    try {
      await ask();
      return gone;
    } catch (e) {
      if (!isGone(e) || w.over() || now() >= until) throw e;
      w.onGone();
      await sleep(ASK_EVERY_MS);
      if (w.over()) throw e;
    }
  }
}
