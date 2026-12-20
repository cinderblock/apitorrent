import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { MemoryKind } from "../api/generated/MemoryKind";
import type { MemoryPart } from "../api/generated/MemoryPart";
import type { MemoryUsage } from "../api/generated/MemoryUsage";
import type { SpaceMemory } from "../api/generated/SpaceMemory";
import { MemoryDetail } from "./MemoryStatus";
import { barParts, effectiveMode, memoryRows, memoryText, otherModeName, spaceColumns } from "./memory";

const MiB = 1024 ** 2;

function space(id: number, name: string, f: Partial<SpaceMemory> = {}): SpaceMemory {
  return { id, name, pieces: 0, metadata: 0, torrents: 0, connections: 0, plugins: 0, ...f };
}

const tv = space(2, "TV", { pieces: 30 * MiB, metadata: 10 * MiB, torrents: 6 * MiB, connections: 4 * MiB });
const music = space(3, "Music", { metadata: 5 * MiB });

function part(kind: MemoryKind, mib: number, items: MemoryPart["items"] = []): MemoryPart {
  return { kind, bytes: mib * MiB, items };
}

/** 400 MiB: the spaces' 55, and the server's parts. */
const server = [
  part("otherSpaces", 0),
  part("plugins", 40, [{ name: "RSS", bytes: 40 * MiB }]),
  part("dht", 12),
  part("utp", 3),
  part("blocklist", 0),
  part("database", 2),
  part("heap", 88),
  part("allocator", 150),
  part("program", 50),
];

function usage(extra: Partial<MemoryUsage> = {}): MemoryUsage {
  return {
    process: 400 * MiB,
    piecesUsed: 30 * MiB,
    piecesLimit: 256 * MiB,
    spaces: [tv, music],
    server,
    shared: false,
    ...extra,
  };
}

describe("memory segment", () => {
  test("shows the whole process, or the page's space", () => {
    expect(memoryText(usage(), "all")).toBe("Memory 400 MiB");
    expect(memoryText(usage(), "space")).toBe("Memory 50.0 MiB (TV)");
    expect(memoryText(usage({ process: null, server: [] }), "all")).toBe("Memory unavailable");
    expect(otherModeName(usage(), "all")).toBe("only TV");
    expect(otherModeName(usage(), "space")).toBe("all of apitorrent");
  });

  test("with one space there's nothing to switch to", () => {
    const one = usage({ spaces: [tv] });
    expect(effectiveMode(one, "space")).toBe("all");
    expect(memoryText(one, "space")).toBe("Memory 400 MiB");
  });

  test("a long list of spaces ends in their sum", () => {
    const many = Array.from({ length: 14 }, (_, i) => space(i, `S${i}`, { pieces: 1, metadata: 2, plugins: 3 }));
    const rows = memoryRows(many);
    expect(rows).toHaveLength(10);
    expect(rows[0]?.here).toBe(true);
    expect(rows[9]).toEqual({ key: "rest", name: "5 more spaces", here: false, pieces: 5, metadata: 10, torrents: 0, connections: 0, plugins: 15 });
    expect(memoryRows(many.slice(0, 10)).map((r) => r.name)).not.toContain("1 more spaces");
  });

  test("columns no space has anything in are left out", () => {
    expect(spaceColumns([tv, music])).toEqual(["pieces", "metadata", "torrents", "connections"]);
    expect(spaceColumns([music])).toEqual(["metadata", "torrents"]);
  });

  test("the bar splits the whole process, the spaces taking what the parts leave", () => {
    const bar = barParts(usage());
    expect(bar.map((p) => [p.group, p.bytes / MiB])).toEqual([
      ["spaces", 55],
      ["plugins", 40],
      ["server", 105],
      ["allocator", 150],
      ["program", 50],
    ]);
    expect(barParts(usage({ process: null, server: [] }))).toEqual([]);
  });
});

describe("MemoryDetail", () => {
  test("lists each space, then the server's parts", () => {
    const html = renderToStaticMarkup(<MemoryDetail usage={usage()} nextName="only TV" />);
    for (const s of ["400 MiB", "TV", "(this space)", "50.0 MiB", "Music", "5.00 MiB", "State", "Peers", "Plugins", "RSS", "40.0 MiB", "Server", "105 MiB", "DHT", "uTP connections", "Database", "Everything else", "88.0 MiB", "Freed, kept for reuse, and thread stacks", "150 MiB", "Program code and mapped files", "256 MiB", "Click to show only TV."]) {
      expect(html).toContain(s);
    }
    // Nothing in them: no row.
    expect(html).not.toContain("Bans and blocklists");
    expect(html).not.toContain("Other spaces");
    expect(html).not.toContain("counts in each");
    expect(renderToStaticMarkup(<MemoryDetail usage={usage({ shared: true })} />)).toContain("counts in each");
  });

  test("one space: no marker and no click hint", () => {
    const html = renderToStaticMarkup(<MemoryDetail usage={usage({ spaces: [tv] })} />);
    expect(html).not.toContain("(this space)");
    expect(html).not.toContain("Click to show");
  });

  test("where the system doesn't split it, the rest says so", () => {
    const parts = [part("heap", 88), part("unmeasured", 200)];
    const html = renderToStaticMarkup(<MemoryDetail usage={usage({ server: parts })} />);
    expect(html).toContain("Not broken down on this system");
  });
});
