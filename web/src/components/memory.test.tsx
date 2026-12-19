import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { MemoryUsage } from "../api/generated/MemoryUsage";
import type { SpaceMemory } from "../api/generated/SpaceMemory";
import { MemoryDetail } from "./MemoryStatus";
import { effectiveMode, memoryRows, memoryText, otherModeName } from "./memory";

const MiB = 1024 ** 2;

const tv: SpaceMemory = { id: 2, name: "TV", pieces: 30 * MiB, metadata: 20 * MiB };
const music: SpaceMemory = { id: 3, name: "Music", pieces: 0, metadata: 5 * MiB };

function usage(extra: Partial<MemoryUsage> = {}): MemoryUsage {
  return {
    process: 400 * MiB,
    piecesUsed: 30 * MiB,
    piecesLimit: 256 * MiB,
    spaces: [tv, music],
    other: 345 * MiB,
    shared: false,
    ...extra,
  };
}

describe("memory segment", () => {
  test("shows the whole process, or the page's space", () => {
    expect(memoryText(usage(), "all")).toBe("Memory 400 MiB");
    expect(memoryText(usage(), "space")).toBe("Memory in TV 50.0 MiB");
    expect(memoryText(usage({ process: null, other: null }), "all")).toBe("Memory unavailable");
    expect(otherModeName(usage(), "all")).toBe("only TV");
    expect(otherModeName(usage(), "space")).toBe("all of apitorrent");
  });

  test("with one space there's nothing to switch to", () => {
    const one = usage({ spaces: [tv] });
    expect(effectiveMode(one, "space")).toBe("all");
    expect(memoryText(one, "space")).toBe("Memory 400 MiB");
  });

  test("a long list of spaces ends in their sum", () => {
    const many = Array.from({ length: 14 }, (_, i) => ({ id: i, name: `S${i}`, pieces: 1, metadata: 2 }));
    const rows = memoryRows(many);
    expect(rows).toHaveLength(10);
    expect(rows[0]?.here).toBe(true);
    expect(rows[9]).toEqual({ key: "rest", name: "5 more spaces", pieces: 5, metadata: 10, here: false });
    expect(memoryRows(many.slice(0, 10)).map((r) => r.name)).not.toContain("1 more spaces");
  });
});

describe("MemoryDetail", () => {
  test("lists each space and the rest", () => {
    const html = renderToStaticMarkup(<MemoryDetail usage={usage()} nextName="only TV" />);
    for (const s of ["400 MiB", "TV", "(this space)", "50.0 MiB", "Music", "5.00 MiB", "Everything else", "345 MiB", "256 MiB", "Click to show only TV."]) {
      expect(html).toContain(s);
    }
    expect(html).not.toContain("counts in each");
    expect(renderToStaticMarkup(<MemoryDetail usage={usage({ shared: true })} />)).toContain("counts in each");
  });

  test("one space: no marker and no click hint", () => {
    const html = renderToStaticMarkup(<MemoryDetail usage={usage({ spaces: [tv] })} />);
    expect(html).not.toContain("(this space)");
    expect(html).not.toContain("Click to show");
  });
});
