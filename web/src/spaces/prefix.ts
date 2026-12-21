// Which space the page is in, from its URL. A space's pages live under `/s/<slug>/`; a
// page without the prefix is in the signed-in user's default space (the one they used last),
// which is all there is on an install with a single space.
//
// The API follows the page: `/s/<slug>/api/v1/…` for a space, `/api/v1/…` otherwise. The
// daemon strips the prefix before routing and puts the request in that space.
//
// A server that shares its host has all of it below a path (`/torrents/s/<slug>/…`), which it
// writes into the page. An app path (`/rules`) has neither.

/** The path the server is under (`/torrents`), or "" at the root of its host. */
export function serverBase(): string {
  if (typeof document === "undefined") return "";
  return document.querySelector<HTMLMetaElement>('meta[name="apitorrent-base"]')?.content ?? "";
}

/** `pathname` from the server's root. */
function belowBase(pathname: string, base: string): string {
  if (!base || !(pathname === base || pathname.startsWith(`${base}/`))) return pathname;
  return pathname.slice(base.length) || "/";
}

const PREFIX = /^\/s\/([a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?)(?=\/|$)/;

/** The slug in `pathname` (`/s/tv/rules` → `tv`), or null. */
export function slugOf(pathname: string, base = serverBase()): string | null {
  return PREFIX.exec(belowBase(pathname, base))?.[1] ?? null;
}

/** What comes before the app path in `pathname`: the server's path and the space (`/s/tv`). */
export function prefixOf(pathname: string, base = serverBase()): string {
  const slug = slugOf(pathname, base);
  return slug ? `${base}/s/${slug}` : base;
}

/** The app path of `pathname` (`/s/tv/rules` → `/rules`, `/s/tv` → `/`). */
export function stripPrefix(pathname: string, base = serverBase()): string {
  const p = prefixOf(pathname, base);
  if (!p || !pathname.startsWith(p)) return pathname;
  const rest = pathname.slice(p.length);
  return rest === "" ? "/" : rest;
}

/** An app path inside the space of `pathname` (`/rules` in `/s/tv/…` → `/s/tv/rules`). */
export function withPrefix(pathname: string, path: string, base = serverBase()): string {
  // Another space's page.
  if (path.startsWith("/s/")) return `${base}${path}`;
  return `${prefixOf(pathname, base)}${path}`;
}

/** What comes before the current page's app path. */
export function currentPrefix(): string {
  return typeof location === "undefined" ? "" : prefixOf(location.pathname);
}

/** The address of a space's torrent list. */
export function spaceHome(slug: string, base = serverBase()): string {
  return `${base}/s/${slug}/`;
}
