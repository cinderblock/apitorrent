// Dragging torrent rows to reorder the queue, when the table is sorted by queue position.

import type { QueuePlaceRequest } from "../api/generated/QueuePlaceRequest";

/** The drag data type of torrent rows being moved in the queue (their ids, as JSON). */
export const QUEUE_DRAG = "application/x-apitorrent-queue";

/** Where a drop lands on screen: above or below a row. */
export interface DropAt {
  id: string;
  side: "above" | "below";
}

/**
 * The rows a drag from `id` carries, in the order shown: the whole selection when it starts
 * on a selected row, else that row alone.
 */
export function draggedRows(rows: readonly { id: string }[], selected: ReadonlySet<string>, id: string): string[] {
  if (!selected.has(id)) return [id];
  return rows.filter((r) => selected.has(r.id)).map((r) => r.id);
}

/**
 * The queue change for dropping `dragged` at `at`, or null when the rows shown would stay in
 * the same order. With the queue sorted descending, above a row is after it in the queue.
 */
export function queuePlacement(
  rows: readonly { id: string }[],
  dragged: readonly string[],
  at: DropAt,
  descending: boolean,
): QueuePlaceRequest | null {
  if (dragged.length === 0) return null;
  const moving = new Set(dragged);
  const order = rows.map((r) => r.id);
  const rest = order.filter((id) => !moving.has(id) || id === at.id);
  let insert = rest.indexOf(at.id);
  if (insert < 0) return null;
  if (moving.has(at.id)) rest.splice(insert, 1);
  else if (at.side === "below") insert += 1;
  const block = order.filter((id) => moving.has(id));
  const next = [...rest.slice(0, insert), ...block, ...rest.slice(insert)];
  if (next.every((id, i) => id === order[i])) return null;
  const before = (at.side === "above") !== descending;
  return { ids: block, anchor: at.id, side: before ? "before" : "after" };
}
