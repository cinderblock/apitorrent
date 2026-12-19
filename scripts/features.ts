#!/usr/bin/env bun
/**
 * Count the "Covered" row of the table in `docs/features.md` from the feature rows below it:
 *
 *   bun run features
 *
 * For each client: how many of the features it has (itself or with an add-on) apitorrent
 * fully has. `features.test.ts` fails when the row is out of date.
 */

import { join } from "node:path";

export const PAGE = join(import.meta.dir, "..", "docs", "features.md");

const COVERED = "**Covered**";
const OURS = ["✅", "🟡", "⬜"];
/** A blank means not confirmed. */
const THEIRS = ["✅", "🟡", "🧩", ""];

const cellsOf = (line: string) => line.slice(1, -1).split("|").map((c) => c.trim());

/** The page with its "Covered" row counted again. A row it can't read is an error. */
export function withCoverage(page: string): string {
  const lines = page.split(/\r?\n/);
  const start = lines.findIndex((l) => l.startsWith("| Feature | apitorrent |"));
  if (start < 0) throw new Error("no feature table found");
  const header = cellsOf(lines[start]!);
  // Feature, apitorrent, the clients, Notes.
  const clients = header.slice(2, -1);

  let covered = -1;
  const names = new Set<string>();
  let ours = 0;
  const has = clients.map(() => 0);
  const shared = clients.map(() => 0);
  for (let i = start + 2; lines[i]?.startsWith("|"); i++) {
    const cells = cellsOf(lines[i]!);
    const name = cells[0]!;
    if (cells.length !== header.length) throw new Error(`${name}: ${cells.length} cells, not ${header.length}`);
    if (name === COVERED) {
      covered = i;
      continue;
    }
    if (name.startsWith("**")) continue; // a group's heading
    if (names.has(name)) throw new Error(`${name}: listed twice`);
    names.add(name);
    const status = cells[1]!;
    if (!OURS.includes(status)) throw new Error(`${name}: unknown apitorrent status "${status}"`);
    if (status === "✅") ours++;
    clients.forEach((client, c) => {
      const theirs = cells[c + 2]!;
      if (!THEIRS.includes(theirs)) throw new Error(`${name}: unknown ${client} status "${theirs}"`);
      if (theirs !== "✅" && theirs !== "🧩") return;
      has[c]!++;
      if (status === "✅") shared[c]!++;
    });
  }
  if (covered < 0) throw new Error(`no ${COVERED} row`);

  const share = (n: number, of: number) => (of === 0 ? "" : `**${Math.floor((100 * n) / of)}%**<br>${n}/${of}`);
  const counts = [share(ours, names.size), ...clients.map((_, c) => share(shared[c]!, has[c]!))];
  lines[covered] = `| ${[COVERED, ...counts, cellsOf(lines[covered]!).at(-1)].join(" | ")} |`;
  return lines.join(page.includes("\r\n") ? "\r\n" : "\n");
}

if (import.meta.main) {
  await Bun.write(PAGE, withCoverage(await Bun.file(PAGE).text()));
}
