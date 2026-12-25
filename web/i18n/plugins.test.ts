import { expect, test } from "bun:test";

import { manifestTexts, sourceTexts } from "./plugins";

test("a manifest's texts are its name, description, and settings, but not values or property names", () => {
  const texts = manifestTexts({
    name: "Feeds",
    description: "Reads feeds",
    settings: {
      properties: {
        title: { title: "Title", default: "Untitled" } as object,
        feeds: { title: "Feeds", items: { properties: { url: { title: "URL", description: "Its address" } } } },
      },
    },
  });
  expect(texts).toEqual(["Feeds", "Reads feeds", "Title", "URL", "Its address"]);
});

test("a plugin's own texts are the ones it gives the SDK's text()", () => {
  const source = `
import { definePlugin, text, type Text } from "@apitorrent/plugin-sdk";
// text("in a comment")
const a = text("it \\"failed\\"", {}, await response.text());
const b = text(
  "{n, plural, one {# feed} other {# feeds}}", { n });
const c = text("{host}: {why}", { host, why });
`;
  expect(sourceTexts(source)).toEqual(['it "failed"', "{n, plural, one {# feed} other {# feeds}}"]);
  expect(sourceTexts('const text = (s) => new Response(s); text("Ok.")')).toEqual([]);
  expect(() => sourceTexts('import { text } from "@apitorrent/plugin-sdk"; text(`a ${b}`)')).toThrow("double quotes");
});
