import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { SkippedList } from "./SkippedList";

test("a reason several torrents share is said once", () => {
  const html = renderToStaticMarkup(
    <SkippedList
      skipped={[
        { name: "a", reason: "it runs there" },
        { name: "b", reason: "no files" },
        { name: "c", reason: "it runs there" },
      ]}
    />,
  );
  expect(html.match(/it runs there/g)).toHaveLength(1);
  expect(html).toContain("a, c: ");
  expect(html).toContain("b: ");
  expect(renderToStaticMarkup(<SkippedList skipped={[]} />)).toBe("");
});
