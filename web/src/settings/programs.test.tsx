import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { ProgramsView } from "./ProgramsCard";

test("the programs are shown when there are any, and can't be changed", () => {
  expect(renderToStaticMarkup(<ProgramsView programs={null} error={null} />)).toBe("");
  expect(renderToStaticMarkup(<ProgramsView programs={{ onAdded: null, onFinished: null }} error={null} />)).toBe("");
  const html = renderToStaticMarkup(<ProgramsView programs={{ onAdded: null, onFinished: "/opt/done.py" }} error={null} />);
  expect(html).toContain("/opt/done.py");
  expect(html).toContain("When a download finishes");
  expect(html).not.toContain("When a download is added");
  expect(html).not.toMatch(/<(input|button|textarea|select)/);
  expect(renderToStaticMarkup(<ProgramsView programs={null} error="no answer" />)).toContain("no answer");
});
