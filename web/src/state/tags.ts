// Tags as people type them: several at once, separated by commas. The server has the last
// word on what a tag may be (`apitorrent_types::tags`).

import type { TorrentSettings } from "../api/generated/TorrentSettings";

/** The longest tag, in characters. */
export const MAX_TAG_LENGTH = 100;

/** The tags in what was typed: split at commas, trimmed, each once. */
export function splitTags(text: string): string[] {
  return [...new Set(text.split(/[,\r\n]/).map((t) => t.trim()).filter((t) => t !== ""))];
}

/** `tags` with `more` after them, each once. */
export function withTags(tags: readonly string[], more: readonly string[]): string[] {
  return [...new Set([...tags, ...more])];
}

/** Each tag in the selection and how many of its torrents have it, most first. */
export function tagCounts(settings: ReadonlyArray<Pick<TorrentSettings, "tags">>): Array<{ tag: string; count: number }> {
  const counts = new Map<string, number>();
  for (const s of settings) {
    for (const tag of s.tags ?? []) counts.set(tag, (counts.get(tag) ?? 0) + 1);
  }
  return [...counts].map(([tag, count]) => ({ tag, count })).sort((a, b) => b.count - a.count || a.tag.localeCompare(b.tag));
}
