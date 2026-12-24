import { expect, test } from "bun:test";

import { chooseFormat, chooseLocale } from "./locale";

const available = ["en", "de", "pt-BR"];

test("the stored choice wins over the browser's languages", () => {
  expect(chooseLocale("de", ["pt-BR"], available)).toBe("de");
});

test("a stored language that's gone falls through to the browser's", () => {
  expect(chooseLocale("xx", ["de"], available)).toBe("de");
  expect(chooseLocale("not a tag", ["de"], available)).toBe("de");
});

test("the browser's first language we have", () => {
  expect(chooseLocale(null, ["fr-FR", "de-AT", "en"], available)).toBe("de");
  expect(chooseLocale(null, ["PT-br"], available)).toBe("pt-BR");
});

test("Chinese goes by script: simplified isn't offered to readers of traditional", () => {
  const both = [...available, "zh-Hans"];
  for (const tag of ["zh-CN", "zh", "zh-SG", "zh-Hans-HK"]) expect(chooseLocale(null, [tag], both)).toBe("zh-Hans");
  for (const tag of ["zh-TW", "zh-HK", "zh-Hant"]) expect(chooseLocale(null, [tag], both)).toBe("en");
});

test("a language without a region finds the one we have", () => {
  expect(chooseLocale(null, ["pt"], available)).toBe("pt-BR");
});

test("numbers and dates follow the browser's variant of the language shown", () => {
  expect(chooseFormat("en", ["en-GB", "en"])).toBe("en-GB");
  expect(chooseFormat("de", ["en-US", "de-AT"])).toBe("de-AT");
  expect(chooseFormat("fr", ["en-GB"])).toBe("fr");
});

test("numbers are in the digits 0 to 9 in every language", () => {
  const format = chooseFormat("ar", ["ar-EG"]);
  expect(new Intl.Locale(format).region).toBe("EG");
  expect(new Intl.NumberFormat(format).format(12)).toBe("12");
});

test("a regional translation isn't offered to another region", () => {
  expect(chooseLocale(null, ["pt-PT"], available)).toBe("en");
});

test("English when nothing matches", () => {
  expect(chooseLocale(null, ["fr"], available)).toBe("en");
  expect(chooseLocale(null, [], available)).toBe("en");
});
