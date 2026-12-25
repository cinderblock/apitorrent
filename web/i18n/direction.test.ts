// Stylesheets say start and end, so that the interface can be mirrored for right-to-left
// languages (docs/translating.md, "Right to left").

import { expect, test } from "bun:test";
import { Glob } from "bun";

const SIDED = [
  /^\s*(?:margin|padding|border|scroll-margin|scroll-padding)-(?:left|right)\b/,
  /^\s*(?:left|right):/,
  /^\s*border-(?:top|bottom)-(?:left|right)-radius:/,
  /^\s*(?:text-align|float|clear): (?:left|right)\b/,
  /translateX\((?!calc\(.*var\(--dir\))/,
  /linear-gradient\(to (?:left|right)\b/,
];

test("no stylesheet names a side", async () => {
  const src = `${import.meta.dir}/../src`;
  const found: string[] = [];
  for (const file of new Glob("**/*.css").scanSync(src)) {
    const lines = (await Bun.file(`${src}/${file}`).text()).split(/\r?\n/);
    lines.forEach((line, i) => {
      if (!line.includes("/* physical */") && SIDED.some((s) => s.test(line))) found.push(`${file}:${i + 1}: ${line.trim()}`);
    });
  }
  expect(found).toEqual([]);
});
