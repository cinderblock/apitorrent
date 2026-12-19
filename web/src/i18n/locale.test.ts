import { expect, test } from "bun:test";

import { chooseLocale } from "./locale";

const available = ["en", "de", "pt-BR"];

test("the stored choice wins over the browser's languages", () => {
  expect(chooseLocale("de", ["pt-BR"], available)).toBe("de");
});

test("a stored language that's gone falls through to the browser's", () => {
  expect(chooseLocale("xx", ["de"], available)).toBe("de");
});

test("the browser's first language we have", () => {
  expect(chooseLocale(null, ["fr-FR", "de-AT", "en"], available)).toBe("de");
  expect(chooseLocale(null, ["PT-br"], available)).toBe("pt-BR");
});

test("a regional translation isn't offered to another region", () => {
  expect(chooseLocale(null, ["pt-PT"], available)).toBe("en");
});

test("English when nothing matches", () => {
  expect(chooseLocale(null, ["fr"], available)).toBe("en");
  expect(chooseLocale(null, [], available)).toBe("en");
});
