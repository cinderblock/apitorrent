// What the Usenet servers' editor works with.

import type { NewsServer } from "../api/generated/NewsServer";
import type { SaveNewsServer } from "../api/generated/SaveNewsServer";

/** Empty, `password` keeps the saved one. */
export type NewsServerDraft = Required<SaveNewsServer>;

const TLS_PORT = 563;
const PLAIN_PORT = 119;

export const NEW_NEWS_SERVER: NewsServerDraft = {
  host: "",
  port: TLS_PORT,
  tls: true,
  username: "",
  password: "",
  connections: 10,
  priority: 0,
  enabled: true,
};

export function newsServerDraft({ host, port, tls, username, connections, priority, enabled }: NewsServer): NewsServerDraft {
  return { host, port, tls, username, password: "", connections, priority, enabled };
}

/** Whether the server won't use the password it has: that goes nowhere else, and never in the
 * open where it was encrypted before. */
export function needsPassword(saved: NewsServer, draft: NewsServerDraft): boolean {
  if (!saved.passwordSet || draft.username.trim() === "") return false;
  return draft.host.trim().toLowerCase() !== saved.host.toLowerCase() || draft.port !== saved.port || (saved.tls && !draft.tls);
}

/** Turn encryption on or off. The usual port of the one becomes that of the other. */
export function withTls(draft: NewsServerDraft, tls: boolean): Pick<NewsServerDraft, "tls" | "port"> {
  const [from, to] = tls ? [PLAIN_PORT, TLS_PORT] : [TLS_PORT, PLAIN_PORT];
  return { tls, port: draft.port === from ? to : draft.port };
}
