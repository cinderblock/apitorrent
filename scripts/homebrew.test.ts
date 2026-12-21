import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { join } from "node:path";

import { atVersion, CASK, files, FORMULA, withHashes } from "./homebrew";

const read = (path: string) => readFile(join(import.meta.dir, "..", path), "utf8");

test("the formula and the cask name the release's own files", async () => {
  expect(files(atVersion(await read(FORMULA), "1.2.3"))).toEqual([
    "apitorrentd-v1.2.3-aarch64-apple-darwin.tar.gz",
    "apitorrentd-v1.2.3-aarch64-unknown-linux-gnu.tar.gz",
    "apitorrentd-v1.2.3-x86_64-unknown-linux-gnu.tar.gz",
  ]);
  expect(files(atVersion(await read(CASK), "1.2.3"))).toEqual(["apitorrent_1.2.3_aarch64.dmg"]);
});

test("a new release changes the version and every hash, and nothing else", async () => {
  const before = await read(FORMULA);
  const after = withHashes(atVersion(before, "1.2.3"), ["a".repeat(64), "b".repeat(64), "c".repeat(64)]);
  expect(after.match(/download\/v1\.2\.3\//g)).toHaveLength(3);
  expect(atVersion(await read(CASK), "1.2.3")).toContain('version "1.2.3"');
  expect([...after.matchAll(/sha256 "(.)/g)].map(m => m[1])).toEqual(["a", "b", "c"]);
  const rest = (s: string) => s.replace(/v\d+\.\d+\.\d+|sha256 "[^"]*"/g, "");
  expect(rest(after)).toBe(rest(before));
  expect(() => withHashes(before, ["a"])).toThrow();
});
