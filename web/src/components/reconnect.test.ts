import { expect, test } from "bun:test";

import { ApiRequestError } from "../api/client";
import { untilBack } from "./reconnect";

/** A server that gives these answers, one after the other, and then the last one again and again. */
function server(...answers: unknown[]) {
  let [asked, gone, time] = [0, 0, 0];
  const ask = async () => {
    const answer = answers[Math.min(asked++, answers.length - 1)];
    if (answer !== null) throw answer;
  };
  const waiting = {
    over: () => false,
    onGone: () => void gone++,
    sleep: async (ms: number) => void (time += ms),
    now: () => time,
  };
  return { ask, waiting, seen: () => ({ asked, gone, time }) };
}

const refusedByProxy = new ApiRequestError(502, "http_error", "502 Bad Gateway");

test("a server that is there isn't waited for", async () => {
  const s = server(null);
  expect(await untilBack(s.ask, s.waiting)).toBe(false);
  expect(s.seen()).toEqual({ asked: 1, gone: 0, time: 0 });
});

test("a server that restarts is waited for, behind a proxy too", async () => {
  const s = server(new TypeError("Failed to fetch"), refusedByProxy, null);
  expect(await untilBack(s.ask, s.waiting)).toBe(true);
  expect(s.seen()).toEqual({ asked: 3, gone: 2, time: 2000 });
});

test("what the server itself says ends the wait", async () => {
  const busy = new ApiRequestError(503, "too_many_downloads", "too many");
  const s = server(refusedByProxy, busy);
  await expect(untilBack(s.ask, s.waiting)).rejects.toBe(busy);
});

test("it isn't waited for longer than a minute", async () => {
  const s = server(refusedByProxy);
  await expect(untilBack(s.ask, s.waiting)).rejects.toBe(refusedByProxy);
  expect(s.seen().time).toBe(60_000);
});

test("a closed player asks no more", async () => {
  const s = server(refusedByProxy);
  await expect(untilBack(s.ask, { ...s.waiting, over: () => s.seen().gone === 1 })).rejects.toBe(refusedByProxy);
  expect(s.seen().asked).toBe(1);
});
