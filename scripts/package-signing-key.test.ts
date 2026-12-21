import { expect, test } from "bun:test";
import { createMessage, decryptKey, readKey, readPrivateKey, readSignature, sign, verify } from "openpgp";

import { makeKey } from "./package-signing-key";

test("the package key signs, and only with its password", async () => {
  const { privateKey, publicKey } = await makeKey("secret");
  const locked = await readPrivateKey({ armoredKey: privateKey });
  expect(locked.isDecrypted()).toBe(false);
  expect(decryptKey({ privateKey: locked, passphrase: "wrong" })).rejects.toThrow();
  const signingKeys = await decryptKey({ privateKey: locked, passphrase: "secret" });
  const message = await createMessage({ text: "Packages" });
  const signature = await readSignature({ armoredSignature: await sign({ message, signingKeys, detached: true }) });
  const { signatures } = await verify({ message, signature, verificationKeys: await readKey({ armoredKey: publicKey }) });
  expect(await signatures[0]!.verified).toBe(true);
}, 60_000);
