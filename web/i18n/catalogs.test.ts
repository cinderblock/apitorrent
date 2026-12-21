// Every language the UI offers is complete: each message translated, with the English one's
// placeholders and tags, and the plural forms that language has.

import { describe, expect, test } from "bun:test";

import { LANGUAGES, SOURCE_LOCALE } from "../src/i18n/languages";
import { problems, readCatalog } from "./catalog";

for (const { tag, name } of LANGUAGES.filter(l => l.tag !== SOURCE_LOCALE)) {
  test(`${name} (${tag}) is complete`, async () => {
    const wrong = Object.entries(await readCatalog(tag)).flatMap(([id, m]) =>
      problems(tag, m.message, m.translation).map(p => `${id} ${JSON.stringify(m.message)}: ${p}`),
    );
    // To fix it, see docs/translating.md: `bun run i18n:todo` and `bun run i18n:fill`.
    expect(wrong).toEqual([]);
  });
}

describe("what counts as a problem", () => {
  test("nothing, in a good translation", () => {
    expect(problems("de", "Ban {address}", "{address} sperren")).toEqual([]);
    expect(problems("zh-Hans", "{n, plural, one {# file} other {# files}}", "{n, plural, other {# 个文件}}")).toEqual([]);
    expect(problems("fr", "See <0>the log</0>.", "Voir <0>le journal</0>.")).toEqual([]);
  });

  test("a missing placeholder, tag or plural form", () => {
    expect(problems("de", "Ban {address}", "Sperren")).toHaveLength(1);
    expect(problems("fr", "See <0>the log</0>.", "Voir le journal.")).toHaveLength(1);
    expect(problems("fr", "{n, plural, one {# file} other {# files}}", "{n, plural, one {# fichier} other {# fichiers}}")).toEqual([
      "{n} has no form for many",
    ]);
    const files = "{n, plural, one {# file in {dir}} other {# files in {dir}}}";
    expect(problems("de", files, "{n, plural, one {# Datei} other {# Dateien in {dir}}}")).toHaveLength(1);
  });

  test("tags in a plural, numbered differently in each form", () => {
    const seeds = "{n, plural, one {<0>#</0> seed} other {<1>#</1> seeds}}";
    expect(problems("fr", seeds, "{n, plural, one {<0>#</0> seed} many {<1>#</1> seeds} other {<1>#</1> seeds}}")).toEqual([]);
    expect(problems("zh-Hans", seeds, "{n, plural, other {<1>#</1> 个做种者}}")).toEqual([]);
    expect(problems("zh-Hans", seeds, "{n, plural, other {<2>#</2> 个做种者}}")).toHaveLength(1);
    expect(problems("zh-Hans", seeds, "{n, plural, other {# 个做种者}}")).toHaveLength(1);
  });

  test("an apostrophe that quotes the placeholder after it", () => {
    expect(problems("fr", "The {name} file", "L'{name} d'ici")).toHaveLength(1);
    expect(problems("fr", "The {name} file", "L’{name} d’ici")).toEqual([]);
  });

  test("text that can't be read, and stray spaces", () => {
    expect(problems("de", "Ban {address}", "{address sperren")).toHaveLength(1);
    expect(problems("de", "Ban", "Sperren ")).toHaveLength(1);
    expect(problems("de", "Ban", "")).toEqual(["not translated"]);
  });
});
