#!/usr/bin/env bun
/**
 * Point the Homebrew formula (the daemon) and cask (the desktop app) at a release. The
 * packages workflow runs it when a release is published, and commits the result.
 *
 *   bun scripts/homebrew.ts --tag v1.2.3 --dir <the release's files>
 *
 * Only the version and the hashes change here; the rest of the two files is edited by hand. The cask
 * names its version, and the formula has it in its URLs, as Homebrew's style wants.
 */

import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";

export const FORMULA = "Formula/apitorrentd.rb";
export const CASK = "Casks/apitorrent.rb";

/** The release files a Homebrew file downloads, in order. */
export function files(ruby: string): string[] {
  const version = /^\s*version "([^"]+)"/m.exec(ruby)?.[1] ?? "";
  return [...ruby.matchAll(/^\s*url "([^"]+)"/gm)].map(m => m[1]!.replaceAll("#{version}", version).split("/").at(-1)!);
}

/** `ruby` for another version, still with the old hashes. */
export function atVersion(ruby: string, version: string): string {
  return ruby
    .replace(/^(\s*version )"[^"]*"/m, `$1"${version}"`)
    .replace(/^\s*url "[^"]*"/gm, url => url.replace(/\/v[\d.]+\//, `/v${version}/`).replace(/-v[\d.]+-/, `-v${version}-`));
}

/** `ruby` with these hashes, in the order of [`files`]. */
export function withHashes(ruby: string, sha256: string[]): string {
  let at = 0;
  const out = ruby.replace(/^(\s*sha256 )"[0-9a-f]*"/gm, (_, start: string) => `${start}"${sha256[at++]}"`);
  if (at !== sha256.length) throw new Error(`${at} hashes to fill in, but ${sha256.length} files`);
  return out;
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const option = (name: string) => {
    const value = args[args.indexOf(name) + 1];
    if (!args.includes(name) || !value) throw new Error(`${name} is missing`);
    return value;
  };
  const version = option("--tag").replace(/^v/, "");
  const dir = option("--dir");
  for (const path of [FORMULA, CASK]) {
    const file = join(resolve(import.meta.dir, ".."), path);
    const ruby = atVersion(await readFile(file, "utf8"), version);
    const hashes = await Promise.all(
      files(ruby).map(async name => createHash("sha256").update(await readFile(join(dir, name))).digest("hex")),
    );
    await writeFile(file, withHashes(ruby, hashes));
    console.log(`${path}: ${version}`);
  }
}
