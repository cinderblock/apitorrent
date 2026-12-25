// What a backup has beside torrents, settings, rules, users, and plugins, in words.

import { plural } from "@lingui/core/macro";

import type { RestoreKind } from "../api/generated/RestoreKind";
import type { RestoreMore } from "../api/generated/RestoreMore";
import type { RestorePart } from "../api/generated/RestorePart";
import { listAnd } from "../i18n/list";

/** So many things of a kind. */
export function amount(kind: RestoreKind, n: number): string {
  switch (kind) {
    case "downloads":
      return plural(n, { one: "# download", other: "# downloads" });
    case "usenetServers":
      return plural(n, { one: "# Usenet server", other: "# Usenet servers" });
    case "serverLogins":
      return plural(n, { one: "saved credentials for # download server", other: "saved credentials for # download servers" });
    case "mediaServers":
      return plural(n, { one: "# media server", other: "# media servers" });
    case "channels":
      return plural(n, { one: "# channel", other: "# channels" });
    case "subscriptions":
      return plural(n, { one: "# subscription", other: "# subscriptions" });
    case "identities":
      return plural(n, { one: "# server identity (for sharing media with TVs, or for I2P)", other: "# server identities (for sharing media with TVs, or for I2P)" });
    case "savedFilters":
      return plural(n, { one: "# saved filter", other: "# saved filters" });
    case "libraryFolders":
      return plural(n, { one: "# library folder", other: "# library folders" });
    case "watchedFiles":
      return plural(n, { one: "watch folder history for # file", other: "watch folder history for # files" });
    case "transferTotals":
      return plural(n, { one: "# transfer history", other: "# transfer histories" });
    case "crossSeeds":
      return plural(n, { one: "cross-seed results for # torrent", other: "cross-seed results for # torrents" });
    case "fileReuse":
      return plural(n, { one: "a record of reused files for # torrent", other: "records of reused files for # torrents" });
    case "sessions":
      return plural(n, { one: "# session", other: "# sessions" });
    case "apiTokens":
      return plural(n, { one: "# API token", other: "# API tokens" });
    case "devices":
      return plural(n, { one: "# paired device", other: "# paired devices" });
    case "invitations":
      return plural(n, { one: "# invitation or recovery link", other: "# invitations or recovery links" });
    case "fileLinks":
      return plural(n, { one: "# shared link to a file", other: "# shared links to files" });
    case "trash":
      return plural(n, { one: "# item in the trash", other: "# items in the trash" });
    case "signInLog":
      return plural(n, { one: "# sign-in log entry", other: "# sign-in log entries" });
  }
}

/** What there is of one choice: how much would be added and in which words, and how much not. */
export function partOf(more: readonly RestoreMore[], part: RestorePart) {
  const of = more.filter((m) => m.part === part && m.total > 0);
  const adds = of.filter((m) => m.toAdd > 0);
  const toAdd = adds.reduce((n, m) => n + m.toAdd, 0);
  return {
    there: of.length > 0,
    toAdd,
    left: of.reduce((n, m) => n + m.total, 0) - toAdd,
    what: listAnd(adds.map((m) => amount(m.kind, m.toAdd))),
  };
}
