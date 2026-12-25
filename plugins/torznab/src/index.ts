/**
 * Search through Torznab, the protocol of Prowlarr, Jackett, and others for torrents, and through
 * Newznab, which Usenet indexers speak and Torznab comes from. It ships without endpoints: people
 * add their own in the settings.
 *
 * - apitorrent asks for one endpoint at a time, all of them at once, so each request here is
 *   on its own.
 * - An endpoint may be on the local network. Exactly the server of its URL is granted, through
 *   `localNetworkFromSettings`.
 * - API keys are secrets in the settings. Links to files, which often hold the key, go only
 *   to apitorrent's server, which downloads the ones people pick.
 */

import { definePlugin, text, type SearchHit, type Text } from "@apitorrent/plugin-sdk";

import { parseResults, TorznabError } from "./torznab";

export interface Endpoint {
  name: string;
  url: string;
  apiKey?: string;
  categories: string;
  enabled: boolean;
}

export interface Settings {
  endpoints: Endpoint[];
}

/** A little less than the host waits, so that people read why. */
const TIMEOUT_MS = 75_000;
/** Reading XML takes time the host doesn't give a plugin without end. */
const MAX_ANSWER = 8 * 1024 * 1024;
/** What Prowlarr and Jackett give at most, or more. */
const LIMIT = 100;

/** The URL that asks an endpoint. Endpoints are given with or without the `api` at the end. */
export function searchUrl(endpoint: Endpoint, query: string): URL {
  const url = new URL(endpoint.url.trim());
  if (url.username || url.password) throw new TorznabError(text("its URL has a password in it, which isn't supported"));
  for (const name of [...url.searchParams.keys()]) {
    if (name.toLowerCase() === "apikey") {
      throw new TorznabError(text("its URL has the API key in it: take it out, and enter it as the API key"));
    }
    // Links to an endpoint may come with a query of their own.
    if (["t", "q", "cat", "limit", "offset", "extended"].includes(name.toLowerCase())) url.searchParams.delete(name);
  }
  url.hash = "";
  const path = url.pathname.replace(/\/+$/, "");
  url.pathname = path.endsWith("/api") ? path : `${path}/api`;
  url.searchParams.set("t", "search");
  url.searchParams.set("q", query);
  url.searchParams.set("extended", "1");
  url.searchParams.set("limit", String(LIMIT));
  const categories = endpoint.categories.split(/[\s,;]+/).filter(Boolean);
  if (categories.length > 0) {
    if (!categories.every((c) => /^\d+$/.test(c))) {
      throw new TorznabError(text("its categories must be numbers, separated by commas"));
    }
    url.searchParams.set("cat", categories.join(","));
  }
  if (endpoint.apiKey) url.searchParams.set("apikey", endpoint.apiKey);
  return url;
}

function refused(status: number): Text {
  switch (status) {
    case 401:
    case 403:
      return text("it didn't accept the API key");
    case 404:
      return text("it has nothing at this URL: check that it is an indexer's Torznab or Newznab URL");
    case 429:
      return text("it had too many requests: try again later");
    default:
      return text("it answered HTTP {status}", { status: String(status) });
  }
}

export async function ask(endpoint: Endpoint, query: string): Promise<SearchHit[]> {
  const url = searchUrl(endpoint, query);
  let response: Response;
  try {
    response = await fetch(url, { signal: AbortSignal.timeout(TIMEOUT_MS) });
  } catch (e) {
    if (e instanceof Error && e.name === "TimeoutError") {
      throw new TorznabError(text("it didn't answer within {seconds} seconds", { seconds: TIMEOUT_MS / 1000 }));
    }
    throw e;
  }
  const answer = await response.text();
  if (answer.length > MAX_ANSWER) throw new TorznabError(text("its answer is too large"));
  // Some say what is wrong in the body of an error, others in one that looks fine.
  if (!response.ok) {
    let said: Text | null = null;
    try {
      parseResults(answer, url);
    } catch (e) {
      if (e instanceof TorznabError && e.fromServer) said = e.text;
    }
    throw new TorznabError(said ?? refused(response.status));
  }
  return parseResults(answer, url);
}

export default definePlugin<Settings>({
  start(api) {
    api.roles.provide("search", {
      sources: () =>
        api.settings.get().endpoints.flatMap((e, i) => (e.enabled ? [{ id: String(i), name: e.name }] : [])),
      search({ query, source }) {
        const endpoint = api.settings.get().endpoints[Number(source)];
        if (!endpoint) throw new TorznabError(text("it was just removed from the settings"));
        return ask(endpoint, query);
      },
    });
  },
});
