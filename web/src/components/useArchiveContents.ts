import { useCallback, useEffect, useState } from "react";

import { api } from "../api/client";
import { describeError } from "../auth/flow";
import { askAgain, FIRST_LISTED, type Read } from "./insideArchive";
import type { TreeArchive } from "./fileTree";

const NONE: ReadonlyMap<string, Read> = new Map();

/**
 * What is in each of `archives`, asked for as long as they are shown and it can still change.
 * `all` lists every file of one, and `again` asks for all of them right away.
 */
export function useArchiveContents(archives: readonly TreeArchive[]): {
  reads: ReadonlyMap<string, Read>;
  /** Those of which every file is listed, by their `id`. */
  whole: ReadonlySet<string>;
  all: (id: string) => void;
  again: () => void;
} {
  const [reads, setReads] = useState(NONE);
  const [whole, setWhole] = useState<ReadonlySet<string>>(new Set());
  const [nudge, setNudge] = useState(0);
  // Which they are decides, not that the list was made anew.
  const which = JSON.stringify(archives.map((a) => [a.id, a.torrentId, a.first]));

  useEffect(() => {
    let live = true;
    const timers = new Map<string, ReturnType<typeof setTimeout>>();
    async function read(id: string, torrentId: string, first: number) {
      let got: Read;
      try {
        got = { contents: await api.archiveContents(torrentId, first, whole.has(id) ? null : FIRST_LISTED), error: null };
      } catch (e) {
        got = { contents: null, error: describeError(e) };
      }
      if (!live) return;
      // What was listed stays while the server can't be asked.
      setReads((old) => new Map(old).set(id, { ...got, contents: got.contents ?? old.get(id)?.contents ?? null }));
      const wait = askAgain(got);
      if (wait !== null) timers.set(id, setTimeout(() => void read(id, torrentId, first), wait));
    }
    for (const [id, torrentId, first] of JSON.parse(which) as [string, string, number][]) void read(id, torrentId, first);
    return () => {
      live = false;
      for (const timer of timers.values()) clearTimeout(timer);
    };
  }, [which, whole, nudge]);

  const all = useCallback((id: string) => setWhole((old) => new Set(old).add(id)), []);
  const again = useCallback(() => setNudge((n) => n + 1), []);
  return { reads, whole, all, again };
}
