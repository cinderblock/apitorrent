#!/usr/bin/env bun
/**
 * Make the key that signs apitorrent's apt and dnf repositories, once. Run it by hand,
 * never in CI:
 *
 *   bun scripts/package-signing-key.ts [--repo cinderblock/apitorrent]
 *
 * It needs the GitHub CLI (`gh`), signed in to an account that can set the repository's
 * Actions secrets. In order, it:
 *
 * 1. generates an OpenPGP key (RSA 4096, which every apt and dnf still in use can check)
 *    in memory, the private half encrypted with a random password;
 * 2. stores the private key and its password as the secrets `PACKAGE_SIGNING_KEY` and
 *    `PACKAGE_SIGNING_KEY_PASSWORD` (`gh secret set`, fed on stdin). They are never
 *    written to a file here;
 * 3. writes the public key to `release/package-signing.asc`. Commit it.
 *
 * It isn't the update signing key (`scripts/update-signing-key.ts`): that one signs what
 * apitorrent installs itself, and each can be replaced without the other.
 *
 * It refuses to run when `release/package-signing.asc` exists. Machines that installed a
 * package trust only the old key, so replacing it takes a package signed with the old key
 * that brings the new one.
 */

import { randomBytes } from "node:crypto";
import { existsSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";

import { generateKey } from "openpgp";

export interface PackageKey {
  privateKey: string;
  publicKey: string;
}

export async function makeKey(passphrase: string): Promise<PackageKey> {
  return generateKey({
    type: "rsa",
    rsaBits: 4096,
    userIDs: [{ name: "apitorrent packages" }],
    passphrase,
    format: "armored",
  });
}

async function run(cmd: string[], stdin?: string): Promise<string> {
  const p = Bun.spawn(cmd, {
    stdin: stdin === undefined ? "ignore" : new TextEncoder().encode(stdin),
    stdout: "pipe",
    stderr: "pipe",
  });
  const [out, err, code] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited]);
  if (code !== 0) throw new Error(`${cmd.slice(0, 4).join(" ")} … failed (${code}):\n${err || out}`);
  return out;
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const repoAt = args.indexOf("--repo");
  const repo = repoAt >= 0 && args[repoAt + 1] ? args[repoAt + 1]! : "cinderblock/apitorrent";
  const pubPath = join(resolve(import.meta.dir, ".."), "release", "package-signing.asc");
  if (existsSync(pubPath)) {
    console.error(`${pubPath} already exists: the key was made already. See the comment at the top of this script.`);
    process.exit(1);
  }
  await run(["gh", "auth", "status"]);
  await run(["gh", "repo", "view", repo, "--json", "nameWithOwner"]);

  const password = randomBytes(32).toString("base64url");
  const { privateKey, publicKey } = await makeKey(password);
  await run(["gh", "secret", "set", "PACKAGE_SIGNING_KEY", "--repo", repo], privateKey);
  await run(["gh", "secret", "set", "PACKAGE_SIGNING_KEY_PASSWORD", "--repo", repo], password);
  const listed = await run(["gh", "secret", "list", "--repo", repo]);
  for (const name of ["PACKAGE_SIGNING_KEY", "PACKAGE_SIGNING_KEY_PASSWORD"]) {
    if (!new RegExp(`^${name}\\s`, "m").test(listed)) throw new Error(`${name} isn't listed after setting it`);
  }
  await writeFile(pubPath, publicKey.replace(/\r\n/g, "\n"));
  console.log(`The private key and its password are now secrets of ${repo}, and nowhere else.`);
  console.log(`Public key: ${pubPath}. Commit it.`);
}
