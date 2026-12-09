import { describe, expect, test } from "bun:test";

import { formatWindowTitle } from "./windowTitle";

describe("formatWindowTitle", () => {
  test("plain brand when nothing else is known", () => {
    expect(formatWindowTitle({})).toBe("apitorrent");
  });

  test("includes connected server and space", () => {
    expect(formatWindowTitle({ server: "seedbox" })).toBe("seedbox — apitorrent");
    expect(formatWindowTitle({ server: "seedbox", space: "Movies" })).toBe("seedbox · Movies — apitorrent");
  });

  test("prepends subpage name", () => {
    expect(formatWindowTitle({ page: "Settings", server: "seedbox" })).toBe("Settings — seedbox — apitorrent");
    expect(formatWindowTitle({ page: "Plugins", server: "seedbox", space: "TV" })).toBe("Plugins — seedbox · TV — apitorrent");
  });
});
