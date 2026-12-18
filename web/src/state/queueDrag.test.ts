import { describe, expect, test } from "bun:test";

import { draggedRows, queuePlacement } from "./queueDrag";

const rows = ["a", "b", "c", "d", "e"].map((id) => ({ id }));

describe("queue drag", () => {
  test("a drag carries the selection shown, or just an unselected row", () => {
    const selected = new Set(["d", "b"]);
    expect(draggedRows(rows, selected, "d")).toEqual(["b", "d"]);
    expect(draggedRows(rows, selected, "c")).toEqual(["c"]);
  });

  test("above and below a row, sorted ascending", () => {
    expect(queuePlacement(rows, ["e"], { id: "b", side: "above" }, false)).toEqual({ ids: ["e"], anchor: "b", side: "before" });
    expect(queuePlacement(rows, ["a"], { id: "d", side: "below" }, false)).toEqual({ ids: ["a"], anchor: "d", side: "after" });
  });

  test("sorted descending, above a row is after it in the queue", () => {
    const shown = [...rows].reverse();
    expect(queuePlacement(shown, ["a"], { id: "c", side: "above" }, true)).toEqual({ ids: ["a"], anchor: "c", side: "after" });
    expect(queuePlacement(shown, ["e"], { id: "c", side: "below" }, true)).toEqual({ ids: ["e"], anchor: "c", side: "before" });
  });

  test("a block goes in the order shown", () => {
    expect(queuePlacement(rows, ["d", "b"], { id: "a", side: "above" }, false)).toEqual({ ids: ["b", "d"], anchor: "a", side: "before" });
  });

  test("a drop that leaves the order as it is does nothing", () => {
    expect(queuePlacement(rows, ["c"], { id: "c", side: "above" }, false)).toBeNull();
    expect(queuePlacement(rows, ["c"], { id: "b", side: "below" }, false)).toBeNull();
    expect(queuePlacement(rows, ["c"], { id: "d", side: "above" }, false)).toBeNull();
    expect(queuePlacement(rows, ["b", "c"], { id: "d", side: "above" }, false)).toBeNull();
  });

  test("dropping on a dragged row gathers the rest of the block around it", () => {
    expect(queuePlacement(rows, ["a", "c", "e"], { id: "c", side: "below" }, false)).toEqual({ ids: ["a", "c", "e"], anchor: "c", side: "after" });
  });
});
