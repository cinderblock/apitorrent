import { expect, test } from "bun:test";

import { manifestTexts } from "./plugins";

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
