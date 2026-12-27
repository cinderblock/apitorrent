import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { WaitingNote } from "./Updates";

test("an installed update says what its restart waits for", () => {
  const watched = renderToStaticMarkup(<WaitingNote inUse />);
  expect(watched).toContain("waiting for playback to finish");
  expect(watched).toContain("24 hours");

  const quiet = renderToStaticMarkup(<WaitingNote inUse={false} />);
  expect(quiet).toContain("restarting soon");
  expect(quiet).not.toContain("playback");
});
