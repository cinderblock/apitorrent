// `bun test` preload: what Vite does for the app. Compiles Lingui's macros, and activates
// English with an empty catalog, so messages read as they're written in the source.

import { i18n } from "@lingui/core";
import { transform } from "@lingui/native-tools";
import { plugin } from "bun";

plugin({
  name: "lingui-macros",
  setup(build) {
    build.onLoad({ filter: /[\\/]web[\\/]src[\\/].*\.tsx?$/ }, async ({ path }) => {
      const source = await Bun.file(path).text();
      const loader = path.endsWith("x") ? "tsx" : "ts";
      if (!/from ["']@lingui\/(core|react)\/macro["']/.test(source)) return { contents: source, loader };
      const { code } = await transform(source, path, { macro: { descriptorFields: "all" }, sourceMaps: "inline" });
      return { contents: code, loader };
    });
  },
});

// Bun's `navigator` has no languages.
Object.defineProperty(navigator, "languages", { value: ["en"], configurable: true });

i18n.loadAndActivate({ locale: "en", messages: {} });
