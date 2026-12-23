import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { ReadOnlyFolder } from "../api/generated/ReadOnlyFolder";
import type { ReadOnlyFolderStatus } from "../api/generated/ReadOnlyFolderStatus";
import { readOnlyFolderProblem } from "./model";
import { ReadOnlyFolderView } from "./ReadOnlyFolderCard";

const OFF: ReadOnlyFolder = { enabled: false, path: "", everyone: false };
const ON: ReadOnlyFolder = { enabled: true, path: "/srv/media", everyone: false };
const status = (patch: Partial<ReadOnlyFolderStatus> = {}): ReadOnlyFolderStatus => ({ supported: true, state: "off", problem: null, error: null, ...patch });

describe("the folder for other programs", () => {
  const render = (value: ReadOnlyFolder, s: ReadOnlyFolderStatus) => renderToStaticMarkup(<ReadOnlyFolderView value={value} status={s} onChange={() => {}} />);

  test("asks where only once it is on", () => {
    expect(render(OFF, status())).not.toContain("s-read-only-folder");
    expect(render(ON, status({ state: "on" }))).toContain('value="/srv/media"');
    expect(render(ON, status({ state: "on" }))).toContain("The folder is ready.");
  });

  test("says why it can't be shown, in the system's words too", () => {
    const html = render(ON, status({ state: "failed", problem: "notEmpty", error: "the folder isn't empty" }));
    expect(html).toContain("error-text");
    expect(html).toContain("<code>");
    expect(html).toContain("How to set it up");
  });

  test("needs a full path, and one only when it is on", () => {
    expect(readOnlyFolderProblem(OFF)).toBeNull();
    expect(readOnlyFolderProblem(ON)).toBeNull();
    expect(readOnlyFolderProblem({ ...ON, path: " " })).not.toBeNull();
    expect(readOnlyFolderProblem({ ...OFF, path: "media" })).not.toBeNull();
  });
});
