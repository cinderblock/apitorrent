import { describe, expect, test } from "bun:test";

import { PAGE, withCoverage } from "./features";

const table = (...rows: string[]) =>
  ["| Feature | apitorrent | One | Two | Notes |", "|---|:-:|:-:|:-:|---|", "| **Covered** |  |  |  |  |", ...rows].join(
    "\n",
  );

describe("feature coverage", () => {
  test("counts how much of each client apitorrent covers", () => {
    const page = withCoverage(
      table(
        "| **Group** |  |  |  |  |",
        "| A | ✅ | ✅ | 🧩 |  |",
        "| B | 🟡 | ✅ | 🟡 | Half. |",
        "| C | ⬜ | ✅ |  |  |",
        "| D | ✅ |  |  |  |",
      ),
    );
    expect(page).toContain("| **Covered** | **50%**<br>2/4 | **33%**<br>1/3 | **100%**<br>1/1 |  |");
  });

  test("refuses rows it can't read", () => {
    expect(() => withCoverage(table("| A | yes | ✅ |  |  |"))).toThrow("unknown apitorrent status");
    expect(() => withCoverage(table("| A | ✅ | no |  |  |"))).toThrow("unknown One status");
    expect(() => withCoverage(table("| A | ✅ |  |  |  |", "| A | ✅ |  |  |  |"))).toThrow("listed twice");
    expect(() => withCoverage(table("| A | ✅ |  |  |"))).toThrow("4 cells, not 5");
    expect(() => withCoverage("no table")).toThrow("no feature table");
  });

  test("docs/features.md is up to date (bun run features)", async () => {
    const page = await Bun.file(PAGE).text();
    expect(withCoverage(page)).toBe(page);
  });
});
